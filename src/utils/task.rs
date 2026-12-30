// src/utils/task.rs
//! 异步对话任务与实时进度事件。
//!
//! - `post_task_start` 把一次对话流程放到后台线程执行，立即返回 `task_id`；
//! - 流程各阶段通过 [`emit_step`] 追加步骤事件（think / plugins / reply / done / error）；
//! - 步骤同时保存在任务快照中（供 `post_task_status` / `post_task_list` 增量或恢复查询），
//!   并在 cyctron 注入 event sink 时通过回调实时推送给订阅的 WebSocket 连接；
//! - 页面切换、连接断开都不会中断后台任务，重新进入对话后按 `dialogue_id` 查询恢复。

use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_char, CString};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// cyctron 注入的事件推送函数：`(topic, payload_json)`。
pub type EventSink = extern "C" fn(topic: *const c_char, json: *const c_char);

/// 单个对话任务的快照。
#[derive(Debug, Clone)]
pub struct TaskState {
    pub task_id: String,
    pub dialogue_id: String,
    /// `running` / `done` / `error`
    pub status: String,
    /// `think` / `plugins` / `reply` / `done` / `error`
    pub stage: String,
    pub steps: Vec<Value>,
    pub result: Option<Value>,
    pub error: Option<String>,
    pub event_seq: u64,
    pub created_at: i64,
    pub updated_at: i64,
}

impl TaskState {
    fn to_json(&self) -> Value {
        json!({
            "task_id": self.task_id,
            "dialogue_id": self.dialogue_id,
            "status": self.status,
            "stage": self.stage,
            "steps": self.steps,
            "result": self.result,
            "error": self.error,
            "event_seq": self.event_seq,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
        })
    }
}

/// 已完成任务保留上限，避免长期运行内存增长。
const MAX_FINISHED_TASKS: usize = 200;

static TASKS: OnceLock<Mutex<HashMap<String, TaskState>>> = OnceLock::new();
static SINK: OnceLock<Mutex<Option<EventSink>>> = OnceLock::new();

thread_local! {
    static CURRENT_TASK: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn tasks() -> &'static Mutex<HashMap<String, TaskState>> {
    TASKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn sink() -> &'static Mutex<Option<EventSink>> {
    SINK.get_or_init(|| Mutex::new(None))
}

/// 毫秒级 Unix 时间戳。
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 注入 / 清除 cyctron 事件推送函数（由 cyctron 加载库时调用）。
pub fn set_event_sink(cb: Option<EventSink>) {
    if let Ok(mut guard) = sink().lock() {
        *guard = cb;
    }
}

/// 任务事件所属的订阅 topic：`chatllm:dialogue:<dialogue_id>`。
pub fn topic_for(dialogue_id: &str) -> String {
    format!("chatllm:dialogue:{}", dialogue_id)
}

fn push_event(dialogue_id: &str, payload: &Value) {
    let Ok(guard) = sink().lock() else {
        return;
    };
    let Some(cb) = *guard else {
        return;
    };
    let Ok(topic) = CString::new(topic_for(dialogue_id)) else {
        return;
    };
    let Ok(body) = CString::new(payload.to_string()) else {
        return;
    };
    cb(topic.as_ptr(), body.as_ptr());
}

/// 在后台流程线程中把当前任务 id 绑定到线程局部，供埋点函数使用。
pub fn set_current(task_id: Option<&str>) {
    CURRENT_TASK.with(|slot| {
        *slot.borrow_mut() = task_id.map(str::to_string);
    });
}

fn current_task_id() -> Option<String> {
    CURRENT_TASK.with(|slot| slot.borrow().clone())
}

/// 创建任务快照并返回 `task_id`。
pub fn create_task(dialogue_id: &str) -> String {
    let task_id = uuid::Uuid::new_v4().to_string();
    let now = now_ms();
    let state = TaskState {
        task_id: task_id.clone(),
        dialogue_id: dialogue_id.to_string(),
        status: "running".to_string(),
        stage: "queued".to_string(),
        steps: Vec::new(),
        result: None,
        error: None,
        event_seq: 0,
        created_at: now,
        updated_at: now,
    };
    if let Ok(mut map) = tasks().lock() {
        map.insert(task_id.clone(), state);
        prune_finished_locked(&mut map);
    }
    task_id
}

fn prune_finished_locked(map: &mut HashMap<String, TaskState>) {
    let finished = map.values().filter(|t| t.status != "running").count();
    if finished <= MAX_FINISHED_TASKS {
        return;
    }
    let mut done: Vec<(String, i64)> = map
        .values()
        .filter(|t| t.status != "running")
        .map(|t| (t.task_id.clone(), t.updated_at))
        .collect();
    done.sort_by_key(|(_, updated)| *updated);
    let remove_count = finished - MAX_FINISHED_TASKS;
    for (task_id, _) in done.into_iter().take(remove_count) {
        map.remove(&task_id);
    }
}

/// 记录一个步骤事件并实时推送；不在任务线程中调用时忽略。
pub fn emit_step(stage: &str, status: &str, title: &str, detail: Option<Value>) {
    let Some(task_id) = current_task_id() else {
        return;
    };
    let now = now_ms();
    let (dialogue_id, payload) = {
        let Ok(mut map) = tasks().lock() else {
            return;
        };
        let Some(state) = map.get_mut(&task_id) else {
            return;
        };
        state.event_seq += 1;
        let seq = state.event_seq;
        state.stage = stage.to_string();
        state.updated_at = now;
        let step = json!({
            "seq": seq,
            "stage": stage,
            "status": status,
            "title": title,
            "detail": detail,
            "time": now,
        });
        state.steps.push(step.clone());
        let payload = json!({
            "task_id": state.task_id,
            "dialogue_id": state.dialogue_id,
            "status": state.status,
            "stage": state.stage,
            "event_seq": seq,
            "step": step,
            "updated_at": now,
        });
        (state.dialogue_id.clone(), payload)
    };
    push_event(&dialogue_id, &payload);
}

