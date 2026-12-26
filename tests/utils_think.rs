// tests/utils_think.rs —— utils::think 的解析规则测试
use chatllm::utils::think::{
    apply_plugin_response, parse_hit, plugin_request, ThinkHit, COLLECTION, INIT_KEYWORD,
    INIT_MIN_SCORE, TOP_K,
};

#[test]
fn think_constants_are_stable() {
    assert_eq!(INIT_KEYWORD, "base");
    assert_eq!(INIT_MIN_SCORE, 0.99);
    assert_eq!(COLLECTION, "chat_think");
    assert_eq!(TOP_K, 5);
}

#[test]
fn parses_plugins_uid_from_meta() {
    let hit = serde_json::json!({
        "key": "think-base",
        "value": "系统信息助手",
        "meta": {
            "plugins_uid": "9a7f3c2e-5b1d-4e8a-9c6f-2d4b8a1e7c30"
        }
    });
    let parsed = parse_hit(&hit);
    assert_eq!(parsed.value.as_deref(), Some("系统信息助手"));
    assert_eq!(
        parsed.plugins_uid.as_deref(),
        Some("9a7f3c2e-5b1d-4e8a-9c6f-2d4b8a1e7c30")
    );
}

#[test]
fn parses_plugins_uid_from_value_json() {
    let hit = serde_json::json!({
        "key": "think-base",
        "value": "{\"plugins_uid\":\"uuid\"}"
    });
    let parsed = parse_hit(&hit);
    assert_eq!(parsed.plugins_uid.as_deref(), Some("uuid"));
}

#[test]
fn parses_prompts_and_outputs() {
    let hit = serde_json::json!({
        "value": "问候",
        "meta": { "prompts": ["问候", "系统信息"] }
    });
    let parsed = parse_hit(&hit);
    assert_eq!(parsed.prompts, vec!["问候", "系统信息"]);
    assert_eq!(parsed.outputs, vec!["问候"]);
}

#[test]
fn parses_mock_dialogue_outputs_from_meta() {
    // chat_think 中可配置模拟对话条目：meta 同时提供 prompts 与 outputs。
    let hit = serde_json::json!({
        "value": "测试对话",
        "meta": { "prompts": ["问候"], "outputs": ["测试再发送一次信息"] }
    });
    let parsed = parse_hit(&hit);
    assert_eq!(parsed.prompts, vec!["问候"]);
    assert_eq!(parsed.outputs, vec!["测试再发送一次信息"]);
    assert!(parsed.plugins_uid.is_none());
}

#[test]
fn parses_plugins_uid_from_plugin_uuid() {
    let hit = serde_json::json!({
        "value": "base",
        "meta": { "plugin_uuid": "c3b8f1d4-6e2a-4f7b-8d91-5a0c7e3b2f46" }
    });
    let parsed = parse_hit(&hit);
    assert_eq!(
        parsed.plugins_uid.as_deref(),
        Some("c3b8f1d4-6e2a-4f7b-8d91-5a0c7e3b2f46")
    );
}

#[test]
fn plugin_request_carries_text_and_empty_arrays() {
    let request = plugin_request("用户输入");
    assert_eq!(request["prompt"], "用户输入");
    assert_eq!(request["prompts"], serde_json::json!([]));
    assert_eq!(request["outputs"], serde_json::json!([]));
}

#[test]
fn apply_plugin_response_allows_empty_prompts_to_clear_default() {
    let mut hit = ThinkHit {
        value: Some("测试|回显".to_string()),
        prompts: vec!["测试|回显".to_string()],
        outputs: vec!["旧输出".to_string()],
        ..ThinkHit::default()
    };
    let response = serde_json::json!({
        "code": 200,
        "data": {
            "intent": "general",
            "prompts": [],
            "outputs": ["现在再看看对话内容。"]
        }
    });
    apply_plugin_response(&mut hit, &response);
    assert!(hit.prompts.is_empty());
    assert_eq!(hit.outputs, vec!["现在再看看对话内容。"]);
    assert_eq!(hit.value.as_deref(), Some("现在再看看对话内容。"));
}

#[test]
fn apply_plugin_response_prefers_prompts_and_outputs() {
    let mut hit = ThinkHit {
        value: Some("命中值".to_string()),
        prompts: vec!["旧提示".to_string()],
        outputs: vec!["旧输出".to_string()],
        ..ThinkHit::default()
    };
    let response = serde_json::json!({
        "code": 200,
        "data": {
            "prompts": ["问候", "系统信息"],
            "outputs": ["结果一", "结果二"]
        }
    });

    apply_plugin_response(&mut hit, &response);
    assert_eq!(hit.prompts, vec!["问候", "系统信息"]);
    assert_eq!(hit.outputs, vec!["结果一", "结果二"]);
    assert_eq!(hit.value.as_deref(), Some("结果一"));
}

#[test]
fn apply_plugin_response_falls_back_to_content() {
    let mut hit = ThinkHit::default();
    let response = serde_json::json!({
        "code": 200,
        "data": { "content": "  单条输出  " }
    });

    apply_plugin_response(&mut hit, &response);
    assert!(hit.prompts.is_empty());
    assert_eq!(hit.outputs, vec!["单条输出"]);
    assert_eq!(hit.value.as_deref(), Some("单条输出"));
}

#[test]
fn apply_plugin_response_marks_blocked() {
    let mut hit = ThinkHit {
        prompts: vec!["提示".to_string()],
        outputs: vec!["旧输出".to_string()],
        value: Some("旧输出".to_string()),
        ..ThinkHit::default()
    };
    let response = serde_json::json!({
        "code": 200,
        "data": { "blocked": true, "outputs": ["该请求未通过安全检测，已拒绝执行。"] }
    });

    apply_plugin_response(&mut hit, &response);
    assert!(hit.prompts.is_empty());
    assert_eq!(hit.blocked.as_deref(), Some("该请求未通过安全检测，已拒绝执行。"));
}

#[test]
fn apply_plugin_response_blocked_without_outputs_uses_default_reason() {
    let mut hit = ThinkHit::default();
    let response = serde_json::json!({ "code": 200, "data": { "blocked": true } });

    apply_plugin_response(&mut hit, &response);
    assert!(hit.blocked.is_some());
    assert!(hit.prompts.is_empty());
}

#[test]
fn apply_plugin_response_keeps_existing_on_empty() {
    let mut hit = ThinkHit {
        prompts: vec!["提示".to_string()],
        outputs: vec!["输出".to_string()],
        value: Some("输出".to_string()),
        ..ThinkHit::default()
    };
    apply_plugin_response(&mut hit, &serde_json::json!({ "code": 200, "data": {} }));
    assert_eq!(hit.prompts, vec!["提示"]);
    assert_eq!(hit.outputs, vec!["输出"]);
}
