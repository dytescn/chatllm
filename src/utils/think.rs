// src/utils/think.rs
//! 思考阶段：用固定关键词 `base` 查询 kv_lib 的 `chat_think` 分类，
//! 命中后执行插件回调，结果作为 think 输出交给 `plugins` 阶段。

use crate::utils::kv;
use crate::utils::plugins_callback;
use crate::utils::plugins_lib;
use crate::utils::time::now_ms;
use serde_json::{json, Value};

/// `chat_think` 分类：思考阶段查询的 kv 集合。
pub const COLLECTION: &str = "chat_think";

/// think 阶段的默认分类检索关键词。
pub const INIT_KEYWORD: &str = "base";
/// think 检索阈值：允许向量相似度的浮点误差（完全相同的 "base" 约 0.9989）。
pub const INIT_MIN_SCORE: f64 = 0.99;

/// 思考检索默认返回条数。
pub const TOP_K: i64 = 5;

/// 一条命中的 think 记录。
#[derive(Debug, Clone, Default)]
pub struct ThinkHit {
    pub value: Option<String>,
    /// 插件 uuid；用于读取 skills 与查询插件调用参数。
    pub plugins_uid: Option<String>,
    /// think 返回的提示词数组。
    pub prompts: Vec<String>,
    /// think 返回的输出数组。
    pub outputs: Vec<String>,
    /// 安全拦截文案：think 插件返回 `blocked: true` 时填写，
    /// 后续流程跳过 plugins 与云模型，直接以此作为回复。
    pub blocked: Option<String>,
}

/// think 阶段结果。
#[derive(Debug, Clone, Default)]
pub struct ThinkOutcome {
    pub start_time: i64,
    pub end_time: i64,
    /// `ok` / `skipped` / `error`。
    pub status: &'static str,
    /// 本阶段输入的用户文本。
    pub input: String,
    /// 插件返回或命中记录携带的提示词数组。
    pub prompts: Vec<String>,
    /// 插件返回的输出数组。
    pub outputs: Vec<String>,
    /// 命中记录的插件 uuid。
    pub plugins_uid: Option<String>,
    /// 安全拦截文案（有值时跳过 plugins / 云模型）。
    pub blocked: Option<String>,
}

impl ThinkOutcome {
    /// 生成轮次记录里的 `think` 段。
    pub fn to_round_json(&self) -> Value {
        let mut value = json!({
            "start_time": self.start_time,
            "input": { "content": self.input },
            "prompts": self.prompts.clone(),
            "calls": [],
            "outputs": self.outputs.clone(),
            "end_time": self.end_time,
            "status": self.status,
        });
        if let Some(blocked) = self.blocked.as_deref() {
            value["blocked"] = json!(blocked);
        }
        value
    }
}

/// 执行 think 阶段：计时 → 检索 `chat_think` → 调用插件 → 汇总结果。
pub fn think_run(text: &str, top_k: i64) -> ThinkOutcome {
    let start_time = now_ms();
    

    let (status, hit) = match find(text, top_k) {
        Ok(Some(hit)) => ("ok", Some(hit)),
        Ok(None) => ("skipped", None),
        Err(_) => ("error", None),
    };

    let (prompts, outputs, plugins_uid, blocked) = hit
        .map(|hit| (hit.prompts, hit.outputs, hit.plugins_uid, hit.blocked))
        .unwrap_or_default();
    let end_time = now_ms();
    

    ThinkOutcome {
        start_time,
        end_time,
        status,
        input: text.to_string(),
        prompts,
        outputs,
        plugins_uid,
        blocked,
    }
}

/// 检索 `chat_think`：先按用户输入（可配置多条模拟对话条目），未命中再按
/// 固定关键词 `base`（分类入口）检索。
pub fn find(text: &str, top_k: i64) -> anyhow::Result<Option<ThinkHit>> {
    let hit = match search_think(text, top_k)? {
        Some(hit) => hit,
        None => return Ok(None),
    };

    let mut parsed = parse_hit(&hit);
    

    if let Some(uid) = parsed.plugins_uid.as_deref() {
        match plugins_lib::plugin_params(uid) {
            Some(params) => {
                let request = plugin_request(text);
                match plugins_callback::call_plugin_response(
                    &params.plugin,
                    &params.ffi_symbol,
                    &request,
                ) {
                    Ok(response) => apply_plugin_response(&mut parsed, &response),
                    Err(_) => {}
                }
            }
            None => {}
        }
    }

    Ok(Some(parsed))
}

