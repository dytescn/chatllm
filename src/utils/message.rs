// src/utils/message.rs
//! 对话消息：存于 `./designdb/<dialogue_id>` 的 `messages` 集合。
//!
//! 写入消息时同步维护 `dialogue.message_count` 与 `dialogue.last_seq`。

use crate::utils::db::{db_query, db_update};
use crate::utils::designdb;
use crate::utils::dialogue::{is_valid_uuid, DIALOGUE_DB};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use crate::utils::time::now_ms;

/// designdb 中存放消息的集合名。
pub(crate) const MESSAGES: &str = "messages";

const DEFAULT_MSG_LIMIT: i64 = 20;
const MAX_MSG_LIMIT: i64 = 100;

fn as_i64(value: Option<&Value>, default: i64) -> i64 {
    match value {
        Some(Value::Number(n)) => n.as_i64().unwrap_or(default),
        Some(Value::String(s)) => s.parse::<i64>().unwrap_or(default),
        _ => default,
    }
}

fn normalize_message(mut doc: Value) -> Value {
    if let Some(obj) = doc.as_object_mut() {
        if let Some(uuid) = obj.remove("_id") {
            obj.insert("uuid".to_string(), uuid);
        }
        if let Some(seq) = obj.get("seq").cloned() {
            obj.insert("id".to_string(), seq);
        }
    }
    doc
}

/// 追加一条文本消息，并把 `dialogue.last_seq` / `message_count` 加一。
pub fn append_message(uuid: &str, role: &str, content: &str) -> Result<()> {
    
    insert_message(uuid, role, Value::String(content.to_string()))?;
    Ok(())
}

/// 单独追加一条阶段消息（`think` / `plugins` / `reply`）。
///
/// `content` 为该阶段的 JSON 对象，与轮次记录 `content` 数组中的元素一致。
pub fn append_phase(uuid: &str, phase: &str, content: Value) -> Result<()> {
    
    insert_message(uuid, phase, content)?;
    Ok(())
}

/// 插入一条消息，并把 `dialogue.last_seq` / `message_count` 加一。
fn insert_message(uuid: &str, role: &str, content: Value) -> Result<()> {
    if !is_valid_uuid(uuid) {
        bail!("非法 uuid: {}", uuid);
    }

    let rows = db_query(
        DIALOGUE_DB,
        &format!(
            "SELECT last_seq, message_count FROM dialogue WHERE id = '{}' LIMIT 1",
            uuid
        ),
    )?;
    let Some(current) = rows.first() else {
        bail!("对话不存在: {}", uuid);
    };

    let last_seq = as_i64(current.get("last_seq"), 0);
    let seq = last_seq + 1;
    let now = now_ms();
    let message_id = uuid::Uuid::new_v4().to_string();

    let doc = json!({
        "_id": message_id,
        "dialogue_id": uuid,
        "seq": seq,
        "role": role,
        "content": content,
        "created_at": now,
    });
    designdb::insert(uuid, MESSAGES, doc).with_context(|| format!("写 {} 消息失败", uuid))?;

    db_update(
        DIALOGUE_DB,
        &format!(
            "UPDATE dialogue
             SET last_seq = {}, message_count = message_count + 1, updated_at = datetime('now')
             WHERE id = '{}'",
            seq, uuid
        ),
    )
    .with_context(|| format!("刷新 {} 计数失败", uuid))?;

    
    Ok(())
}

/// 轮次记录引用：用于后续阶段增量写入。
#[derive(Debug, Clone)]
pub struct RoundRef {
    pub message_id: String,
    pub seq: i64,
}

