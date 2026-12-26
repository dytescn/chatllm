//! 云模型兜底：通过 `./libary/cloud_lib` 的 `chat_t2t` 调用已安装的 AI 供应商插件。
//!
//! 读取 `info.db.setting` 中的 `ai_supplier` / `ai_supplier_plugin_uuid` /
//! `silicon_model_configs` 等配置，组装消息与模型参数后调用 cloud_lib；
//! 插件未命中或未安装时由 [`crate::utils::run_flow`] 走本模块。

use anyhow::{bail, Context, Result};
use libloading::Library;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};
use std::sync::OnceLock;

use crate::utils::db::db_query;
use crate::utils::message;

#[cfg(windows)]
const CLOUD_LIB_PATH: &str = "./libary/cloud_lib.dll";
#[cfg(target_os = "linux")]
const CLOUD_LIB_PATH: &str = "./libary/cloud_lib.so";
#[cfg(target_os = "macos")]
const CLOUD_LIB_PATH: &str = "./libary/cloud_lib.dylib";

/// 库间调用（cloud_lib / provider 插件）按 1 MiB 分配输出缓冲区。
const OUT_BUF_SIZE: usize = 1024 * 1024;

const DEEPSEEK_UUID: &str = "c39f6e4d-042a-4b3e-bc8d-2a7c3336736c";
const SILICON_UUID: &str = "c8b1acac-2b36-463b-84f7-c2170d31ab63";
const LOCAL_AI_UUID: &str = "b3a6f2d1-7c4e-4a8b-9d2f-1e6c5a0b8f34";

const SETTING_KEYS: &[&str] = &[
    "ai_supplier",
    "ai_supplier_plugin_uuid",
    "chat_model_selection",
    "silicon_model_configs",
    "silicon_app_model",
    "silicon_app_max_tokens",
    "silicon_app_temperature",
    "silicon_app_top_p",
    "silicon_app_topk",
    "silicon_app_system_prompt",
    "deepseek_app_model",
    "deepseek_app_max_tokens",
    "deepseek_app_temperature",
    "deepseek_app_system_prompt",
    "deepseek_app_thinking",
    "deepseek_app_reasoning_effort",
    "local_ai_app_model",
    "local_ai_app_max_tokens",
    "local_ai_app_temperature",
    "local_ai_app_system_prompt",
];

/// 历史消息保留条数上限（超过后丢弃最早的消息）。
pub const HISTORY_MAX_MESSAGES: usize = 20;

/// 单条历史消息字符上限；超出后按头尾比例截断，避免一条超长输出撑爆上下文。
pub const HISTORY_MAX_MESSAGE_CHARS: usize = 8000;

/// 历史消息总字符预算（从最新消息向前累计，超出后丢弃更早的消息）。
pub const HISTORY_MAX_TOTAL_CHARS: usize = 24000;

/// 云模型调用最大尝试次数（首次调用 + 重试）。
pub const CLOUD_MAX_ATTEMPTS: usize = 3;

/// 云模型调用重试的退避基数（毫秒）：第 n 次失败后等待 `n * 该值`。
const CLOUD_RETRY_BACKOFF_MS: u64 = 300;

/// 截断长文本：保留头部约 70% 与尾部约 30%，中间标注已截断。
///
/// 字符按 Unicode 标量计数，不会截断在多字节字符中间。
pub fn truncate_head_tail(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if max_chars == 0 || total <= max_chars {
        return text.to_string();
    }
    const MARKER: &str = "\n…（内容较长，已截断）…\n";
    let marker_chars = MARKER.chars().count();
    let budget = max_chars.saturating_sub(marker_chars);
    if budget == 0 {
        return text.chars().take(max_chars).collect();
    }
    let head_len = (budget * 7 / 10).max(1);
    let tail_len = budget.saturating_sub(head_len);
    let mut out: String = text.chars().take(head_len).collect();
    out.push_str(MARKER);
    if tail_len > 0 {
        let skip = total.saturating_sub(tail_len);
        out.extend(text.chars().skip(skip));
    }
    out
}

/// 按预算裁剪历史消息：每条先截断到单条上限，再从最新往前累计到总预算，
/// 超出预算的更早消息被丢弃；返回保持原有时间顺序。
pub fn trim_history(messages: Vec<Value>) -> Vec<Value> {
    let mut kept: Vec<Value> = Vec::new();
    let mut used = 0usize;
    for mut item in messages.into_iter().rev().take(HISTORY_MAX_MESSAGES) {
        let content = item
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let trimmed = truncate_head_tail(&content, HISTORY_MAX_MESSAGE_CHARS);
        let len = trimmed.chars().count();
        if !kept.is_empty() && used + len > HISTORY_MAX_TOTAL_CHARS {
            break;
        }
        used += len;
        if let Some(obj) = item.as_object_mut() {
            obj.insert("content".to_string(), Value::String(trimmed));
        }
        kept.push(item);
    }
    kept.reverse();
    kept
}

