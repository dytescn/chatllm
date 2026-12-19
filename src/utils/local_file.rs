// src/utils/local_file.rs
//! 本地文件类需求（文件上传 / 打开文件 / 创建项目保存）走本地插件，不发送给云端 chat API。
//!
//! 当前使用 `design_plugins/coreldraw` 提供的 `coreldraw` 插件：
//! - `app_open_document`：附件 / 文本打开文件；
//! - `doc_info` + `doc_save_as`：项目保存（默认目录创建、另存、保存到指定目录）；
//! - 插件缺失或调用失败时返回本地错误/本地复制兜底，不回退云端模型。

use serde_json::{json, Value};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::utils::message;
use crate::utils::plugins_callback;

/// 处理 CorelDRAW / 设计文件操作的本地插件。
pub const OPEN_PLUGIN: &str = "coreldraw";
/// 本地插件中「按路径打开文档」的 FFI 符号。
pub const OPEN_SYMBOL: &str = "app_open_document";

const OPEN_INTENT_KEYWORDS: &[&str] = &[
    "打开文件",
    "打开文档",
    "打开这个文件",
    "打开该文件",
    "打开一下",
    "打开桌面",
    "打开本地",
    "文件上传",
    "上传文件",
    "上传附件",
    "open file",
    "open document",
    "upload file",
    "upload attachment",
];

const PROJECT_INTENT_KEYWORDS: &[&str] = &[
    "默认目录",
    "按默认",
    "创建项目",
    "新建项目",
    "项目文件夹",
    "项目目录",
    "项目版本",
    "另存为",
    "另存",
    "保存到",
    "保存为",
    "保存文件",
    "保存当前",
    "保存文档",
    "保存项目",
    "复制到",
    "导入项目",
    "建个项目",
    "新建文件夹",
    "创建文件夹",
];

const QUESTION_WORDS: &[&str] = &[
    "怎么",
    "如何",
    "为什么",
    "什么是",
    "步骤",
    "教程",
    "方法",
    "怎样",
    "能不能",
    "可以吗",
    "哪个",
    "哪里",
    "哪种",
    "请告诉我",
    "需要先确认",
    "你可以选择",
    "吗？",
    "吗?",
    "？",
    "?",
    "how to",
    "what is",
    "why ",
];

const PATH_EXTENSIONS: &[&str] = &[".cdr", ".psd", ".ai", ".pdf", ".svg", ".png", ".jpg", ".jpeg"];
const PATH_DELIMITERS: &str = "\"'“”‘’，。；;：:（()【】[]<>";
const PATH_TOKEN_DELIMITERS: &str = "\"'“”‘’，。；;！？!?（()【】[]<>";

const OPEN_REFERENCE_KEYWORDS: &[&str] = &[
    "当前打开",
    "现在打开",
    "已经打开",
    "已打开",
    "正在打开",
    "刚才打开",
    "打开的这",
    "打开的那",
    "打开的文件",
    "打开的文档",
];

/// 是否属于文件上传 / 打开文件类需求。
pub fn is_open_intent(prompt: &str) -> bool {
    let lower = prompt.trim().to_lowercase();
    if OPEN_INTENT_KEYWORDS
        .iter()
        .any(|keyword| lower.contains(keyword))
    {
        return true;
    }
    // 「当前打开的这个文件 / 已经打开的文件」是指代已打开文件，不是打开文件请求。
    if OPEN_REFERENCE_KEYWORDS
        .iter()
        .any(|keyword| lower.contains(keyword))
    {
        return false;
    }
    if lower.contains("打开")
        && (lower.contains(".cdr") || lower.contains("文件") || lower.contains("文档"))
    {
        return true;
    }
    if lower.contains("open")
        && (lower.contains(".cdr") || lower.contains(" file") || lower.contains("document"))
    {
        return true;
    }
    false
}

