// src/utils/run_flow.rs
//! 对话流程：`contents → think → plugins → reply → content`。
//!
//! - 输入已存在的 `dialogue_uid` 与文字内容；
//! - think 生成 `think_res(prompts, contents)`；
//! - plugins 接收 `think_res`，生成 `plugins_res(contents)`；
//! - reply 处理 `plugins_res.contents`，返回最终内容。
//!
//! 本模块只负责流程，不负责对话的生命周期：新建 / 续聊、写 user 消息由
//! [`crate::utils::chat::chat_message`] 完成，FFI 层只做参数解析与响应写回。
//!
//! 轮次记录按阶段增量写入：think 完成后先落库，plugins / reply 完成后补齐。
//! 各阶段的轮次 JSON 由对应模块生成（think / taskflow / reply）。

use crate::ffi::types::ChatDialogue;
use crate::utils::dialogue;
use crate::utils::errcode::ChatError;
use crate::utils::message;
use crate::utils::reply;
use crate::utils::{chat_plugins, cloud, local_file, skills, think};
use serde_json::{json, Value};

use crate::utils::time::now_ms;
use crate::utils::task;

/// 在已有对话上执行一次正常对话。
///
/// `req.uuid` 由调用方（[`crate::utils::chat::chat_message`]）保证已存在，
/// 本函数不再校验其真实性。
pub fn run(req: &ChatDialogue) -> Result<Value, ChatError> {
    // 输入：本轮文字内容。
    let contents = vec![req.content.clone()];

    // 对话生命周期由调用方负责，这里直接使用。
    let dialogue_uid = req.uuid.as_deref().unwrap_or_default();

    // 文件上传 / 打开文件类需求：直接执行本地插件（coreldraw.app_open_document），
    // 不进入 think / plugins 检索，也不调用云端模型。
    task::emit_step("think", "running", "理解需求", None);
    if let Some(content) = local_file::handle(dialogue_uid, &contents[0], &req.files) {
        task::emit_step(
            "think",
            "skipped",
            "本地文件路由",
            Some(json!({ "content": contents[0] })),
        );
        return run_local_file(dialogue_uid, &contents[0], &req.files, &content);
    }

    // 内部/隐藏对话（screen 首次加载优化等）：跳过 think / chat_plugins，直接走云模型。
    if req.skip_plugins {
        task::emit_step("think", "skipped", "跳过插件检索", None);
        return run_internal_cloud(dialogue_uid, &contents[0], &req.files);
    }

    // think 阶段：命中结果用于读取 skills，并写入对话的 system prompt。
    let think = think::think_run(&contents[0], think::TOP_K);
    task::emit_step(
        "think",
        "done",
        "理解需求完成",
        Some(json!({
            "prompts": think.prompts,
            "outputs": think.outputs,
            "blocked": think.blocked,
        })),
    );

    // 只有 think 阶段返回了检索 prompts（即需要走插件）时才把该 think 插件的
    // skills 作为对话 system prompt；general 意图 prompts 为空时走云模型兜底，
    // 不应写入 think_base_call 的说明文档。
    let think_system_prompt = if think.prompts.is_empty() {
        None
    } else {
        think
            .plugins_uid
            .as_deref()
            .and_then(|uid| skills::skills_for(Some(uid), None))
    };

    if let Some(system_prompt) = think_system_prompt.as_deref() {
        dialogue::update_system_prompt(dialogue_uid, system_prompt)
            .map_err(|e| ChatError::Load(e.to_string()))?;
    }
    // 插件对话可能已在创建时写入 skills system prompt，这里保留兜底。
    let system_prompt = think_system_prompt.or_else(|| dialogue::system_prompt(dialogue_uid));

    // think 已完成：先写入轮次记录，plugins / reply 阶段再补齐。
    let think_json = think.to_round_json();
    let mut round_content = json!([{ "think": think_json.clone() }]);
    let round = message::start_round(
        dialogue_uid,
        &contents[0],
        req.display_prompt.as_deref(),
        &req.files,
        round_content.clone(),
    )
    .map_err(|e| ChatError::Append(e.to_string()))?;
    message::append_phase(dialogue_uid, "think", think_json)
        .map_err(|e| ChatError::Append(e.to_string()))?;

    // think 阶段安全拦截：插件返回 `blocked: true` 时跳过 plugins 与云模型，
    // 直接以拦截文案作为回复返回。
    if let Some(reason) = think.blocked.clone() {
        let plugins_json = json!({
            "start_time": think.end_time,
            "inputs": [],
            "calls": [],
            "outputs": [],
            "end_time": think.end_time,
            "status": "skipped",
        });
        round_content[0]["plugins"] = plugins_json.clone();
        message::update_round(dialogue_uid, &round, &round_content, None)
            .map_err(|e| ChatError::Append(e.to_string()))?;
        message::append_phase(dialogue_uid, "plugins", plugins_json)
            .map_err(|e| ChatError::Append(e.to_string()))?;

        let reply_start = now_ms();
        task::emit_step(
            "reply",
            "running",
            "生成拦截提示",
            Some(json!({ "reason": reason })),
        );
        let reply = reply::Reply::new(&reason, None);
        let reply_end = now_ms();
        let reply_json = reply.to_round_json(reply_start, reply_end, &contents[0]);
        round_content[0]["reply"] = reply_json.clone();
        message::update_round(dialogue_uid, &round, &round_content, Some(&reply.content))
            .map_err(|e| ChatError::Append(e.to_string()))?;
        message::append_phase(dialogue_uid, "reply", reply_json)
            .map_err(|e| ChatError::Append(e.to_string()))?;
        dialogue::append_assistant(dialogue_uid, &reply.content)?;
        task::emit_step("reply", "done", "拦截提示已生成", None);
    
        return Ok(json!({
            "uuid": dialogue_uid,
            "content": reply.content,
        }));
    }

    // think → plugins：prompts 用于检索，outputs 作为输入。
    task::emit_step(
        "plugins",
        "running",
        "检索并调用插件",
        Some(json!({ "prompts": think.prompts })),
    );
    let chat_phase = chat_plugins::run(&think.prompts, &think.outputs, think.end_time, dialogue_uid);
    let plugins_res = chat_phase.res();
    let plugins_title = if chat_phase.calls.is_empty() {
        "未命中插件".to_string()
    } else {
        format!("插件调用完成（{} 个）", chat_phase.calls.len())
    };
    task::emit_step(
        "plugins",
        chat_phase.status,
        &plugins_title,
        Some(json!({
            "status": chat_phase.status,
            "calls": chat_phase.calls.iter().map(|call| json!({
                "step": call.step,
                "plugin": call.plugin,
                "prompt": call.prompt,
                "status": call.status,
                "duration_ms": call.end_time.saturating_sub(call.start_time),
                "error": call.error,
            })).collect::<Vec<_>>(),
            "outputs": chat_phase.outputs.len(),
        })),
    );

    let plugins_json = chat_phase.to_json();
    round_content[0]["plugins"] = plugins_json.clone();
    message::update_round(dialogue_uid, &round, &round_content, None)
        .map_err(|e| ChatError::Append(e.to_string()))?;
    message::append_phase(dialogue_uid, "plugins", plugins_json)
        .map_err(|e| ChatError::Append(e.to_string()))?;

    // plugins_res.contents → reply → 最终内容；无插件命中时走 cloud_lib 云模型兜底。
    let plugin_reply_input = chat_plugins::join_results(&plugins_res.contents).unwrap_or_default();
    let has_plugin_result = plugins_res
        .contents
        .iter()
        .any(|item| !item.trim().is_empty());
    let reply_input = if has_plugin_result {
        plugin_reply_input
    } else {
        contents[0].clone()
    };
    let reply_start = now_ms();
    task::emit_step(
        "reply",
        "running",
        if has_plugin_result {
            "整理插件回复"
        } else {
            "生成回复"
        },
        Some(json!({ "mode": if has_plugin_result { "plugin" } else { "cloud" } })),
    );
    let reply = if has_plugin_result {
        reply::from_contents(&plugins_res.contents, &contents[0])
    } else {
        match cloud::chat(
            dialogue_uid,
            &contents[0],
            &req.files,
            system_prompt.as_deref(),
        ) {
            Ok(content) => reply::Reply::new(&content, None),
            Err(error) => {
                task::emit_step(
                    "reply",
                    "error",
                    "云端回复失败",
                    Some(json!({ "error": format!("{}", error) })),
                );
                reply::Reply::new(&format!("AI 调用失败：{}", error), None)
            }
        }
    };
    let reply_end = now_ms();
    task::emit_step("reply", "done", "回复生成完成", None);

    let reply_json = reply.to_round_json(reply_start, reply_end, &reply_input);
    round_content[0]["reply"] = reply_json.clone();
    message::update_round(dialogue_uid, &round, &round_content, Some(&reply.content))
        .map_err(|e| ChatError::Append(e.to_string()))?;
    message::append_phase(dialogue_uid, "reply", reply_json)
        .map_err(|e| ChatError::Append(e.to_string()))?;

    dialogue::append_assistant(dialogue_uid, &reply.content)?;

    Ok(json!({
        "uuid": dialogue_uid,
        "content": reply.content,
    }))
}

