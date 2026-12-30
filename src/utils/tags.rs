//! 会话标签：`dialogue` 库中的 `dialogue_tag` 与 `dialogue_tag_rel` 表。
//!
//! - `dialogue_tag`：标签定义（id / name / color）；
//! - `dialogue_tag_rel`：对话与标签的多对多关联。
//!
//! 表结构以 `docs/db/dialogue.md` 为准，由 `setup.json` 与 `dialogue::ensure_schema`
//! 幂等创建。

use crate::utils::db::{db_delete, db_execute, db_query, db_update};
use crate::utils::dialogue::{ensure_schema, esc, get_dialogue, is_valid_uuid};
use crate::utils::errcode::ChatError;
use serde_json::{Value, json};
use std::collections::HashSet;

/// 标签与对话索引共用 `dialogue.db`。
const TAGS_DB: &str = "dialogue";
/// 标签名称最大字符数（按 Unicode 字符计）。
const MAX_TAG_NAME_CHARS: usize = 24;

const SELECT_TAG_COLUMNS: &str =
    "t.id, t.name, t.color, t.created_at, t.updated_at";

fn clean_name(raw: &str) -> Result<String, ChatError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(ChatError::Tag("标签名称不能为空".to_string()));
    }
    if name.chars().count() > MAX_TAG_NAME_CHARS {
        return Err(ChatError::Tag(format!(
            "标签名称过长（最多 {} 个字符）",
            MAX_TAG_NAME_CHARS
        )));
    }
    Ok(name.to_string())
}

/// 归一化颜色值：只保留 `#` / 字母 / 数字 / `-` / `_`，最长 16 个字符。
fn clean_color(raw: Option<&str>) -> String {
    raw.unwrap_or("")
        .trim()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '#' | '-' | '_'))
        .take(16)
        .collect()
}

/// 补齐标签行的默认字段与数值类型。
fn normalize_tag_row(mut row: Value) -> Value {
    if let Some(obj) = row.as_object_mut() {
        if !obj.contains_key("color") {
            obj.insert("color".to_string(), json!(""));
        }
        if let Some(count) = obj.get("dialogue_count").cloned() {
            let value = match count {
                Value::Number(n) => n.as_i64().unwrap_or(0),
                Value::String(s) => s.parse::<i64>().unwrap_or(0),
                _ => 0,
            };
            obj.insert("dialogue_count".to_string(), json!(value));
        }
    }
    row
}

fn find_tag(id: &str) -> Result<Option<Value>, ChatError> {
    let rows = db_query(
        TAGS_DB,
        &format!(
            "SELECT {} FROM dialogue_tag t WHERE t.id = {} LIMIT 1",
            SELECT_TAG_COLUMNS,
            esc(id)
        ),
    )
    .map_err(|e| ChatError::Load(e.to_string()))?;
    Ok(rows.into_iter().next().map(normalize_tag_row))
}

/// 列出全部标签（含关联对话数量）。
pub fn list_tags() -> Result<Value, ChatError> {
    ensure_schema().map_err(|e| ChatError::Load(e.to_string()))?;
    let rows = db_query(
        TAGS_DB,
        &format!(
            "SELECT {}, (SELECT count(*) FROM dialogue_tag_rel r WHERE r.tag_id = t.id) AS dialogue_count
             FROM dialogue_tag t
             ORDER BY t.name COLLATE NOCASE ASC, t.id ASC",
            SELECT_TAG_COLUMNS
        ),
    )
    .map_err(|e| ChatError::Load(e.to_string()))?;
    let list: Vec<Value> = rows.into_iter().map(normalize_tag_row).collect();
    Ok(json!({ "list": list }))
}

/// 创建标签；同名标签已存在时直接返回已有标签（幂等）。
pub fn create_tag(name: &str, color: Option<&str>) -> Result<Value, ChatError> {
    let name = clean_name(name)?;
    let color = clean_color(color);
    ensure_schema().map_err(|e| ChatError::Load(e.to_string()))?;

    let existing = db_query(
        TAGS_DB,
        &format!(
            "SELECT {} FROM dialogue_tag t WHERE t.name = {} LIMIT 1",
            SELECT_TAG_COLUMNS,
            esc(&name)
        ),
    )
    .map_err(|e| ChatError::Load(e.to_string()))?;
    if let Some(row) = existing.into_iter().next() {
        return Ok(normalize_tag_row(row));
    }

    let id = uuid::Uuid::new_v4().to_string();
    db_execute(
        TAGS_DB,
        &format!(
            "INSERT INTO dialogue_tag (id, name, color, created_at, updated_at)
             VALUES ({}, {}, {}, datetime('now'), datetime('now'))",
            esc(&id),
            esc(&name),
            esc(&color)
        ),
    )
    .map_err(|e| ChatError::Create(e.to_string()))?;
    find_tag(&id)?.ok_or_else(|| ChatError::Tag("创建标签后未能读取".to_string()))
}