/// 从纯文本中提取第一个存在的本地文件路径（支持简单带空格路径）。
pub fn extract_path(prompt: &str) -> Option<String> {
    for token in prompt.split_whitespace() {
        let token = token
            .trim_matches(|ch: char| ch.is_whitespace() || PATH_DELIMITERS.contains(ch));
        if token.is_empty() {
            continue;
        }
        if Path::new(token).is_file() {
            return Some(token.to_string());
        }
    }

    let lower = prompt.to_lowercase();
    for ext in PATH_EXTENSIONS {
        let Some(pos) = lower.find(ext) else {
            continue;
        };
        let end = pos + ext.len();
        if end > prompt.len() {
            continue;
        }
        let prefix = &prompt[..end];
        let mut start = 0;
        for (idx, ch) in prefix.char_indices() {
            if ch.is_whitespace() || PATH_DELIMITERS.contains(ch) {
                start = idx + ch.len_utf8();
            }
        }
        let candidate = prompt[start..end].trim();
        if Path::new(candidate).is_file() {
            return Some(candidate.to_string());
        }
    }
    None
}

fn is_absolute_path_token(token: &str) -> bool {
    let bytes = token.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    token.starts_with("\\\\")
}

/// 从文本中提取看起来像绝对路径的词（目录或文件，不要求存在）。
pub fn extract_target_path(prompt: &str) -> Option<String> {
    let mut current = String::new();
    let mut tokens = Vec::new();
    for ch in prompt.chars() {
        if ch.is_whitespace() || PATH_TOKEN_DELIMITERS.contains(ch) {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens.into_iter().find(|token| is_absolute_path_token(token))
}

/// 是否为创建项目 / 另存 / 保存文件类本地操作意图。
pub fn is_project_intent(prompt: &str) -> bool {
    let text = prompt.trim();
    if text.is_empty() {
        return false;
    }
    let lower = text.to_lowercase();
    if QUESTION_WORDS.iter().any(|word| lower.contains(word)) {
        return false;
    }
    // 「保存到素材库 / 将图片内容保存到素材库」属于素材 / 图片入库意图，
    // 不是项目保存；交回 think → chat_plugins（project_plugins 素材意图）处理。
    if lower.contains("素材") {
        return false;
    }
    if PROJECT_INTENT_KEYWORDS
        .iter()
        .any(|keyword| lower.contains(keyword))
    {
        return true;
    }
    extract_target_path(text).is_some()
}

const SPLIT_MATERIAL_ACTIONS: &[&str] = &["拆分", "拆解", "分解", "拆成", "提取"];
const SPLIT_MATERIAL_TARGETS: &[&str] = &["素材"];

/// 是否为「把当前 CDR 拆分成素材 / 放入素材库」的本地执行意图。
pub fn is_split_material_intent(prompt: &str) -> bool {
    let text = prompt.trim();
    if text.is_empty() {
        return false;
    }
    let lower = text.to_lowercase();
    if QUESTION_WORDS.iter().any(|word| lower.contains(word)) {
        return false;
    }
    let action = SPLIT_MATERIAL_ACTIONS
        .iter()
        .any(|word| lower.contains(word));
    let target = SPLIT_MATERIAL_TARGETS
        .iter()
        .any(|word| lower.contains(word));
    action && target
}

fn file_display_name(file: &Value) -> String {
    file.get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("未命名文件")
        .to_string()
}

fn value_str<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn resolve_file(file: &Value) -> Result<(String, String), String> {
    let name = file_display_name(file);
    if let Some(path) = value_str(file, "path") {
        if Path::new(path).is_file() {
            return Ok((name, path.to_string()));
        }
        return Err(format!("文件不存在：{path}"));
    }
    if let Some(uuid) = value_str(file, "uuid") {
        let stored = format!("./storage/{uuid}/original");
        if Path::new(&stored).is_file() {
            return Ok((name, stored));
        }
    }
    Err("缺少本地文件路径（请重新上传文件）".to_string())
}

fn summarize_open(name: &str, path: &str, data: &Value) -> String {
    let doc_name = data
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(name);
    let full_path = data
        .get("full_file_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .or_else(|| {
            data.get("file_path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
        })
        .unwrap_or(path);

    let mut text = format!(
        "已调用本地插件 {OPEN_PLUGIN}.{OPEN_SYMBOL} 打开文件：{name}\n- 文档：{doc_name}\n- 路径：{full_path}"
    );
    if let Some(pages) = data.get("pages").and_then(Value::as_u64) {
        text.push_str(&format!("\n- 页面：{pages}"));
    }
    if let Some(shapes) = data.get("shapes").and_then(Value::as_u64) {
        text.push_str(&format!("\n- 当前页图形：{shapes}"));
    }
    text
}

fn open_and_format(name: &str, path: &str) -> String {
    match plugins_callback::call_plugin_response(OPEN_PLUGIN, OPEN_SYMBOL, &json!({ "path": path }))
    {
        Ok(response) => {
            let data = response.get("data").cloned().unwrap_or_else(|| json!({}));
            summarize_open(name, path, &data)
        }
        Err(error) => format!(
            "本地插件 {OPEN_PLUGIN}.{OPEN_SYMBOL} 打开文件失败：{name}\n- 路径：{path}\n- 原因：{:#}",
            error
        ),
    }
}

// ---------------------------------------------------------------------------
// 创建项目 / 另存文档（本地插件 coreldraw.doc_save_as）
// ---------------------------------------------------------------------------

struct ProjectSource {
    name: String,
    path: Option<String>,
}

struct ProjectPlan {
    project_dir: PathBuf,
    target_file: PathBuf,
    source_path: Option<String>,
}

fn active_doc_info() -> Option<Value> {
    plugins_callback::call_plugin_response(OPEN_PLUGIN, "doc_info", &json!({}))
        .ok()
        .and_then(|response| response.get("data").cloned())
}

fn history_latest_file(dialogue_uid: &str) -> Option<(String, Option<String>)> {
    if dialogue_uid.trim().is_empty() {
        return None;
    }
    let history = message::message_history(dialogue_uid).ok()?;
    for item in history.iter().rev() {
        if item.get("role").and_then(Value::as_str) != Some("user") {
            continue;
        }
        let Some(files) = item.get("files").and_then(Value::as_array) else {
            continue;
        };
        for file in files.iter().rev() {
            let name = file_display_name(file);
            let path = value_str(file, "path").map(str::to_string);
            if !name.is_empty() || path.is_some() {
                return Some((name, path));
            }
        }
    }
    None
}

fn resolve_project_source(
    prompt: &str,
    files: &[Value],
    dialogue_uid: &str,
    doc_info: Option<&Value>,
) -> Option<ProjectSource> {
    if let Some(info) = doc_info {
        let path = value_str(info, "full_file_name")
            .map(str::to_string)
            .or_else(|| {
                let dir = value_str(info, "file_path")?;
                let name = value_str(info, "file_name").or_else(|| value_str(info, "name"))?;
                Some(Path::new(dir).join(name).to_string_lossy().into_owned())
            });
        let name = value_str(info, "name")
            .or_else(|| value_str(info, "file_name"))
            .or_else(|| {
                path.as_deref()
                    .and_then(|path| Path::new(path).file_name().and_then(|name| name.to_str()))
            })
            .map(str::to_string);
        if let Some(name) = name {
            return Some(ProjectSource { name, path });
        }
    }
    if let Some(file) = files.first() {
        return Some(ProjectSource {
            name: file_display_name(file),
            path: value_str(file, "path").map(str::to_string),
        });
    }
    if let Some((name, path)) = history_latest_file(dialogue_uid) {
        return Some(ProjectSource { name, path });
    }
    extract_path(prompt).map(|path| {
        let name = Path::new(&path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&path)
            .to_string();
        ProjectSource {
            name,
            path: Some(path),
        }
    })
}

fn default_projects_root() -> PathBuf {
    if let Ok(profile) = env::var("USERPROFILE") {
        if !profile.trim().is_empty() {
            return PathBuf::from(profile)
                .join("Documents")
                .join("CorelDRAW Projects");
        }
    }
    if let Ok(home) = env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home).join("Documents").join("CorelDRAW Projects");
        }
    }
    PathBuf::from("CorelDRAW Projects")
}