/// 内部/隐藏对话：跳过 think / chat_plugins，直接用云模型生成回复。
/// 轮次记录照常写入（think / plugins 标记 skipped，reply 记录模型输出）。
fn run_internal_cloud(
    dialogue_uid: &str,
    user: &str,
    files: &[Value],
) -> Result<Value, ChatError> {
    let start = now_ms();
    let think_json = json!({
        "start_time": start,
        "input": { "content": user },
        "prompts": [],
        "calls": [],
        "outputs": [],
        "end_time": start,
        "status": "skipped",
    });
    let plugins_json = json!({
        "start_time": start,
        "inputs": [],
        "calls": [],
        "outputs": [],
        "end_time": start,
        "status": "skipped",
    });
    let mut round_content = json!([{
        "think": think_json.clone(),
        "plugins": plugins_json.clone(),
    }]);
    let round = message::start_round(dialogue_uid, user, None, files, round_content.clone())
        .map_err(|e| ChatError::Append(e.to_string()))?;
    message::append_phase(dialogue_uid, "think", think_json)
        .map_err(|e| ChatError::Append(e.to_string()))?;
    message::append_phase(dialogue_uid, "plugins", plugins_json)
        .map_err(|e| ChatError::Append(e.to_string()))?;

    let reply_start = now_ms();
    task::emit_step("reply", "running", "生成回复", Some(json!({ "mode": "cloud" })));
    let system_prompt = dialogue::system_prompt(dialogue_uid);
    let content = match cloud::chat(dialogue_uid, user, files, system_prompt.as_deref()) {
        Ok(text) => text,
        Err(error) => {
            task::emit_step(
                "reply",
                "error",
                "云端回复失败",
                Some(json!({ "error": format!("{}", error) })),
            );
            format!("AI 调用失败：{}", error)
        }
    };
    let reply_end = now_ms();
    let reply = reply::Reply::new(&content, None);
    let reply_json = reply.to_round_json(reply_start, reply_end, user);
    round_content[0]["reply"] = reply_json.clone();
    message::update_round(dialogue_uid, &round, &round_content, Some(&reply.content))
        .map_err(|e| ChatError::Append(e.to_string()))?;
    message::append_phase(dialogue_uid, "reply", reply_json)
        .map_err(|e| ChatError::Append(e.to_string()))?;
    dialogue::append_assistant(dialogue_uid, &reply.content)?;
    task::emit_step("reply", "done", "回复生成完成", None);

    Ok(json!({
        "uuid": dialogue_uid,
        "content": reply.content,
    }))
}

