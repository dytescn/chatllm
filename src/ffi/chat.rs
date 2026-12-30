// src/ffi/chat.rs
//
// chatllm 对话相关 FFI 接口，调用约定见 `docs/ffi.md`：
// `int (*)(const char *json_in, char *json_out);`
// 本层只做输入解析与错误码映射，业务逻辑在 `utils::chat` / `utils::run_flow` / `utils::dialogue`。
use crate::ffi::types::{ChatDialogue, ChatFlow, Dialogue, DialogueListReq, DialogueQuery};
use crate::utils::cjson::{err_msg, read_body, write_error, write_success};
use crate::utils::dialogue;
use serde_json::json;
use std::ffi::{c_char, c_int};

/// 对话列表。
///
/// FFI-Symbol：`patch_dialogue`
/// 入参：`DialogueListReq`（`keyword` / `page` / `page_size`，均可空，允许空 body）
/// 出参：`{ list, page, page_size, total }`
#[unsafe(no_mangle)]
pub extern "C" fn patch_dialogue(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    let body = if json_in.is_null() {
        ""
    } else {
        match read_body(json_in) {
            Ok(body) => body,
            Err(code) => return write_error(json_out, code, err_msg(code)),
        }
    };
    let req: DialogueListReq = if body.trim().is_empty() {
        DialogueListReq {
            keyword: None,
            page: None,
            page_size: None,
            archived: None,
        }
    } else {
        match serde_json::from_str(body) {
            Ok(req) => req,
            Err(e) => return write_error(json_out, 400102, &format!("invalid json: {}", e)),
        }
    };

    let archived = req.archived.unwrap_or(0) != 0;
    match dialogue::query_dialogue(req.keyword.as_deref(), archived, req.page, req.page_size) {
        Ok(data) => write_success(json_out, "success", data),
        Err(e) => write_error(json_out, 400302, &format!("list dialogue failed: {:#}", e)),
    }
}

/// 读取一条对话及其消息。
///
/// FFI-Symbol：`get_dialogue`
/// 入参：`DialogueQuery`（`uuid` 必填，`before_id` / `after_id` / `limit` 可选）
/// 出参：`{ dialogue: {...}, messages: { list, limit, first_id, last_id, has_more_before, has_more_after } }`
#[unsafe(no_mangle)]
pub extern "C" fn get_dialogue(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    let body = match read_body(json_in) {
        Ok(body) => body,
        Err(code) => return write_error(json_out, code, err_msg(code)),
    };
    let req: DialogueQuery = match serde_json::from_str(body) {
        Ok(req) => req,
        Err(e) => return write_error(json_out, 400102, &format!("invalid json: {}", e)),
    };

    match dialogue::dialogue_detail(&req.uuid, req.before_id, req.after_id, req.limit) {
        Ok(data) => write_success(json_out, "success", data),
        Err(e) => write_error(json_out, e.code(), &e.message()),
    }
}

/// 更新对话信息。
///
/// FFI-Symbol：`update_dialogue`
/// 入参：`Dialogue`（`uuid` 定位对话，`title` / `show_status` 为待更新项）
/// 出参：`{ id }`
#[unsafe(no_mangle)]
pub extern "C" fn update_dialogue(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    let body = match read_body(json_in) {
        Ok(body) => body,
        Err(code) => return write_error(json_out, code, err_msg(code)),
    };
    let req: Dialogue = match serde_json::from_str(body) {
        Ok(req) => req,
        Err(e) => return write_error(json_out, 400102, &format!("invalid json: {}", e)),
    };

    match dialogue::update_chat(
        req.uuid.as_deref(),
        req.title.as_deref(),
        req.show_status,
        req.is_pinned,
        req.is_archived,
    ) {
        Ok(id) => write_success(json_out, "success", json!({ "id": id })),
        Err(e) => write_error(json_out, e.code(), &e.message()),
    }
}

/// 创建一条对话。
///
/// FFI-Symbol：`chat`
/// 入参：`ChatFlow`（`prompt` 必填；`uuid` 非空时续聊已有对话）
/// 出参：`{ uuid, created, content }`
#[unsafe(no_mangle)]
pub extern "C" fn post_message(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    let body = match read_body(json_in) {
        Ok(body) => body,
        Err(code) => return write_error(json_out, code, err_msg(code)),
    };
    let req: ChatFlow = match serde_json::from_str(body) {
        Ok(req) => req,
        Err(e) => return write_error(json_out, 400102, &format!("invalid json: {}", e)),
    };

    let dialogue = ChatDialogue {
        uuid: req.uuid,
        plugin_uuid: req.plugin_uuid,
        content: req.prompt,
        title: req.title,
        show_status: req.show_status,
        files: req.files,
        skip_plugins: req.skip_plugins,
        display_prompt: req.display_prompt,
    };
    match crate::utils::chat::chat_message(&dialogue) {
        Ok(data) => write_success(json_out, "success", data),
        Err(e) => write_error(json_out, e.code(), &e.message()),
    }
}



/// `chat` 的导出入口。

/// `dialogue_list` 的导出入口。
#[unsafe(no_mangle)]
pub extern "C" fn post_dialogue_list(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    patch_dialogue(json_in, json_out)
}

/// `dialogue_search` 的导出入口。
#[unsafe(no_mangle)]
pub extern "C" fn post_dialogue_search(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    patch_dialogue(json_in, json_out)
}

/// `dialogue_update` 的导出入口。
#[unsafe(no_mangle)]
pub extern "C" fn post_dialogue_update(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    update_dialogue(json_in, json_out)
}

/// `chat_detail` 的导出入口。
#[unsafe(no_mangle)]
pub extern "C" fn post_chat_detail(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    get_dialogue(json_in, json_out)
}
