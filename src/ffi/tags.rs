// src/ffi/tags.rs
//
// 会话标签相关 FFI 接口：标签的增删改查与对话标签设置。
// 调用约定见 `docs/ffi.md`：`int (*)(const char *json_in, char *json_out);`
use crate::ffi::types::{
    DialogueTagListReq, DialogueTagSetReq, TagCreateReq, TagDeleteReq, TagUpdateReq,
};
use crate::utils::cjson::{err_msg, read_body, write_error, write_success};
use crate::utils::tags;
use serde::de::DeserializeOwned;
use std::ffi::{c_char, c_int};

/// 解析 JSON 请求体；空 body 按默认值处理。
fn parse_req<T: DeserializeOwned + Default>(json_in: *const c_char, allow_empty: bool) -> Result<T, i32> {
    let body = if json_in.is_null() {
        ""
    } else {
        read_body(json_in)?
    };
    if body.trim().is_empty() {
        return if allow_empty {
            Ok(T::default())
        } else {
            Err(400102)
        };
    }
    serde_json::from_str(body).map_err(|_| 400102)
}

/// 列出全部标签（含关联对话数量）。
///
/// FFI-Symbol：`tag_list`
/// 入参：`{}`（可省略）
/// 出参：`{ list: [{ id, name, color, created_at, updated_at, dialogue_count }] }`
#[unsafe(no_mangle)]
pub extern "C" fn post_tag_list(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    if let Err(code) = parse_req::<serde_json::Value>(json_in, true) {
        return write_error(json_out, code, err_msg(code));
    }
    match tags::list_tags() {
        Ok(data) => write_success(json_out, "success", data),
        Err(e) => write_error(json_out, e.code(), &e.message()),
    }
}

/// 创建标签（同名已存在时返回已有标签）。
///
/// FFI-Symbol：`tag_create`
/// 入参：`{ name, color? }`
/// 出参：`{ id, name, color, created_at, updated_at }`
#[unsafe(no_mangle)]
pub extern "C" fn post_tag_create(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    let req: TagCreateReq = match parse_req(json_in, false) {
        Ok(req) => req,
        Err(code) => return write_error(json_out, code, err_msg(code)),
    };
    match tags::create_tag(&req.name, req.color.as_deref()) {
        Ok(data) => write_success(json_out, "success", data),
        Err(e) => write_error(json_out, e.code(), &e.message()),
    }
}

/// 更新标签名称 / 颜色。
///
/// FFI-Symbol：`tag_update`
/// 入参：`{ id, name?, color? }`
/// 出参：`{ id, name, color, created_at, updated_at }`
#[unsafe(no_mangle)]
pub extern "C" fn post_tag_update(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    let req: TagUpdateReq = match parse_req(json_in, false) {
        Ok(req) => req,
        Err(code) => return write_error(json_out, code, err_msg(code)),
    };
    match tags::update_tag(&req.id, req.name.as_deref(), req.color.as_deref()) {
        Ok(data) => write_success(json_out, "success", data),
        Err(e) => write_error(json_out, e.code(), &e.message()),
    }
}

/// 删除标签（同时清理对话关联）。
///
/// FFI-Symbol：`tag_delete`
/// 入参：`{ id }`
/// 出参：`{ id, deleted: true }`
#[unsafe(no_mangle)]
pub extern "C" fn post_tag_delete(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    let req: TagDeleteReq = match parse_req(json_in, false) {
        Ok(req) => req,
        Err(code) => return write_error(json_out, code, err_msg(code)),
    };
    match tags::delete_tag(&req.id) {
        Ok(data) => write_success(json_out, "success", data),
        Err(e) => write_error(json_out, e.code(), &e.message()),
    }
}

/// 查询对话标签：传 `dialogue_id` 返回该对话的标签；不传返回全部对话-标签关联。
///
/// FFI-Symbol：`dialogue_tag_list`
/// 入参：`{ dialogue_id? }`
/// 出参：`{ list }`（指定对话时为该对话的标签数组）
#[unsafe(no_mangle)]
pub extern "C" fn post_dialogue_tag_list(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    let req: DialogueTagListReq = match parse_req(json_in, true) {
        Ok(req) => req,
        Err(code) => return write_error(json_out, code, err_msg(code)),
    };
    match tags::dialogue_tag_list(req.dialogue_id.as_deref()) {
        Ok(data) => write_success(json_out, "success", data),
        Err(e) => write_error(json_out, e.code(), &e.message()),
    }
}

/// 覆盖设置对话的标签集合。
///
/// FFI-Symbol：`dialogue_tag_set`
/// 入参：`{ dialogue_id, tag_ids: [...] }`
/// 出参：`{ dialogue_id, list: [...] }`
#[unsafe(no_mangle)]
pub extern "C" fn post_dialogue_tag_set(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    let req: DialogueTagSetReq = match parse_req(json_in, false) {
        Ok(req) => req,
        Err(code) => return write_error(json_out, code, err_msg(code)),
    };
    match tags::set_dialogue_tags(&req.dialogue_id, &req.tag_ids) {
        Ok(data) => write_success(json_out, "success", data),
        Err(e) => write_error(json_out, e.code(), &e.message()),
    }
}
