// src/ffi/task.rs
//
// 异步对话任务 FFI 接口：
// - `post_task_start`：创建后台对话任务，立即返回 `task_id`；
// - `post_task_status`：查询任务进度与步骤事件（页面切换后恢复用）；
// - `post_task_list`：列出进行中的任务；
// - `cyctron_set_event_sink`：cyctron 加载本库时注入的事件推送函数。
use crate::ffi::types::{ChatDialogue, ChatFlow};
use crate::utils::cjson::{err_msg, read_body, write_error, write_success};
use crate::utils::dialogue;
use crate::utils::errcode::ChatError;
use crate::utils::task;
use crate::utils::{chat, run_flow};
use serde::Deserialize;
use serde_json::{json, Value};
use std::ffi::{c_char, c_int};

/// `post_task_status` / `post_task_list` 请求。
#[derive(Debug, Default, Deserialize)]
struct TaskQueryReq {
    #[serde(default)]
    task_id: Option<String>,
    #[serde(default)]
    uuid: Option<String>,
}

/// 注入事件推送函数（由 cyctron 调用，签名：`void (*)(const char *topic, const char *json)`）。
#[unsafe(no_mangle)]
pub extern "C" fn cyctron_set_event_sink(sink: Option<task::EventSink>) {
    task::set_event_sink(sink);
}

/// 启动异步对话任务。
///
/// FFI-Symbol：`task_start`
/// 入参：同 `post_message`（`ChatFlow`：`prompt` 必填，`uuid` 等可选）
/// 出参：`{ task_id, uuid, created }`
#[unsafe(no_mangle)]
pub extern "C" fn post_task_start(json_in: *const c_char, json_out: *mut c_char) -> c_int {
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

    let (uuid, created) = match chat::prepare_dialogue(&dialogue) {
        Ok(found) => found,
        Err(e) => return write_error(json_out, e.code(), &e.message()),
    };

    let task_id = task::create_task(&uuid);
    let flow = ChatDialogue {
        uuid: Some(uuid.clone()),
        ..dialogue
    };
    let thread_task_id = task_id.clone();
    std::thread::spawn(move || {
        task::set_current(Some(&thread_task_id));
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_flow::run(&flow)
        }));
        task::set_current(None);
        match outcome {
            Ok(Ok(res)) => {
                task::finish_ok(&thread_task_id, json!({ "content": res["content"].clone() }));
            }
            Ok(Err(e)) => {
                task::finish_err(&thread_task_id, &format!("{}", e.message()));
            }
            Err(_) => {
                task::finish_err(&thread_task_id, "对话任务执行异常");
            }
        }
    });

    write_success(
        json_out,
        "success",
        json!({
            "task_id": task_id,
            "uuid": uuid,
            "created": created,
        }),
    )
}

fn parse_query(json_in: *const c_char, allow_empty: bool) -> Result<TaskQueryReq, i32> {
    let body = if json_in.is_null() {
        ""
    } else {
        read_body(json_in)?
    };
    if body.trim().is_empty() {
        return if allow_empty {
            Ok(TaskQueryReq::default())
        } else {
            Err(400102)
        };
    }
    serde_json::from_str(body).map_err(|_| 400102)
}

/// 查询任务状态与步骤事件。
///
/// FFI-Symbol：`task_status`
/// 入参：`{ task_id? , uuid? }`（`uuid` 为对话 id；按对话查询时优先返回进行中 / 最近任务）
/// 出参：`{ task: {...} | null }`
#[unsafe(no_mangle)]
pub extern "C" fn post_task_status(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    let req = match parse_query(json_in, true) {
        Ok(req) => req,
        Err(code) => return write_error(json_out, code, err_msg(code)),
    };
    if let Some(uuid) = req.uuid.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        if !dialogue::is_valid_uuid(uuid) {
            return write_error(
                json_out,
                400103,
                &ChatError::InvalidUuid(uuid.to_string()).message(),
            );
        }
    }
    let task = task::task_status(req.task_id.as_deref(), req.uuid.as_deref());
    write_success(json_out, "success", json!({ "task": task }))
}

/// 列出进行中的任务（可按对话 `uuid` 过滤）。
///
/// FFI-Symbol：`task_list`
/// 入参：`{ uuid? }`
/// 出参：`{ list: [...] }`
#[unsafe(no_mangle)]
pub extern "C" fn post_task_list(json_in: *const c_char, json_out: *mut c_char) -> c_int {
    let req = match parse_query(json_in, true) {
        Ok(req) => req,
        Err(code) => return write_error(json_out, code, err_msg(code)),
    };
    if let Some(uuid) = req.uuid.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        if !dialogue::is_valid_uuid(uuid) {
            return write_error(
                json_out,
                400103,
                &ChatError::InvalidUuid(uuid.to_string()).message(),
            );
        }
    }
    let data: Value = task::active_tasks(req.uuid.as_deref());
    write_success(json_out, "success", data)
}
