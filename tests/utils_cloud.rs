// tests/utils_cloud.rs —— utils::cloud 的上下文预算裁剪测试
use chatllm::utils::cloud::{
    trim_history, truncate_head_tail, CLOUD_MAX_ATTEMPTS, HISTORY_MAX_MESSAGE_CHARS,
    HISTORY_MAX_MESSAGES, HISTORY_MAX_TOTAL_CHARS,
};
use serde_json::{json, Value};

#[test]
fn cloud_budget_constants_are_stable() {
    assert_eq!(HISTORY_MAX_MESSAGES, 20);
    assert_eq!(HISTORY_MAX_MESSAGE_CHARS, 8000);
    assert_eq!(HISTORY_MAX_TOTAL_CHARS, 24000);
    assert_eq!(CLOUD_MAX_ATTEMPTS, 3);
}

#[test]
fn truncate_head_tail_keeps_short_text() {
    assert_eq!(truncate_head_tail("你好", 10), "你好");
    assert_eq!(truncate_head_tail("", 0), "");
}

#[test]
fn truncate_head_tail_keeps_head_and_tail() {
    let text: String = (0..1000).map(|i| if i % 10 == 0 { '中' } else { 'a' }).collect();
    let trimmed = truncate_head_tail(&text, 200);
    assert!(trimmed.chars().count() <= 200);
    assert!(trimmed.contains("已截断"));
    assert!(trimmed.starts_with("中aaaaaaaa"));
    assert!(trimmed.ends_with('a'));
}

#[test]
fn trim_history_truncates_single_message() {
    let messages = vec![json!({ "role": "user", "content": "x".repeat(20000) })];
    let trimmed = trim_history(messages);
    assert_eq!(trimmed.len(), 1);
    let content = trimmed[0]["content"].as_str().unwrap();
    assert!(content.chars().count() <= HISTORY_MAX_MESSAGE_CHARS);
    assert!(content.contains("已截断"));
}

#[test]
fn trim_history_drops_oldest_over_budget() {
    let messages: Vec<Value> = (0..15)
        .map(|i| {
            let mut text = format!("msg-{i:02}-");
            text.push_str(&"x".repeat(3000));
            json!({ "role": if i % 2 == 0 { "user" } else { "assistant" }, "content": text })
        })
        .collect();
    let trimmed = trim_history(messages);
    assert!(trimmed.len() < 15, "超出总预算时应丢弃更早的消息");
    let total: usize = trimmed
        .iter()
        .map(|m| m["content"].as_str().unwrap().chars().count())
        .sum();
    assert!(total <= HISTORY_MAX_TOTAL_CHARS);
    // 保留的是最新的消息，且顺序保持原样。
    assert!(trimmed.last().unwrap()["content"]
        .as_str()
        .unwrap()
        .starts_with("msg-14-"));
    assert!(trimmed[0]["content"]
        .as_str()
        .unwrap()
        .starts_with("msg-0"));
}

#[test]
fn trim_history_limits_message_count() {
    let messages: Vec<Value> = (0..30)
        .map(|i| json!({ "role": "user", "content": format!("m{i}") }))
        .collect();
    let trimmed = trim_history(messages);
    assert_eq!(trimmed.len(), HISTORY_MAX_MESSAGES);
    assert_eq!(trimmed[0]["content"], json!("m10"));
    assert_eq!(trimmed[19]["content"], json!("m29"));
}
