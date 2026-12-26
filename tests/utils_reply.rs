// tests/utils_reply.rs —— utils::reply 的组装测试
use chatllm::utils::reply::{
    extract_outputs, from_contents, from_result, from_think, is_resource_hit, normalize_content,
    parse_hit, Reply, BASE_KEYWORD, REPLY_COLLECTION,
};
use serde_json::json;

#[test]
fn extract_outputs_keeps_only_outputs_content() {
    // 基础插件响应信封：prompts 是检索词，只展示 outputs 文本。
    let content = r#"{"data":{"prompts":["问候"],"outputs":["测试再发送一次信息"]}}"#;
    assert_eq!(
        extract_outputs(content).as_deref(),
        Some("测试再发送一次信息")
    );
    assert_eq!(normalize_content(content), "测试再发送一次信息");

    // 顶层 outputs 也兼容，多条用空行拼接。
    let content = r#"{"outputs":["第一行","  第二行  ",""]}"#;
    assert_eq!(extract_outputs(content).as_deref(), Some("第一行\n\n第二行"));

    // 普通文本与无 outputs 的 JSON 原样返回。
    assert_eq!(normalize_content("普通回复"), "普通回复");
    assert_eq!(
        normalize_content(r#"{"name":"演示","count":2}"#),
        r#"{"name":"演示","count":2}"#
    );
    assert_eq!(normalize_content(r#"{"data":{"outputs":[]}}"#), r#"{"data":{"outputs":[]}}"#);
}

#[test]
fn reply_new_normalizes_outputs_envelope() {
    let reply = Reply::new(
        r#"{"data":{"prompts":["问候"],"outputs":["测试再发送一次信息"]}}"#,
        None,
    );
    assert_eq!(reply.content, "测试再发送一次信息");
}

#[test]
fn assembles_think_and_html() {
    let reply = Reply::new("**你好**", Some("思考中".to_string()));
    assert_eq!(reply.content, "**你好**");
    assert_eq!(reply.think.as_deref(), Some("思考中"));
    // `content_html` 依赖 ./libary/parse.dll，缺失时为空，这里只校验正文与思考。
}

#[test]
fn from_contents_joins_and_falls_back() {
    let reply = from_contents(&["a".to_string(), " b ".to_string()], "input");
    assert_eq!(reply.content, "a\n\nb");

    let empty = from_contents(&[], "input");
    assert_eq!(
        empty.content,
        "未找到可以处理该请求的插件。请前往插件市场搜索并安装相关插件后再试。\n（你的输入：input）"
    );
}

#[test]
fn trims_content() {
    let reply = Reply::new("  正文  ", None);
    assert_eq!(reply.content, "正文");
    assert!(reply.think.is_none());
}

#[test]
fn from_think_uses_result() {
    // 插件不可用时回退到 think 结果。
    let reply = from_think(Some("思考结果".to_string()), "输入");
    assert_eq!(reply.content, "思考结果");
    assert!(reply.think.is_none());
}

#[test]
fn from_think_falls_back_to_input() {
    let reply = from_think(None, "输入");
    assert_eq!(
        reply.content,
        "未找到可以处理该请求的插件。请前往插件市场搜索并安装相关插件后再试。\n（你的输入：输入）"
    );
}

#[test]
fn from_result_uses_plugin_output() {
    // plugins 阶段成功后，把插件输出作为上游结果传给 reply。
    let reply = from_result(Some("插件输出".to_string()), "输入");
    assert_eq!(reply.content, "插件输出");
    assert!(reply.think.is_none());
}

#[test]
fn from_result_falls_back_to_input() {
    let reply = from_result(None, "输入");
    assert_eq!(
        reply.content,
        "未找到可以处理该请求的插件。请前往插件市场搜索并安装相关插件后再试。\n（你的输入：输入）"
    );
}

#[test]
fn parses_chat_reply_from_meta() {
    let hit = json!({
        "key": "reply-sys-info",
        "meta": {
            "plugins_uid": "6f2b8d41-9c3a-4e7b-8d5f-1a2c3e4b5d60",
            "plugin_name": "reply_sys_info"
        }
    });
    let parsed = parse_hit(&hit).expect("应解析成功");
    assert_eq!(
        parsed.plugins_uid.as_deref(),
        Some("6f2b8d41-9c3a-4e7b-8d5f-1a2c3e4b5d60")
    );
}

#[test]
fn parses_chat_reply_from_value() {
    let hit = json!({
        "key": "reply-value",
        "value": "{\"plugins_uid\":\"6f2b8d41-9c3a-4e7b-8d5f-1a2c3e4b5d60\"}"
    });
    let parsed = parse_hit(&hit).expect("应解析成功");
    assert_eq!(
        parsed.plugins_uid.as_deref(),
        Some("6f2b8d41-9c3a-4e7b-8d5f-1a2c3e4b5d60")
    );
}

#[test]
fn parses_chat_reply_from_plugin_uuid() {
    // kv `chat_reply` 记录由 prompts 同步生成，meta 用 plugin_uuid / plugin_name。
    let hit = json!({
        "key": "2b7e9c41-5d83-4a6f-b0e4-7c19d2f8a365:prompt:reply_base_call_base",
        "value": "base",
        "meta": {
            "kind": "prompt",
            "plugin_name": "reply_base_call",
            "plugin_uuid": "2b7e9c41-5d83-4a6f-b0e4-7c19d2f8a365"
        }
    });
    let parsed = parse_hit(&hit).expect("应解析成功");
    assert_eq!(
        parsed.plugins_uid.as_deref(),
        Some("2b7e9c41-5d83-4a6f-b0e4-7c19d2f8a365")
    );
    assert!(!is_resource_hit(&hit), "有 plugin_uuid 时不应视为资源命中");
}

#[test]
fn rejects_chat_reply_without_plugin() {
    assert!(parse_hit(&json!({ "key": "empty" })).is_none());
}

#[test]
fn reply_collection_is_chat_reply() {
    assert_eq!(REPLY_COLLECTION, "chat_reply");
}

#[test]
fn detects_resource_hit_without_plugin() {
    let hit = json!({
        "key": "reply-sys-info:skill:main",
        "meta": {
            "plugin_name": "reply_sys_info",
            "kind": "skill"
        }
    });
    assert!(is_resource_hit(&hit));
    assert!(parse_hit(&hit).is_none());
}

#[test]
fn reply_uses_base_as_default_category_keyword() {
    assert_eq!(BASE_KEYWORD, "base");
}