/// 开始一条轮次记录，并同步对话计数。
///
/// `user` 为本轮用户输入（参与模型上下文），`display` 为可选的展示文本
/// （仅用于消息列表展示，`None` 或等于 `user` 时不单独保存）；
/// `content` 为初始阶段内容（通常是 `think`），后续阶段与 `sys` 内容用
/// [`update_round`] 补齐。
pub fn start_round(
    uuid: &str,
    user: &str,
    display: Option<&str>,
    files: &[Value],
    content: Value,
) -> Result<RoundRef> {
    
    if !is_valid_uuid(uuid) {
        bail!("非法 uuid: {}", uuid);
    }

    let rows = db_query(
        DIALOGUE_DB,
        &format!(
            "SELECT last_seq, message_count FROM dialogue WHERE id = '{}' LIMIT 1",
            uuid
        ),
    )?;
    let Some(current) = rows.first() else {
        bail!("对话不存在: {}", uuid);
    };

    let last_seq = as_i64(current.get("last_seq"), 0);
    let seq = last_seq + 1;
    let now = now_ms();
    let message_id = uuid::Uuid::new_v4().to_string();

    let mut user_obj = serde_json::Map::new();
    user_obj.insert("content".to_string(), Value::String(user.to_string()));
    user_obj.insert("files".to_string(), json!(files));
    if let Some(display) = display
        .map(str::trim)
        .filter(|text| !text.is_empty() && *text != user)
    {
        user_obj.insert("display".to_string(), Value::String(display.to_string()));
    }

    let doc = json!({
        "_id": message_id,
        "dialogue_id": uuid,
        "seq": seq,
        "user": Value::Object(user_obj),
        "content": content,
        "status": "ok",
        "created_at": now,
    });
    designdb::insert(uuid, MESSAGES, doc).with_context(|| format!("写 {} 轮次记录失败", uuid))?;

    db_update(
        DIALOGUE_DB,
        &format!(
            "UPDATE dialogue
             SET last_seq = {}, message_count = message_count + 1, updated_at = datetime('now')
             WHERE id = '{}'",
            seq, uuid
        ),
    )
    .with_context(|| format!("刷新 {} 计数失败", uuid))?;

    
    Ok(RoundRef { message_id, seq })
}

/// 用最新内容覆盖轮次记录的 `content`（按 `_id` 定位）。
///
/// `sys` 非空时同时写入系统回答内容。
pub fn update_round(
    uuid: &str,
    round: &RoundRef,
    content: &Value,
    sys: Option<&str>,
) -> Result<()> {
    
    if !is_valid_uuid(uuid) {
        bail!("非法 uuid: {}", uuid);
    }
    let mut set = json!({ "content": content });
    if let Some(sys) = sys {
        set["sys"] = json!({ "content": sys });
    }
    designdb::update(
        uuid,
        MESSAGES,
        Some(json!({ "_id": round.message_id })),
        json!({ "$set": set }),
    )
    .with_context(|| format!("更新 {} 轮次记录失败", uuid))?;
    Ok(())
}

/// 读取对话中的全部文档（含轮次记录），按 seq 升序。
fn query_all_messages(uuid: &str) -> Result<Vec<Value>> {
    if !is_valid_uuid(uuid) {
        bail!("非法 uuid: {}", uuid);
    }
    let mut all = designdb::query_all(uuid, MESSAGES, Some(json!({})), Some(json!({ "seq": 1 })))?;
    all.sort_by_key(|m| as_i64(m.get("seq"), 0));
    Ok(all)
}

/// 轮次流程摘要里单个字符串字段的截断长度。
const FLOW_SHORT_LIMIT: usize = 2000;
/// 轮次流程摘要里 response / 输出数组的截断长度。
const FLOW_TEXT_LIMIT: usize = 4000;

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