fn plan_project(prompt: &str, source: &ProjectSource) -> ProjectPlan {
    let source_name = Path::new(&source.name)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(&source.name)
        .to_string();
    let file_name = if Path::new(&source_name).extension().is_some() {
        source_name.clone()
    } else {
        format!("{source_name}.cdr")
    };
    let stem = Path::new(&file_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or(&file_name)
        .to_string();

    if let Some(explicit) = extract_target_path(prompt) {
        let raw = PathBuf::from(explicit);
        let target_file = if raw.extension().is_some() {
            raw
        } else {
            raw.join(&file_name)
        };
        let project_dir = target_file
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        return ProjectPlan {
            project_dir,
            target_file,
            source_path: source.path.clone(),
        };
    }

    let project_dir = default_projects_root().join(format!("{stem}项目"));
    let target_file = project_dir.join(&file_name);
    ProjectPlan {
        project_dir,
        target_file,
        source_path: source.path.clone(),
    }
}

fn file_size_of(path: &Path) -> u64 {
    fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

fn save_project(plan: &ProjectPlan) -> String {
    let target = plan.target_file.to_string_lossy().into_owned();
    match plugins_callback::call_plugin_response(
        OPEN_PLUGIN,
        "doc_save_as",
        &json!({ "path": target }),
    ) {
        Ok(response) => {
            let data = response.get("data").cloned().unwrap_or_else(|| json!({}));
            let saved_path = value_str(&data, "path").unwrap_or(&target).to_string();
            let size = data
                .get("size")
                .and_then(Value::as_u64)
                .unwrap_or_else(|| file_size_of(Path::new(&saved_path)));
            format!(
                "已通过本地插件 {OPEN_PLUGIN}.doc_save_as 创建项目目录并保存文件：\n- 项目目录：{}\n- 保存文件：{saved_path}\n- 文件大小：{size} 字节",
                plan.project_dir.display()
            )
        }
        Err(error) => {
            // 插件不可用（例如没有 CorelDRAW 活动文档）时回退为本地文件复制，
            // 仍然不调用云端模型，并返回真实结果。
            let Some(source_path) = plan.source_path.as_deref() else {
                return format!(
                    "本地插件 {OPEN_PLUGIN}.doc_save_as 保存项目失败：{:#}",
                    error
                );
            };
            if !Path::new(source_path).is_file() {
                return format!(
                    "本地插件 {OPEN_PLUGIN}.doc_save_as 保存项目失败：{:#}\n- 源文件不存在：{source_path}",
                    error
                );
            }
            if let Some(parent) = plan.target_file.parent() {
                if let Err(create_err) = fs::create_dir_all(parent) {
                    return format!(
                        "本地插件 {OPEN_PLUGIN}.doc_save_as 失败（{:#}），创建项目目录也失败：{}",
                        error, create_err
                    );
                }
            }
            match fs::copy(source_path, &plan.target_file) {
                Ok(_) => {
                    let size = file_size_of(&plan.target_file);
                    format!(
                        "本地插件 {OPEN_PLUGIN}.doc_save_as 调用失败（{:#}），已改为本地复制源文件完成项目保存：\n- 项目目录：{}\n- 保存文件：{}\n- 文件大小：{size} 字节",
                        error,
                        plan.project_dir.display(),
                        plan.target_file.display()
                    )
                }
                Err(copy_err) => format!(
                    "本地插件 {OPEN_PLUGIN}.doc_save_as 失败（{:#}），本地复制也失败：{}",
                    error, copy_err
                ),
            }
        }
    }
}

fn workspace_projects() -> Result<Vec<Value>, String> {
    let response = plugins_callback::call_plugin_response(
        "workspace_lib",
        "project_list",
        &json!({ "limit": 200, "page": 1, "order": "id DESC" }),
    )
    .map_err(|error| format!("{:#}", error))?;
    Ok(response
        .pointer("/data/list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

fn find_prompt_project(prompt: &str, projects: &[Value]) -> Option<(String, String)> {
    projects
        .iter()
        .filter_map(|project| {
            let name = value_str(project, "name")?.to_string();
            let uuid = value_str(project, "uuid")?.to_string();
            prompt.contains(&name).then_some((name, uuid))
        })
        .max_by_key(|(name, _)| name.chars().count())
}

fn default_workspace_project_name(source: &ProjectSource) -> String {
    let file_name = if Path::new(&source.name).extension().is_some() {
        source.name.clone()
    } else {
        format!("{}.cdr", source.name)
    };
    let stem = Path::new(&file_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("默认");
    format!("{stem}项目")
}

fn ensure_workspace_project(
    prompt: &str,
    source: &ProjectSource,
) -> Result<(String, String, bool), String> {
    let projects = workspace_projects()?;
    if let Some((name, uuid)) = find_prompt_project(prompt, &projects) {
        return Ok((name, uuid, false));
    }

    let project_name = default_workspace_project_name(source);
    if let Some(existing) = projects
        .iter()
        .find(|project| value_str(project, "name") == Some(project_name.as_str()))
    {
        if let (Some(name), Some(uuid)) =
            (value_str(existing, "name"), value_str(existing, "uuid"))
        {
            return Ok((name.to_string(), uuid.to_string(), false));
        }
    }

    let created = plugins_callback::call_plugin_response(
        "workspace_lib",
        "project_create",
        &json!({ "name": project_name }),
    )
    .map_err(|error| format!("创建工作区项目失败：{:#}", error))?;
    let data = created.get("data").cloned().unwrap_or_else(|| json!({}));
    let uuid = value_str(&data, "uuid")
        .map(str::to_string)
        .or_else(|| {
            data.get("record")
                .and_then(|record| value_str(record, "uuid"))
                .map(str::to_string)
        })
        .ok_or_else(|| "workspace_lib 未返回项目 uuid".to_string())?;
    let name = data
        .get("record")
        .and_then(|record| value_str(record, "name"))
        .unwrap_or(&project_name)
        .to_string();
    Ok((name, uuid, true))
}

fn save_to_workspace_project(prompt: &str, source: &ProjectSource) -> String {
    let (project_name, project_uuid, created) = match ensure_workspace_project(prompt, source) {
        Ok(value) => value,
        Err(error) => return format!("本地 workspace 项目保存失败：{error}"),
    };
    let file_name = if Path::new(&source.name).extension().is_some() {
        source.name.clone()
    } else {
        format!("{}.cdr", source.name)
    };

    let response = plugins_callback::call_plugin_response(
        "workspace_lib",
        "save_design",
        &json!({
            "project_uid": project_uuid,
            "file_name": file_name,
            "ver": "26",
        }),
    );
    match response {
        Ok(response) => {
            let data = response.get("data").cloned().unwrap_or_else(|| json!({}));
            let saved_name = value_str(&data, "file_name").unwrap_or(&file_name);
            let design_uuid = value_str(&data, "uuid").unwrap_or("");
            let storage_uuid = value_str(&data, "storage_uuid")
                .or_else(|| value_str(&data, "fuid"))
                .unwrap_or("");
            let storage_size = data
                .get("storage_size")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let cover = value_str(&data, "cover").unwrap_or("");
            let created_note = if created { "（新建项目）" } else { "" };
            let mut text = format!(
                "已通过 workspace_lib.save_design 将当前文档保存到 workspace 项目「{project_name}」{created_note}：
- 项目：{project_name}（{project_uuid}）
- 设计文件：{saved_name}（uuid: {design_uuid}）"
            );
            if !storage_uuid.is_empty() {
                let size_note = if storage_size > 0 {
                    format!("（{} 字节）", storage_size)
                } else {
                    String::new()
                };
                text.push_str(&format!("
- ostfil 存储：{storage_uuid}{size_note}"));
            }
            if !cover.is_empty() {
                text.push_str(&format!("
- 封面：{cover}"));
            }
            text
        }
        Err(error) => format!(
            "本地 workspace 项目保存失败：{project_name}：{:#}",
            error
        ),
    }
}

fn temp_material_dir() -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    env::temp_dir()
        .join("chatllm")
        .join("split_material")
        .join(format!("run_{stamp}"))
}

fn current_run_dir() -> PathBuf {
    if let Ok(response) = plugins_callback::call_plugin_response("sysinfo", "cur_dir", &json!({})) {
        if let Some(path) = response
            .get("data")
            .and_then(|data| data.get("path"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|path| !path.is_empty())
        {
            return PathBuf::from(path);
        }
    }
    env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn split_materials_to_library() -> String {
    let Some(doc) = active_doc_info() else {
        return "未检测到当前打开的 CorelDRAW 文档：请先在 CorelDRAW 中打开一个 .cdr 文件，再执行拆分为素材。".to_string();
    };
    let doc_name = value_str(&doc, "name")
        .or_else(|| value_str(&doc, "file_name"))
        .unwrap_or("当前文档")
        .to_string();
    let stem = Path::new(&doc_name)
        .file_stem()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("素材")
        .to_string();

    let out_dir = temp_material_dir();
    if let Err(error) = fs::create_dir_all(&out_dir) {
        return format!("拆分素材失败：无法创建临时导出目录：{error}");
    }
    let out_dir_text = out_dir.to_string_lossy().into_owned();
    let export = match plugins_callback::call_plugin_response(
        OPEN_PLUGIN,
        "doc_export_shapes",
        &json!({ "out_dir": out_dir_text, "prefix": stem }),
    ) {
        Ok(response) => response,
        Err(error) => {
            return format!(
                "拆分素材失败：本地插件 {OPEN_PLUGIN}.doc_export_shapes 调用失败：{error:#}"
            )
        }
    };
    let data = export.get("data").cloned().unwrap_or(Value::Null);
    let exported = data
        .get("exported")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let failed_count = data
        .get("failed")
        .and_then(Value::as_array)
        .map(|items| items.len())
        .unwrap_or(0);
    let skipped = data.get("skipped").and_then(Value::as_u64).unwrap_or(0);
    let total = data
        .get("total")
        .and_then(Value::as_u64)
        .unwrap_or(exported.len() as u64);
    if exported.is_empty() {
        return format!(
            "当前 CorelDRAW 文档「{doc_name}」没有可拆分为素材的可见图形（总数 {total}，跳过 {skipped}，失败 {failed_count}）。"
        );
    }

    let assets_dir = current_run_dir().join("web").join("assets");
    let _ = fs::create_dir_all(&assets_dir);

    let mut created_names: Vec<String> = Vec::new();
    let mut errors: Vec<String> = Vec::new();

    for item in &exported {
        let path = value_str(item, "path").unwrap_or("");
        if path.is_empty() || !Path::new(path).is_file() {
            errors.push("导出文件不存在".to_string());
            continue;
        }
        let storage = match plugins_callback::call_plugin_response(
            "ostfil",
            "storage",
            &json!({ "file_path": path }),
        ) {
            Ok(response) => response,
            Err(error) => {
                errors.push(format!("ostfil 归档失败: {error:#}"));
                continue;
            }
        };
        let storage_uuid = storage
            .get("data")
            .and_then(|data| data.get("uuid"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if storage_uuid.is_empty() {
            errors.push("ostfil 未返回存储 uuid".to_string());
            continue;
        }

        let cover_name = format!("{storage_uuid}.png");
        let cover_url = format!("/assets/{cover_name}");
        let _ = fs::copy(path, assets_dir.join(&cover_name));

        let index = item.get("index").and_then(Value::as_u64).unwrap_or(0);
        let label = value_str(item, "label").unwrap_or("");
        let raw_name = if label.is_empty() {
            format!("{stem}_素材{index:02}")
        } else {
            format!("{stem}_{label}")
        };
        let material_name: String = raw_name.chars().take(60).collect();
        let description = format!("来自 CorelDRAW 文档 {doc_name} 的图形 #{index}");

        let create = plugins_callback::call_plugin_response(
            "material_lib",
            "file_create",
            &json!({
                "name": material_name,
                "description": description,
                "cover": cover_url,
            }),
        );
        match create {
            Ok(_) => {
                let _ = plugins_callback::call_plugin_response(
                    "material_lib",
                    "version_create",
                    &json!({
                        "name": material_name,
                        "cover": cover_url,
                        "fuid": storage_uuid,
                        "logs": format!("由 CorelDRAW 文档 {doc_name} 拆分"),
                        "soft_ver": value_str(&doc, "version").unwrap_or(""),
                    }),
                );
                created_names.push(material_name);
            }
            Err(error) => errors.push(format!("素材入库失败: {error:#}")),
        }
    }

    let mut text = format!(
        "已从 CorelDRAW 文档「{doc_name}」拆分并导入素材库：\n- 图形总数：{total}，成功导出：{}，跳过：{skipped}，失败：{failed_count}\n- 已入库素材：{} 个（含 PNG 封面与 ostfil 版本）",
        exported.len(),
        created_names.len()
    );
    if !created_names.is_empty() {
        let preview: Vec<&str> = created_names
            .iter()
            .take(8)
            .map(String::as_str)
            .collect();
        text.push_str(&format!("\n- 素材示例：{}", preview.join("、")));
        if created_names.len() > preview.len() {
            text.push_str(&format!(" 等 {} 个", created_names.len()));
        }
    }
    if !errors.is_empty() {
        let preview: Vec<&str> = errors.iter().take(3).map(String::as_str).collect();
        text.push_str(&format!("\n- 部分失败：{}", preview.join("；")));
    }
    text
}

fn handle_split_material_intent(prompt: &str) -> Option<String> {
    if !is_split_material_intent(prompt) {
        return None;
    }
    Some(split_materials_to_library())
}

fn handle_project_intent(dialogue_uid: &str, prompt: &str, files: &[Value]) -> Option<String> {
    if !is_project_intent(prompt) {
        return None;
    }
    let doc_info = active_doc_info();
    let Some(source) = resolve_project_source(prompt, files, dialogue_uid, doc_info.as_ref()) else {
        return Some(format!(
            "无法执行本地项目保存：未找到当前文档或附件。请先打开或上传一个设计文件（本地插件 {OPEN_PLUGIN}.doc_save_as）。"
        ));
    };
    // 显式绝对路径仍走 CorelDRAW 另存；其余项目保存统一进入 workspace_lib 项目管理。
    if extract_target_path(prompt).is_some() {
        let plan = plan_project(prompt, &source);
        return Some(save_project(&plan));
    }
    Some(save_to_workspace_project(prompt, &source))
}

/// 处理文件相关请求；返回 `None` 表示不是文件类需求（继续走原有插件 / 云模型流程）。
pub fn handle(dialogue_uid: &str, prompt: &str, files: &[Value]) -> Option<String> {
    if let Some(content) = handle_split_material_intent(prompt) {
        return Some(content);
    }
    if let Some(content) = handle_project_intent(dialogue_uid, prompt, files) {
        return Some(content);
    }

    if files.is_empty() {
        if !is_open_intent(prompt) {
            return None;
        }
        if let Some(path) = extract_path(prompt) {
            let name = Path::new(&path)
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(&path)
                .to_string();
            return Some(open_and_format(&name, &path));
        }
        return Some(format!(
            "本地文件操作需要具体文件：请通过输入框的附件按钮或拖拽上传文件，由本地插件 {OPEN_PLUGIN}.{OPEN_SYMBOL} 打开（不会发送给云端模型）。"
        ));
    }

    let mut lines = Vec::new();
    for file in files {
        match resolve_file(file) {
            Ok((name, path)) => lines.push(open_and_format(&name, &path)),
            Err(error) => lines.push(format!(
                "本地插件 {OPEN_PLUGIN}.{OPEN_SYMBOL} 无法打开文件：{}：{error}",
                file_display_name(file)
            )),
        }
    }
    Some(lines.join("\n\n"))
}