type ChatFn = unsafe extern "C" fn(*const c_char, *mut c_char) -> c_int;

static CLOUD_LIB: OnceLock<Library> = OnceLock::new();
static CLOUD_CHAT_FN: OnceLock<ChatFn> = OnceLock::new();

fn cloud_chat_fn() -> Result<ChatFn> {
    if let Some(function) = CLOUD_CHAT_FN.get() {
        return Ok(*function);
    }
    let lib = unsafe { Library::new(CLOUD_LIB_PATH) }
        .with_context(|| format!("加载 {} 失败", CLOUD_LIB_PATH))?;
    let function = unsafe {
        *lib.get::<ChatFn>(b"chat_t2t")
            .context("dlsym chat_t2t 失败")?
    };
    let _ = CLOUD_LIB.set(lib);
    let _ = CLOUD_CHAT_FN.set(function);
    Ok(function)
}

fn load_settings() -> Result<HashMap<String, String>> {
    let keys: Vec<String> = SETTING_KEYS
        .iter()
        .map(|key| format!("'{}'", key.replace('\'', "''")))
        .collect();
    let sql = format!(
        "SELECT key, value FROM setting WHERE key IN ({})",
        keys.join(", ")
    );
    let rows = db_query("info", &sql).context("查询 info.db.setting 失败")?;
    let mut map = HashMap::new();
    for row in rows {
        if let (Some(key), Some(value)) = (
            row.get("key").and_then(Value::as_str),
            row.get("value").and_then(Value::as_str),
        ) {
            map.insert(key.to_string(), value.to_string());
        }
    }
    Ok(map)
}

/// 解析当前供应商代码：优先看 `ai_supplier_plugin_uuid`，其次按 `ai_supplier` 前缀。
pub fn supplier_code(settings: &HashMap<String, String>) -> &'static str {
    if let Some(uuid) = settings
        .get("ai_supplier_plugin_uuid")
        .map(|value| value.trim())
    {
        if uuid.eq_ignore_ascii_case(SILICON_UUID) {
            return "siliconflow_t2t";
        }
        if uuid.eq_ignore_ascii_case(DEEPSEEK_UUID) {
            return "deepseek";
        }
        if uuid.eq_ignore_ascii_case(LOCAL_AI_UUID) {
            return "local_ai";
        }
    }
    let raw = settings
        .get("ai_supplier")
        .map(|value| value.trim())
        .unwrap_or("");
    let head = raw.split(':').next().unwrap_or("").trim();
    if head.eq_ignore_ascii_case("siliconflow_t2t")
        || head.eq_ignore_ascii_case("siliconflow")
        || raw.eq_ignore_ascii_case(SILICON_UUID)
    {
        "siliconflow_t2t"
    } else if head.eq_ignore_ascii_case("local_ai")
        || head.eq_ignore_ascii_case("localai")
        || raw.eq_ignore_ascii_case(LOCAL_AI_UUID)
    {
        "local_ai"
    } else {
        "deepseek"
    }
}

/// 从 `silicon_model_configs` 中选出当前要用的模型配置。
fn selected_model_config(settings: &HashMap<String, String>) -> Option<Value> {
    let configs: Vec<Value> = settings
        .get("silicon_model_configs")
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|value| value.as_array().cloned())
        .unwrap_or_default();
    if configs.is_empty() {
        return None;
    }

    // ai_supplier = "siliconflow_t2t:<配置 id>"，或 chat_model_selection[0] 同格式。
    let config_id = settings
        .get("ai_supplier")
        .and_then(|raw| raw.split_once(':'))
        .map(|(_, id)| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .or_else(|| {
            settings
                .get("chat_model_selection")
                .and_then(|raw| serde_json::from_str::<Vec<String>>(raw).ok())
                .and_then(|list| list.first().cloned())
                .and_then(|item| item.split_once(':').map(|(_, id)| id.to_string()))
        });

    if let Some(id) = config_id {
        if let Some(found) = configs
            .iter()
            .find(|cfg| cfg.get("id").and_then(Value::as_str) == Some(id.as_str()))
        {
            return Some(found.clone());
        }
    }
    configs.first().cloned()
}

fn files_note(files: &[Value]) -> String {
    let mut lines = Vec::new();
    for file in files {
        let name = file
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or("未命名文件");
        let size = file.get("size").and_then(Value::as_u64);
        let extra = file
            .get("extra")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|extra| !extra.is_empty());
        lines.push(match (size, extra) {
            (Some(size), Some(extra)) => format!("- {}（{} 字节，{}）", name, size, extra),
            (Some(size), None) => format!("- {}（{} 字节）", name, size),
            _ => format!("- {}", name),
        });
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!("\n\n[用户附件]\n{}", lines.join("\n"))
    }
}