/// 更新标签名称 / 颜色；`None` 表示不修改该字段。
pub fn update_tag(
    id: &str,
    name: Option<&str>,
    color: Option<&str>,
) -> Result<Value, ChatError> {
    let id = id.trim();
    if id.is_empty() {
        return Err(ChatError::Tag("缺少标签 id".to_string()));
    }
    ensure_schema().map_err(|e| ChatError::Load(e.to_string()))?;
    if find_tag(id)?.is_none() {
        return Err(ChatError::Tag(format!("标签不存在: {}", id)));
    }

    let mut sets: Vec<String> = Vec::new();
    if let Some(name) = name {
        let name = clean_name(name)?;
        let duplicate = db_query(
            TAGS_DB,
            &format!(
                "SELECT id FROM dialogue_tag WHERE name = {} AND id != {} LIMIT 1",
                esc(&name),
                esc(id)
            ),
        )
        .map_err(|e| ChatError::Load(e.to_string()))?;
        if !duplicate.is_empty() {
            return Err(ChatError::Tag(format!("标签名称已存在: {}", name)));
        }
        sets.push(format!("name = {}", esc(&name)));
    }
    if let Some(color) = color {
        sets.push(format!("color = {}", esc(&clean_color(Some(color)))));
    }
    if sets.is_empty() {
        return find_tag(id)?.ok_or_else(|| ChatError::Tag(format!("标签不存在: {}", id)));
    }
    sets.push("updated_at = datetime('now')".to_string());
    db_update(
        TAGS_DB,
        &format!(
            "UPDATE dialogue_tag SET {} WHERE id = {}",
            sets.join(", "),
            esc(id)
        ),
    )
    .map_err(|e| ChatError::Load(e.to_string()))?;
    find_tag(id)?.ok_or_else(|| ChatError::Tag(format!("标签不存在: {}", id)))
}

/// 删除标签及其全部对话关联。
pub fn delete_tag(id: &str) -> Result<Value, ChatError> {
    let id = id.trim();
    if id.is_empty() {
        return Err(ChatError::Tag("缺少标签 id".to_string()));
    }
    ensure_schema().map_err(|e| ChatError::Load(e.to_string()))?;
    db_delete(
        TAGS_DB,
        &format!("DELETE FROM dialogue_tag_rel WHERE tag_id = {}", esc(id)),
    )
    .map_err(|e| ChatError::Load(e.to_string()))?;
    db_delete(
        TAGS_DB,
        &format!("DELETE FROM dialogue_tag WHERE id = {}", esc(id)),
    )
    .map_err(|e| ChatError::Load(e.to_string()))?;
    Ok(json!({ "id": id, "deleted": true }))
}

fn dialogue_tags_rows(dialogue_id: &str) -> Result<Vec<Value>, ChatError> {
    let rows = db_query(
        TAGS_DB,
        &format!(
            "SELECT {} FROM dialogue_tag t
             JOIN dialogue_tag_rel r ON r.tag_id = t.id
             WHERE r.dialogue_id = {}
             ORDER BY t.name COLLATE NOCASE ASC, t.id ASC",
            SELECT_TAG_COLUMNS,
            esc(dialogue_id)
        ),
    )
    .map_err(|e| ChatError::Load(e.to_string()))?;
    Ok(rows.into_iter().map(normalize_tag_row).collect())
}

/// 查询标签：传 `dialogue_id` 返回该对话的标签；不传返回全部对话-标签关联。
pub fn dialogue_tag_list(dialogue_id: Option<&str>) -> Result<Value, ChatError> {
    ensure_schema().map_err(|e| ChatError::Load(e.to_string()))?;
    match dialogue_id.map(str::trim).filter(|value| !value.is_empty()) {
        Some(id) => {
            if !is_valid_uuid(id) {
                return Err(ChatError::InvalidUuid(id.to_string()));
            }
            let list = dialogue_tags_rows(id)?;
            Ok(json!({ "dialogue_id": id, "list": list }))
        }
        None => {
            let rows = db_query(
                TAGS_DB,
                "SELECT r.dialogue_id AS dialogue_id, t.id AS tag_id, t.name AS name, t.color AS color
                 FROM dialogue_tag_rel r
                 JOIN dialogue_tag t ON t.id = r.tag_id
                 ORDER BY r.dialogue_id ASC, t.name COLLATE NOCASE ASC",
            )
            .map_err(|e| ChatError::Load(e.to_string()))?;
            Ok(json!({ "list": rows }))
        }
    }
}

/// 覆盖设置对话的标签集合：`tag_ids` 为最终保留的标签；不存在的标签 id 忽略。
pub fn set_dialogue_tags(dialogue_id: &str, tag_ids: &[String]) -> Result<Value, ChatError> {
    let id = dialogue_id.trim();
    if !is_valid_uuid(id) {
        return Err(ChatError::InvalidUuid(id.to_string()));
    }
    ensure_schema().map_err(|e| ChatError::Load(e.to_string()))?;
    let exists = get_dialogue(id)
        .map_err(|e| ChatError::Load(e.to_string()))?
        .is_some();
    if !exists {
        return Err(ChatError::Load(format!("对话不存在: {}", id)));
    }

    let valid: HashSet<String> = db_query(TAGS_DB, "SELECT id FROM dialogue_tag")
        .map_err(|e| ChatError::Load(e.to_string()))?
        .into_iter()
        .filter_map(|row| row.get("id").and_then(Value::as_str).map(str::to_string))
        .collect();

    db_delete(
        TAGS_DB,
        &format!(
            "DELETE FROM dialogue_tag_rel WHERE dialogue_id = {}",
            esc(id)
        ),
    )
    .map_err(|e| ChatError::Load(e.to_string()))?;

    let mut seen: HashSet<String> = HashSet::new();
    for tag_id in tag_ids {
        let tag_id = tag_id.trim();
        if tag_id.is_empty() || !valid.contains(tag_id) || !seen.insert(tag_id.to_string()) {
            continue;
        }
        db_execute(
            TAGS_DB,
            &format!(
                "INSERT OR IGNORE INTO dialogue_tag_rel (dialogue_id, tag_id, created_at)
                 VALUES ({}, {}, datetime('now'))",
                esc(id),
                esc(tag_id)
            ),
        )
        .map_err(|e| ChatError::Create(e.to_string()))?;
    }

    let list = dialogue_tags_rows(id)?;
    Ok(json!({ "dialogue_id": id, "list": list }))
}
