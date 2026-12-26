// tests/utils_message.rs —— utils::message 的轮次 / 阶段消息完整流程
mod common;

use chatllm::utils::{dialogue, message};
use serde_json::json;

#[test]
fn round_and_phase_messages_complete_flow() {
    if !common::db_ready() {
        return common::skip("message 轮次 / 阶段消息");
    }

    let uuid = dialogue::create_dialogue_with(None, "message 流程测试", 1, None)
        .expect("创建测试对话失败");

    let user = "用户输入";
    let sys = "系统回答";

    // 轮次记录按阶段增量写入：think → plugins → reply + sys。
    let round = message::start_round(
        &uuid,
        user,
        None,
        &[],
        json!([{ "think": { "status": "ok" } }]),
    )
    .expect("开始轮次失败");
    message::update_round(
        &uuid,
        &round,
        &json!([{ "think": { "status": "ok" }, "plugins": { "status": "skipped" } }]),
        None,
    )
    .expect("更新 plugins 阶段失败");
    message::update_round(
        &uuid,
        &round,
        &json!([{
            "think": { "status": "ok" },
            "plugins": { "status": "skipped" },
            "reply": { "status": "ok" }
        }]),
        Some(sys),
    )
    .expect("更新 reply 阶段失败");

    // 阶段消息单独插入。
    message::append_phase(&uuid, "think", json!({ "status": "ok" })).expect("写 think 失败");
    message::append_phase(&uuid, "plugins", json!({ "status": "skipped" }))
        .expect("写 plugins 失败");
    message::append_phase(&uuid, "reply", json!({ "status": "ok" })).expect("写 reply 失败");

    // 展示列表：轮次记录还原为 user，阶段消息（think / plugins / reply）不展示。
    let list = message::list_messages(&uuid, None, None, Some(20)).expect("读取消息失败");
    let rows = list["list"].as_array().expect("list 应为数组");
    assert_eq!(rows.len(), 1);
    assert_eq!(list["last_id"], 1);
    assert_eq!(rows[0]["role"], "user");
    assert_eq!(rows[0]["content"], user);
    assert_eq!(rows[0]["content_html"], "");
    assert!(
        rows.iter().all(|row| row.get("user").is_none() && row.get("sys").is_none()),
        "列表不应返回轮次内部数据"
    );
    for phase in ["think", "plugins", "reply"] {
        assert!(
            !rows.iter().any(|row| row["role"] == phase),
            "{phase} 阶段消息不应出现在列表"
        );
    }

    // 追加最终回答后，列表按 user → assistant 展示。
    dialogue::append_assistant(&uuid, sys).expect("写 assistant 失败");
    let list = message::list_messages(&uuid, None, None, Some(20)).expect("读取消息失败");
    let rows = list["list"].as_array().expect("list 应为数组");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["role"], "user");
    assert_eq!(rows[0]["content"], user);
    assert_eq!(rows[1]["role"], "assistant");
    assert_eq!(rows[1]["content"], sys);
    assert_eq!(list["last_id"], 5);
    // 轮次流程摘要附加在 assistant 消息上（think → plugins → reply）。
    let stages = rows[1]["flow"]["stages"]
        .as_array()
        .expect("assistant 应包含 flow.stages");
    let keys: Vec<&str> = stages
        .iter()
        .filter_map(|stage| stage["key"].as_str())
        .collect();
    assert_eq!(keys, vec!["think", "plugins", "reply"]);

    // 上下文只还原 user / assistant。
    let history = message::message_history(&uuid).expect("读取上下文失败");
    assert_eq!(history.len(), 2);
    assert_eq!(history[0]["role"], "user");
    assert_eq!(history[0]["content"], user);
    assert_eq!(history[1]["role"], "assistant");
    assert_eq!(history[1]["content"], sys);

    dialogue::delete_dialogue(&uuid).expect("删除测试对话失败");
}

#[test]
fn round_display_content_is_separate_from_model_context() {
    if !common::db_ready() {
        return common::skip("message display_prompt");
    }

    let uuid = dialogue::create_dialogue_with(None, "display_prompt 测试", 1, None)
        .expect("创建测试对话失败");

    let user = "完整上下文";
    let display = "用户看到的文本";
    let sys = "回答";
    let round = message::start_round(
        &uuid,
        user,
        Some(display),
        &[],
        json!([{ "think": { "status": "ok" } }]),
    )
    .expect("开始轮次失败");
    message::update_round(
        &uuid,
        &round,
        &json!([{ "think": { "status": "ok" } }]),
        Some(sys),
    )
    .expect("更新轮次失败");
    dialogue::append_assistant(&uuid, sys).expect("写 assistant 失败");

    let list = message::list_messages(&uuid, None, None, Some(20)).expect("读取消息失败");
    let rows = list["list"].as_array().expect("list 应为数组");
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["content"], display);
    assert_eq!(rows[1]["content"], sys);

    // 模型上下文仍使用完整内容，不暴露展示文本。
    let history = message::message_history(&uuid).expect("读取上下文失败");
    assert_eq!(history.len(), 2);
    assert_eq!(history[0]["content"], user);

    dialogue::delete_dialogue(&uuid).expect("删除测试对话失败");
}

#[test]
fn assistant_outputs_envelope_displays_only_outputs() {
    if !common::db_ready() {
        return common::skip("message outputs 信封展示");
    }

    let uuid = dialogue::create_dialogue_with(None, "outputs 信封展示测试", 1, None)
        .expect("创建测试对话失败");
    let envelope = r#"{"data":{"prompts":["问候"],"outputs":["测试再发送一次信息"]}}"#;
    dialogue::append_assistant(&uuid, envelope).expect("写 assistant 失败");

    let list = message::list_messages(&uuid, None, None, Some(20)).expect("读取消息失败");
    let rows = list["list"].as_array().expect("list 应为数组");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["role"], "assistant");
    assert_eq!(rows[0]["content"], "测试再发送一次信息");

    dialogue::delete_dialogue(&uuid).expect("删除测试对话失败");
}