fn enrich_content(content: &str, files: &[Value]) -> String {
    let text = content.trim();
    let note = files_note(files);
    if text.is_empty() {
        if files.is_empty() {
            String::new()
        } else {
            format!("用户上传了以下附件，请查看并给出分析与建议。{}", note)
        }
    } else {
        format!("{}{}", text, note)
    }
}

fn build_messages(dialogue_uid: &str, current: &str, files: &[Value]) -> Vec<Value> {
    let mut history_messages = Vec::new();
    if let Ok(history) = message::message_history(dialogue_uid) {
        for item in history.iter().rev().take(HISTORY_MAX_MESSAGES).rev() {
            let role = item
                .get("role")
                .and_then(Value::as_str)
                .unwrap_or("user");
            let content = item
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let item_files = item
                .get("files")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let text = if role == "user" {
                enrich_content(content, &item_files)
            } else {
                content.to_string()
            };
            if text.trim().is_empty() {
                continue;
            }
            history_messages.push(json!({ "role": role, "content": text }));
        }
    }
    // 上下文预算：单条截断 + 总量裁剪，再补本轮用户消息。
    let mut messages = trim_history(history_messages);

    // 兜底：历史中没有本轮用户消息时补上。
    let last_is_user = messages
        .last()
        .and_then(|item| item.get("role"))
        .and_then(Value::as_str)
        == Some("user");
    let last_text = messages
        .last()
        .and_then(|item| item.get("content"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let current_text = enrich_content(current, files);
    let has_current = last_is_user
        && ((!current.trim().is_empty() && last_text.contains(current.trim()))
            || (current.trim().is_empty() && files.is_empty())
            || (current.trim().is_empty() && last_text.contains("[用户附件]")));
    if !has_current && !current_text.trim().is_empty() {
        messages.push(json!({ "role": "user", "content": current_text }));
    }
    messages
}

/// 调用云模型，返回助手回复正文。
pub fn chat(
    dialogue_uid: &str,
    user_text: &str,
    files: &[Value],
    system_prompt: Option<&str>,
) -> Result<String> {
    let settings = load_settings()?;
    let supplier = supplier_code(&settings);
    let config = if supplier == "siliconflow_t2t" {
        selected_model_config(&settings)
    } else {
        None
    };

    let mut system = system_prompt
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string);
    let (mut model, mut max_tokens, mut temperature, mut top_p, mut top_k, mut thinking);
    let mut thinking_budget: Option<u64> = None;
    let mut reasoning_effort: Option<String> = None;

    if supplier == "local_ai" {
        model = settings
            .get("local_ai_app_model")
            .cloned()
            .unwrap_or_default();
        max_tokens = settings
            .get("local_ai_app_max_tokens")
            .and_then(|value| value.parse().ok());
        temperature = settings
            .get("local_ai_app_temperature")
            .and_then(|value| value.parse().ok());
        top_p = None;
        top_k = None;
        thinking = None;
        if system.is_none() {
            system = settings
                .get("local_ai_app_system_prompt")
                .cloned()
                .filter(|text| !text.trim().is_empty());
        }
    } else if supplier == "siliconflow_t2t" {
        model = settings
            .get("silicon_app_model")
            .cloned()
            .unwrap_or_default();
        max_tokens = settings
            .get("silicon_app_max_tokens")
            .and_then(|value| value.parse().ok());
        temperature = settings
            .get("silicon_app_temperature")
            .and_then(|value| value.parse().ok());
        top_p = settings
            .get("silicon_app_top_p")
            .and_then(|value| value.parse().ok());
        top_k = settings
            .get("silicon_app_topk")
            .and_then(|value| value.parse().ok());
        thinking = None;
        if system.is_none() {
            system = settings
                .get("silicon_app_system_prompt")
                .cloned()
                .filter(|text| !text.trim().is_empty());
        }
    } else {
        model = settings
            .get("deepseek_app_model")
            .cloned()
            .unwrap_or_default();
        max_tokens = settings
            .get("deepseek_app_max_tokens")
            .and_then(|value| value.parse().ok());
        temperature = settings
            .get("deepseek_app_temperature")
            .and_then(|value| value.parse().ok());
        top_p = None;
        top_k = None;
        thinking = settings.get("deepseek_app_thinking").cloned();
        reasoning_effort = settings.get("deepseek_app_reasoning_effort").cloned();
        if system.is_none() {
            system = settings
                .get("deepseek_app_system_prompt")
                .cloned()
                .filter(|text| !text.trim().is_empty());
        }
    }

    // 选中的硅基模型配置覆盖供应商默认参数。
    if let Some(cfg) = config.as_ref() {
        if let Some(value) = cfg.get("model").and_then(Value::as_str).filter(|v| !v.trim().is_empty()) {
            model = value.to_string();
        }
        if let Some(value) = cfg.get("max_tokens").and_then(Value::as_u64) {
            max_tokens = Some(value);
        }
        if let Some(value) = cfg.get("temperature").and_then(Value::as_f64) {
            temperature = Some(value);
        }
        if let Some(value) = cfg.get("top_p").and_then(Value::as_f64) {
            top_p = Some(value);
        }
        if let Some(value) = cfg
            .get("topk")
            .or_else(|| cfg.get("top_k"))
            .and_then(Value::as_u64)
        {
            top_k = Some(value);
        }
        if let Some(enabled) = cfg.get("enable_thinking").and_then(Value::as_bool) {
            thinking = Some(if enabled { "enabled" } else { "disabled" }.to_string());
        }
        if let Some(value) = cfg.get("thinking_budget").and_then(Value::as_u64) {
            thinking_budget = Some(value);
        }
        if system.is_none() {
            system = cfg
                .get("system_prompt")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string);
        }
    }

    if model.trim().is_empty() {
        bail!("AI 模型为空，请先在设置中配置模型");
    }

    let messages = build_messages(dialogue_uid, user_text, files);
    if messages.is_empty() {
        bail!("没有可发送给 AI 的内容");
    }

    let mut request = json!({
        "supplier": supplier,
        "model": model,
        "messages": messages,
        "prompt": enrich_content(user_text, files),
        "session_id": dialogue_uid,
    });
    if let Some(system) = system.as_deref() {
        request["system"] = json!(system);
    }
    if let Some(value) = max_tokens {
        request["max_tokens"] = json!(value);
    }
    if let Some(value) = temperature {
        request["temperature"] = json!(value);
    }
    if let Some(value) = top_p {
        request["top_p"] = json!(value);
    }
    if let Some(value) = top_k {
        request["top_k"] = json!(value);
    }
    if let Some(value) = thinking {
        request["thinking"] = json!(value);
    }
    if let Some(value) = thinking_budget {
        request["thinking_budget"] = json!(value);
    }
    if let Some(value) = reasoning_effort {
        request["reasoning_effort"] = json!(value);
    }

    
    call_cloud(&request)
}