fn finish_locked(
    map: &mut HashMap<String, TaskState>,
    task_id: &str,
    status: &str,
    result: Option<Value>,
    error: Option<String>,
) -> Option<Value> {
    let state = map.get_mut(task_id)?;
    let now = now_ms();
    state.event_seq += 1;
    state.status = status.to_string();
    state.stage = status.to_string();
    state.result = result;
    state.error = error.clone();
    state.updated_at = now;
    let step = json!({
        "seq": state.event_seq,
        "stage": status,
        "status": status,
        "title": if status == "done" { "完成" } else { "失败" },
        "detail": error.map(|e| json!({ "error": e })),
        "time": now,
    });
    state.steps.push(step.clone());
    Some(json!({
        "task_id": state.task_id,
        "dialogue_id": state.dialogue_id,
        "status": state.status,
        "stage": state.stage,
        "event_seq": state.event_seq,
        "step": step,
        "result": state.result,
        "error": state.error,
        "updated_at": now,
    }))
}

/// 标记任务成功完成并推送结束事件。
pub fn finish_ok(task_id: &str, result: Value) {
    let payload = {
        let Ok(mut map) = tasks().lock() else {
            return;
        };
        let out = finish_locked(&mut map, task_id, "done", Some(result), None);
        prune_finished_locked(&mut map);
        out
    };
    if let Some(payload) = payload {
        if let Some(dialogue_id) = payload.get("dialogue_id").and_then(Value::as_str) {
            push_event(dialogue_id, &payload);
        }
    }
}

/// 标记任务失败并推送结束事件。
pub fn finish_err(task_id: &str, error: &str) {
    let payload = {
        let Ok(mut map) = tasks().lock() else {
            return;
        };
        let out = finish_locked(&mut map, task_id, "error", None, Some(error.to_string()));
        prune_finished_locked(&mut map);
        out
    };
    if let Some(payload) = payload {
        if let Some(dialogue_id) = payload.get("dialogue_id").and_then(Value::as_str) {
            push_event(dialogue_id, &payload);
        }
    }
}

/// 查询任务：优先按 `task_id`，否则按对话 `uuid` 取进行中（或最近更新）的任务。
pub fn task_status(task_id: Option<&str>, dialogue_id: Option<&str>) -> Option<Value> {
    let map = tasks().lock().ok()?;
    if let Some(task_id) = task_id.map(str::trim).filter(|v| !v.is_empty()) {
        return map.get(task_id).map(TaskState::to_json);
    }
    let dialogue_id = dialogue_id.map(str::trim).filter(|v| !v.is_empty())?;
    let mut candidates: Vec<&TaskState> = map
        .values()
        .filter(|t| t.dialogue_id == dialogue_id)
        .collect();
    if candidates.is_empty() {
        return None;
    }
    // 进行中的任务优先；否则取最近更新的任务。
    candidates.sort_by(|a, b| {
        let a_running = a.status == "running";
        let b_running = b.status == "running";
        b_running
            .cmp(&a_running)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    candidates.first().map(|t| t.to_json())
}

/// 列出进行中的任务（可按对话 `uuid` 过滤）。
pub fn active_tasks(dialogue_id: Option<&str>) -> Value {
    let list: Vec<Value> = match tasks().lock() {
        Ok(map) => {
            let mut items: Vec<&TaskState> = map
                .values()
                .filter(|t| t.status == "running")
                .filter(|t| match dialogue_id {
                    Some(uuid) => t.dialogue_id == uuid,
                    None => true,
                })
                .collect();
            items.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
            items.into_iter().map(TaskState::to_json).collect()
        }
        Err(_) => Vec::new(),
    };
    json!({ "list": list })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_lifecycle_and_events() {
        let dialogue_id = "11111111-1111-4111-8111-111111111111";
        let task_id = create_task(dialogue_id);
        set_current(Some(&task_id));
        emit_step("think", "running", "理解需求", None);
        emit_step("think", "done", "理解需求完成", Some(json!({"prompts": ["a"]})));
        set_current(None);
        finish_ok(&task_id, json!({"content": "ok"}));

        let status = task_status(Some(&task_id), None).expect("任务应存在");
        assert_eq!(status["status"], "done");
        assert_eq!(status["stage"], "done");
        assert_eq!(status["result"]["content"], "ok");
        let steps = status["steps"].as_array().expect("steps 应为数组");
        assert!(steps.len() >= 3);
        assert_eq!(steps[0]["stage"], "think");
        assert_eq!(steps[0]["status"], "running");

        // 按对话 uuid 查询
        let by_uuid = task_status(None, Some(dialogue_id)).expect("按对话可查到任务");
        assert_eq!(by_uuid["task_id"], task_id);
        // 进行中任务列表不包含已完成任务
        let active = active_tasks(Some(dialogue_id));
        assert!(active["list"].as_array().unwrap().is_empty());
    }

    #[test]
    fn emit_without_current_task_is_noop() {
        set_current(None);
        emit_step("think", "running", "无任务埋点", None);
        assert!(active_tasks(None)["list"].as_array().unwrap().is_empty());
    }

    #[test]
    fn unknown_task_returns_none() {
        assert!(task_status(Some("missing-task"), None).is_none());
        assert!(task_status(None, Some("22222222-2222-4222-8222-222222222222")).is_none());
    }
}
