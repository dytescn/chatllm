// src/utils/chat.rs
//! 对话入口：只暴露 [`chat_message`] 与 [`prepare_dialogue`]。
//!
//! 负责对话生命周期（新建 / 续聊、写 user 消息），具体流程由
//! [`crate::utils::run_flow`] 执行。

use crate::ffi::types::ChatDialogue;
use crate::utils::dialogue;
use crate::utils::errcode::ChatError;
use crate::utils::run_flow;
use crate::utils::skills;
use serde_json::{json, Value};

/// 解析对话生命周期：返回 `(uuid, created)`，必要时创建对话（不写消息）。
///
/// - `uuid` 非空：校验后按该 id 续聊；对话不存在时以该 id 新建（默认不显示），
///   `show_status = 1` 时创建可见对话；
/// - `uuid` 为空且 `plugin_uuid` 非空：以插件 uuid 作为对话 id，已存在直接复用；
///   不存在则新建对话，并把该插件 skills 文档内容写入 `system_prompt`；
/// - `uuid` 与 `plugin_uuid` 都为空：新建一条显示的对话。
pub fn prepare_dialogue(req: &ChatDialogue) -> Result<(String, bool), ChatError> {
    let title = dialogue::new_title(req.title.as_deref(), &req.content);
    let uuid_req = req.uuid.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let plugin_uuid = req
        .plugin_uuid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match uuid_req.or(plugin_uuid) {
        // 没有 uuid 也没有 plugin_uuid：创建一条显示的对话。
        None => {
            let uuid =
                dialogue::create_dialogue_with(None, &title, req.show_status.unwrap_or(1), None)
                    .map_err(|e| ChatError::Create(e.to_string()))?;
            Ok((uuid, true))
        }
        Some(id) => {
            if !dialogue::is_valid_uuid(id) {
                return Err(ChatError::InvalidUuid(id.to_string()));
            }
            match dialogue::get_dialogue(id) {
                // 已有对话：直接续聊。
                Ok(Some(_)) => Ok((id.to_string(), false)),
                // 对话不存在：以该 uuid 新建对话（默认不显示，供 plugins_uid / 插件回调用；
                // 请求显式传 show_status=1 时创建可见对话，如 workspace 文件对话）。
                // 新建时若该 uuid 对应插件 skills，则写入 system_prompt。
                Ok(None) => {
                    let show_status = req.show_status.unwrap_or(2);
                    let skills_key = plugin_uuid.unwrap_or(id);
                    let system_prompt = skills::skills_for(Some(skills_key), None);
                    let uuid = dialogue::create_dialogue_with(
                        Some(id),
                        &title,
                        show_status,
                        system_prompt.as_deref(),
                    )
                    .map_err(|e| ChatError::Create(e.to_string()))?;
                    Ok((uuid, true))
                }
                Err(e) => Err(ChatError::Load(e.to_string())),
            }
        }
    }
}

/// 执行一次对话，返回 `{ uuid, created, content }`。
pub fn chat_message(req: &ChatDialogue) -> Result<Value, ChatError> {
    let (uuid, created) = prepare_dialogue(req)?;
    // 流程只处理已有对话。
    let flow = ChatDialogue {
        uuid: Some(uuid.clone()),
        ..req.clone()
    };
    let res = run_flow::run(&flow)?;

    Ok(json!({
        "uuid": uuid,
        "created": created,
        "content": res["content"].clone(),
    }))
}