/// 调用云模型；对失败做有限重试（线性退避），全部失败返回最后一次错误。
fn call_cloud(request: &Value) -> Result<String> {
    let mut last_error: Option<anyhow::Error> = None;
    for attempt in 1..=CLOUD_MAX_ATTEMPTS {
        match call_cloud_once(request) {
            Ok(content) => return Ok(content),
            Err(error) => {
                
                if attempt < CLOUD_MAX_ATTEMPTS {
                    std::thread::sleep(std::time::Duration::from_millis(
                        CLOUD_RETRY_BACKOFF_MS * attempt as u64,
                    ));
                }
                last_error = Some(error);
            }
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("云模型调用失败")))
}

fn call_cloud_once(request: &Value) -> Result<String> {
    let function = cloud_chat_fn()?;
    let input = CString::new(request.to_string()).context("请求 JSON 含 \\0")?;
    let mut out = vec![0u8; OUT_BUF_SIZE];
    let ret = unsafe { function(input.as_ptr(), out.as_mut_ptr() as *mut c_char) };
    if ret < 0 {
        bail!("cloud_lib.chat_t2t FFI 返回 {}", ret);
    }
    let text = unsafe { CStr::from_ptr(out.as_ptr() as *const c_char) }
        .to_str()
        .context("cloud_lib 响应非 UTF-8")?
        .trim()
        .to_string();
    if text.is_empty() {
        bail!("cloud_lib 返回空响应");
    }
    
    parse_cloud_response(&text)
}

fn parse_cloud_response(text: &str) -> Result<String> {
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        if let Some(code) = value.get("code").and_then(Value::as_i64) {
            if code != 0 && code != 200 {
                let msg = value
                    .get("msg")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown error");
                bail!("{} (code={})", msg, code);
            }
            if let Some(content) = value
                .pointer("/data/content")
                .and_then(Value::as_str)
                .filter(|content| !content.trim().is_empty())
            {
                return Ok(content.to_string());
            }
            if let Some(content) = value
                .get("data")
                .and_then(Value::as_str)
                .filter(|content| !content.trim().is_empty())
            {
                return Ok(content.to_string());
            }
            if let Some(content) = value
                .get("content")
                .and_then(Value::as_str)
                .filter(|content| !content.trim().is_empty())
            {
                return Ok(content.to_string());
            }
        }
    }
    Ok(text.to_string())
}