/// 本地文件类请求的轮次记录与回复落库（跳过 think / plugins 检索与云模型调用）。
fn run_local_file(
    dialogue_uid: &str,
    user: &str,
    files: &[Value],
    content: &str,
) -> Result<Value, ChatError> {
    let start = now_ms();
    let think_json = json!({
        "start_time": start,
        "input": { "content": user },
        "prompts": [],
        "calls": [],
        "outputs": [],
        "end_time": start,
        "status": "skipped",
    });
    let plugins_json = json!({
        "start_time": start,
        "inputs": [],
        "calls": [],
        "outputs": [],
        "end_time": start,
        "status": "skipped",
    });
    let mut round_content = json!([{
        "think": think_json.clone(),
        "plugins": plugins_json.clone(),
    }]);
    let round = message::start_round(dialogue_uid, user, None, files, round_content.clone())
        .map_err(|e| ChatError::Append(e.to_string()))?;
    message::append_phase(dialogue_uid, "think", think_json)
        .map_err(|e| ChatError::Append(e.to_string()))?;
    message::append_phase(dialogue_uid, "plugins", plugins_json)
        .map_err(|e| ChatError::Append(e.to_string()))?;

    let reply = reply::Reply::new(content, None);
    let end = now_ms();
    task::emit_step(
        "reply",
        "running",
        "整理本地文件插件结果",
        Some(json!({ "mode": "local_file" })),
    );
    let reply_json = reply.to_round_json(start, end, "本地文件插件");
    round_content[0]["reply"] = reply_json.clone();
    message::update_round(dialogue_uid, &round, &round_content, Some(&reply.content))
        .map_err(|e| ChatError::Append(e.to_string()))?;
    message::append_phase(dialogue_uid, "reply", reply_json)
        .map_err(|e| ChatError::Append(e.to_string()))?;
    dialogue::append_assistant(dialogue_uid, &reply.content)?;
    task::emit_step("reply", "done", "回复生成完成", None);

    Ok(json!({
        "uuid": dialogue_uid,
        "content": reply.content,
    }))
}