/// 先按用户文本检索 `chat_think`（阈值 `kv::match_min_score()`），命中即使用；
/// 未命中回退固定关键词 `INIT_KEYWORD`（`base`，阈值 `INIT_MIN_SCORE`）。
fn search_think(text: &str, top_k: i64) -> anyhow::Result<Option<Value>> {
    let query = text.trim();
    if !query.is_empty() && query != INIT_KEYWORD {
        let data = kv::search(COLLECTION, query, top_k, kv::match_min_score(), None, true)?;
        if let Some(hit) = kv::take_list(data).into_iter().next() {
            
            return Ok(Some(hit));
        }
    }

    let data = kv::search(COLLECTION, INIT_KEYWORD, top_k, INIT_MIN_SCORE, None, true)?;
    Ok(kv::take_list(data).into_iter().next())
}

/// think 阶段传给插件的请求：当前文本 + 空的 `prompts` / `outputs` 数组。
pub fn plugin_request(text: &str) -> Value {
    json!({
        "prompt": text,
        "prompts": [],
        "outputs": []
    })
}

/// 用插件响应更新 `prompts` / `outputs`。
///
/// 优先读取 `data.prompts` / `data.outputs`；旧插件只返回 `data.content` 时，
/// 把该内容作为单条 output，并同步 `value` 供后续阶段使用。
/// 若 `data.blocked` 为 `true`，把拦截文案（`data.outputs[0]` 或 `data.content`）
/// 写入 `blocked`，后续流程据此跳过插件与云模型。
pub fn apply_plugin_response(hit: &mut ThinkHit, response: &Value) {
    let data = response.get("data");
    // 插件显式返回空数组时也要覆盖默认的 kv 文本，否则空 prompts 会回退成
    // kv 记录的关键词串并继续命中 do_test_chat。
    if let Some(prompts) = strings_at_any(data, "prompts") {
        hit.prompts = prompts;
    }

    if let Some(outputs) = strings_at_any(data, "outputs") {
        hit.outputs = outputs;
    } else if let Some(content) = data
        .and_then(|data| data.get("content"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|content| !content.is_empty())
    {
        hit.outputs = vec![content.to_string()];
    }

    if let Some(first) = hit.outputs.first() {
        hit.value = Some(first.clone());
    }

    let blocked_flag = data
        .and_then(|data| data.get("blocked"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if blocked_flag {
        let reason = hit
            .outputs
            .first()
            .cloned()
            .or_else(|| {
                data.and_then(|data| data.get("content"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "该请求未通过安全检测，已拒绝执行。".to_string());
        hit.prompts.clear();
        hit.blocked = Some(reason);
    }
}

/// 解析命中记录：只取 `value` 与统一的 `plugins_uid`。
///
/// 模拟对话条目可在 `meta` / `value` JSON 中配置 `prompts` 与 `outputs`：
/// 有 `outputs` 时优先使用配置的输出，否则使用 `value`。
pub fn parse_hit(hit: &Value) -> ThinkHit {
    let meta = hit.get("meta");
    let value = hit.get("value").and_then(Value::as_str).map(str::to_string);
    let value_json = value
        .as_deref()
        .and_then(|text| serde_json::from_str::<Value>(text).ok());

    let plugins_uid = meta
        .and_then(|m| m.get("plugins_uid"))
        .or_else(|| meta.and_then(|m| m.get("plugin_uuid")))
        .or_else(|| value_json.as_ref().and_then(|v| v.get("plugins_uid")))
        .or_else(|| value_json.as_ref().and_then(|v| v.get("plugin_uuid")))
        .and_then(Value::as_str)
        .map(str::to_string);

    ThinkHit {
        value: value.clone(),
        plugins_uid,
        prompts: strings_at(meta, "prompts")
            .or_else(|| strings_at(value_json.as_ref(), "prompts"))
            .or_else(|| strings_at(value_json.as_ref(), "prompt"))
            .unwrap_or_else(|| value.clone().into_iter().collect()),
        outputs: strings_at(meta, "outputs")
            .or_else(|| strings_at(value_json.as_ref(), "outputs"))
            .unwrap_or_else(|| value.clone().into_iter().collect()),
        blocked: None,
    }
}

/// 读取对象里的字符串数组字段；字段不存在或不是数组时返回 `None`，空数组返回 `Some([])`。
fn strings_at_any(value: Option<&Value>, key: &str) -> Option<Vec<String>> {
    let list = value?.get(key)?.as_array()?;
    Some(
        list.iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
    )
}

/// 读取对象里的字符串数组字段。
fn strings_at(value: Option<&Value>, key: &str) -> Option<Vec<String>> {
    let list = value?.get(key)?.as_array()?;
    let items = list
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect::<Vec<_>>();
    if items.is_empty() {
        None
    } else {
        Some(items)
    }
}