fn truncate_value_strings(value: &Value, max: usize) -> Value {
    match value {
        Value::String(text) => Value::String(truncate_chars(text, max)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| truncate_value_strings(item, max)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), truncate_value_strings(item, max)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn duration_between(value: &Value, start_key: &str, end_key: &str) -> Option<i64> {
    let start = value.get(start_key).and_then(Value::as_i64)?;
    let end = value.get(end_key).and_then(Value::as_i64)?;
    (end >= start).then_some(end - start)
}

fn flow_call(call: &Value) -> Value {
    if !call.is_object() {
        return call.clone();
    }
    let mut out = serde_json::Map::new();
    for field in [
        "step",
        "plugin",
        "plugin_uuid",
        "plugins_type",
        "taskflow",
        "callback",
        "callbacks",
        "prompt",
        "status",
        "error",
        "start_time",
        "end_time",
    ] {
        if let Some(value) = call.get(field) {
            let value = match value {
                Value::String(text) if field == "prompt" || field == "error" => {
                    Value::String(truncate_chars(text, FLOW_SHORT_LIMIT))
                }
                other => other.clone(),
            };
            out.insert(field.to_string(), value);
        }
    }
    if let Some(duration) = duration_between(call, "start_time", "end_time") {
        out.insert("duration_ms".to_string(), json!(duration));
    }
    if let Some(params) = call.get("params") {
        out.insert(
            "params".to_string(),
            truncate_value_strings(params, FLOW_SHORT_LIMIT),
        );
    }
    if let Some(response) = call.get("response") {
        out.insert(
            "response".to_string(),
            truncate_value_strings(response, FLOW_TEXT_LIMIT),
        );
    }
    Value::Object(out)
}

fn flow_stage(key: &str, stage: &Value) -> Option<Value> {
    if !stage.is_object() {
        return None;
    }
    let mut out = serde_json::Map::new();
    out.insert("key".to_string(), Value::String(key.to_string()));
    for field in ["status", "start_time", "end_time"] {
        if let Some(value) = stage.get(field) {
            out.insert(field.to_string(), value.clone());
        }
    }
    if let Some(duration) = duration_between(stage, "start_time", "end_time") {
        out.insert("duration_ms".to_string(), json!(duration));
    }
    if let Some(input) = stage.get("input") {
        out.insert(
            "input".to_string(),
            truncate_value_strings(input, FLOW_SHORT_LIMIT),
        );
    }
    for field in ["prompts", "inputs", "outputs"] {
        if let Some(value) = stage.get(field) {
            out.insert(
                field.to_string(),
                truncate_value_strings(value, FLOW_TEXT_LIMIT),
            );
        }
    }
    if let Some(calls) = stage.get("calls").and_then(Value::as_array) {
        out.insert(
            "calls".to_string(),
            Value::Array(calls.iter().map(flow_call).collect()),
        );
    }
    Some(Value::Object(out))
}

/// 从轮次记录生成展示用流程摘要（think → plugins → reply）。
fn round_flow(doc: &Value) -> Option<Value> {
    let round = doc.get("content")?.as_array()?.first()?;
    let mut stages = Vec::new();
    for key in ["think", "plugins", "reply"] {
        if let Some(stage) = round.get(key).and_then(|stage| flow_stage(key, stage)) {
            stages.push(stage);
        }
    }
    if stages.is_empty() {
        return None;
    }
    let mut flow = serde_json::Map::new();
    flow.insert(
        "status".to_string(),
        doc.get("status").cloned().unwrap_or_else(|| json!("ok")),
    );
    let start = stages
        .iter()
        .filter_map(|stage| stage.get("start_time").and_then(Value::as_i64))
        .min();
    let end = stages
        .iter()
        .filter_map(|stage| stage.get("end_time").and_then(Value::as_i64))
        .max();
    if let (Some(start), Some(end)) = (start, end) {
        if end >= start {
            flow.insert("start_time".to_string(), json!(start));
            flow.insert("end_time".to_string(), json!(end));
            flow.insert("duration_ms".to_string(), json!(end - start));
        }
    }
    flow.insert("stages".to_string(), Value::Array(stages));
    Some(Value::Object(flow))
}

/// 把存储文档转换为展示用聊天消息（保持原文档的 `seq` / `_id`，便于分页游标不变）：
/// - 轮次记录（含 `user` 字段、无 `role`）→ `role = "user"`，正文优先取
///   `user.display`，否则取 `user.content`；
/// - 普通 `user` / `assistant` 消息 → 保留正文文本；
/// - 阶段消息（`think` / `plugins` / `reply`）与无法识别的记录 → 不展示（返回 None）。
fn to_display_message(mut doc: Value) -> Option<Value> {
    let role = doc
        .get("role")
        .and_then(Value::as_str)
        .map(str::to_string);
    match role.as_deref() {
        Some("user") | Some("assistant") => {
            let text = match doc.get("content") {
                Some(Value::String(text)) => text.clone(),
                Some(other) => other.to_string(),
                None => String::new(),
            };
            // 历史数据兼容：assistant 内容是插件/模型的 JSON 信封时只展示 outputs。
            let text = if role.as_deref() == Some("assistant") {
                crate::utils::reply::normalize_content(&text)
            } else {
                text
            };
            if let Some(obj) = doc.as_object_mut() {
                obj.insert("content".to_string(), Value::String(text));
                obj.insert("content_html".to_string(), Value::String(String::new()));
            }
            Some(doc)
        }
        // 过程阶段（思考 / 插件 / 回复）与其它未知角色不进入聊天消息列表。
        Some(_) => None,
        None => {
            let user = doc.get("user")?;
            let display_content = user
                .get("display")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string);
            let user_content = display_content.or_else(|| {
                user.get("content")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })?;
            let files = user
                .get("files")
                .cloned()
                .unwrap_or_else(|| json!([]));
            if let Some(obj) = doc.as_object_mut() {
                obj.insert("role".to_string(), Value::String("user".to_string()));
                obj.insert("content".to_string(), Value::String(user_content));
                obj.insert("content_html".to_string(), Value::String(String::new()));
                obj.insert("files".to_string(), files);
                // 列表不返回轮次内部的流程数据（`flow` 摘要单独附加）。
                obj.remove("user");
                obj.remove("sys");
            }
            Some(doc)
        }
    }
}

/// 将全部存储文档转换为展示消息，并把轮次流程摘要附加到对应的 assistant 消息
/// （没有 assistant 时回退到该轮 user 消息）。
fn display_messages(all: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut pending_flow: Option<Value> = None;
    let mut pending_user_index: Option<usize> = None;

    for doc in all {
        let role = doc
            .get("role")
            .and_then(Value::as_str)
            .map(str::to_string);
        let flow = if role.is_none() {
            round_flow(&doc)
        } else {
            None
        };
        let Some(mut display) = to_display_message(doc) else {
            continue;
        };
        if role.as_deref() == Some("assistant") {
            if let Some(flow) = pending_flow.take() {
                display["flow"] = flow;
            }
            pending_user_index = None;
        } else {
            if let Some(flow) = flow {
                pending_flow = Some(flow);
                pending_user_index = Some(out.len());
            } else {
                if let Some(flow) = pending_flow.take() {
                    if let Some(index) = pending_user_index {
                        if let Some(item) = out.get_mut(index) {
                            item["flow"] = flow;
                        }
                    }
                }
                pending_user_index = None;
            }
        }
        out.push(display);
    }

    if let Some(flow) = pending_flow {
        if let Some(index) = pending_user_index {
            if let Some(item) = out.get_mut(index) {
                item["flow"] = flow;
            }
        }
    }
    out
}

/// 读取某对话的 user / assistant 上下文（按 seq 升序）。
///
/// 普通 `user` / `assistant` 消息原样返回；轮次记录从 `user` / `sys` 字段
/// 还原为对应的上下文消息。
pub fn message_history(uuid: &str) -> Result<Vec<Value>> {
    let all = query_all_messages(uuid)?;
    let mut history = Vec::new();
    // 轮次记录已输出 sys 最终回答时，紧随其后且内容相同的 assistant 消息不重复入上下文。
    let mut pending_sys: Option<String> = None;
    for message in all {
        match message.get("role").and_then(Value::as_str) {
            // 兼容早期单独写入的 user / assistant 消息。
            Some("user") => {
                pending_sys = None;
                history.push(message);
            }
            Some("assistant") => {
                let content = message
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let duplicate = pending_sys.as_deref() == Some(content);
                pending_sys = None;
                if !duplicate {
                    history.push(message);
                }
            }
            // 阶段消息（think / plugins / reply 等）不进入上下文，也不打断轮次的 pending_sys。
            Some(_) => {}
            None => {
                pending_sys = None;
                if let Some(content) = message
                    .get("user")
                    .and_then(|user| user.get("content"))
                    .and_then(Value::as_str)
                {
                    let mut item = json!({ "role": "user", "content": content });
                    if let Some(files) = message
                        .get("user")
                        .and_then(|user| user.get("files"))
                        .filter(|files| files.as_array().map(|a| !a.is_empty()).unwrap_or(false))
                    {
                        item["files"] = files.clone();
                    }
                    history.push(item);
                }
                if let Some(content) = message
                    .get("sys")
                    .and_then(|sys| sys.get("content"))
                    .and_then(Value::as_str)
                {
                    history.push(json!({ "role": "assistant", "content": content }));
                    pending_sys = Some(content.to_string());
                }
            }
        }
    }
    
    Ok(history)
}

/// 按 `before_id` / `after_id` 游标分页读取消息，并附带 `content_html`。
pub fn list_messages(
    uuid: &str,
    before_id: Option<i64>,
    after_id: Option<i64>,
    limit: Option<i64>,
) -> Result<Value> {
    
    if !is_valid_uuid(uuid) {
        bail!("非法 uuid: {}", uuid);
    }
    let limit = limit.unwrap_or(DEFAULT_MSG_LIMIT).clamp(1, MAX_MSG_LIMIT);
    // 仅展示对话消息（user / assistant）；轮次记录还原为 user，阶段消息不展示，
    // 轮次流程摘要（think / plugins / reply）附加到对应的 assistant 消息上。
    let all: Vec<Value> = display_messages(query_all_messages(uuid)?);

    let seq_of = |m: &Value| as_i64(m.get("seq"), 0);
    let has_more_before;
    let has_more_after;

    let selected: Vec<Value> = if let Some(before) = before_id {
        let candidates: Vec<Value> = all.iter().filter(|m| seq_of(m) < before).cloned().collect();
        has_more_before = candidates.len() as i64 > limit;
        has_more_after = all.iter().any(|m| seq_of(m) >= before);
        let start = candidates.len().saturating_sub(limit as usize);
        candidates[start..].to_vec()
    } else if let Some(after) = after_id {
        let candidates: Vec<Value> = all.iter().filter(|m| seq_of(m) > after).cloned().collect();
        has_more_after = candidates.len() as i64 > limit;
        has_more_before = all.iter().any(|m| seq_of(m) <= after);
        candidates.into_iter().take(limit as usize).collect()
    } else {
        has_more_before = all.len() as i64 > limit;
        has_more_after = false;
        let start = all.len().saturating_sub(limit as usize);
        all[start..].to_vec()
    };

    let mut list: Vec<Value> = selected.into_iter().map(normalize_message).collect();
    list.sort_by_key(|m| as_i64(m.get("id"), 0));

    let first_id = list
        .first()
        .and_then(|r| r.get("id"))
        .and_then(Value::as_i64);
    let last_id = list
        .last()
        .and_then(|r| r.get("id"))
        .and_then(Value::as_i64);

    
    Ok(json!({
        "list": list,
        "limit": limit,
        "first_id": first_id,
        "last_id": last_id,
        "has_more_before": has_more_before,
        "has_more_after": has_more_after,
    }))
}

