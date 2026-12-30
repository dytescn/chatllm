// tests/base_tags.rs —— 会话标签与归档列表的数据调用测试
mod common;

use chatllm::ffi::chat::patch_dialogue;
use chatllm::ffi::tags::{
    post_dialogue_tag_list, post_dialogue_tag_set, post_tag_create, post_tag_delete,
    post_tag_list, post_tag_update,
};

/// seed.ts 插入的基础对话。
const SEED_ID: &str = "11111111-1111-4111-8111-111111111111";
/// seed.ts 中 is_archived = 1 的对话。
const ARCHIVED_ID: &str = "44444444-4444-4444-8444-444444444444";

fn list_ids(res: &serde_json::Value) -> Vec<String> {
    res["data"]["list"]
        .as_array()
        .expect("data.list 应为数组")
        .iter()
        .filter_map(|row| row["id"].as_str().map(str::to_string))
        .collect()
}

fn tag_names(res: &serde_json::Value) -> Vec<String> {
    res["data"]["list"]
        .as_array()
        .expect("data.list 应为数组")
        .iter()
        .filter_map(|row| row["name"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn patch_dialogue_lists_archived_when_requested() {
    if !common::db_ready() {
        return common::skip("patch_dialogue 归档列表");
    }

    let active = common::call(patch_dialogue, r#"{"page":1,"page_size":50}"#);
    assert_eq!(active["code"], 200);
    assert!(!list_ids(&active).contains(&ARCHIVED_ID.to_string()));

    let archived = common::call(patch_dialogue, r#"{"archived":1,"page":1,"page_size":50}"#);
    assert_eq!(archived["code"], 200);
    let ids = list_ids(&archived);
    assert!(
        ids.contains(&ARCHIVED_ID.to_string()),
        "archived=1 应返回已归档对话"
    );
    assert!(!ids.contains(&SEED_ID.to_string()), "普通对话不应出现在归档列表");
}

#[test]
fn tag_create_list_update_and_set_on_dialogue() {
    if !common::db_ready() {
        return common::skip("会话标签增删改查");
    }

    let created = common::call(
        post_tag_create,
        r##"{"name":"重要-标签测试","color":"#2563eb"}"##,
    );
    assert_eq!(created["code"], 200);
    let id = created["data"]["id"].as_str().expect("应返回标签 id").to_string();
    assert_eq!(created["data"]["name"], "重要-标签测试");
    assert_eq!(created["data"]["color"], "#2563eb");

    // 同名创建幂等：返回已有标签。
    let duplicated = common::call(post_tag_create, r#"{"name":" 重要-标签测试 "}"#);
    assert_eq!(duplicated["code"], 200);
    assert_eq!(duplicated["data"]["id"], id);

    // 标签列表包含新标签。
    let listed = common::call(post_tag_list, "");
    assert_eq!(listed["code"], 200);
    let rows = listed["data"]["list"].as_array().unwrap();
    let row = rows
        .iter()
        .find(|row| row["id"] == id)
        .cloned()
        .expect("tag_list 应包含新标签");
    assert_eq!(row["dialogue_count"], 0);

    // 给对话设置标签；不存在的 tag_id 被忽略。
    let set_body = format!(
        r#"{{"dialogue_id":"{}","tag_ids":["{}","00000000-0000-4000-8000-000000000000"]}}"#,
        SEED_ID, id
    );
    let set = common::call(post_dialogue_tag_set, &set_body);
    assert_eq!(set["code"], 200);
    assert_eq!(tag_names(&set), vec!["重要-标签测试".to_string()]);

    // 读取单个对话的标签与全部关联。
    let per_dialogue = common::call(
        post_dialogue_tag_list,
        &format!(r#"{{"dialogue_id":"{}"}}"#, SEED_ID),
    );
    assert_eq!(per_dialogue["code"], 200);
    assert!(tag_names(&per_dialogue).contains(&"重要-标签测试".to_string()));

    let all = common::call(post_dialogue_tag_list, "{}");
    assert_eq!(all["code"], 200);
    let relations = all["data"]["list"].as_array().unwrap();
    assert!(relations.iter().any(|row| {
        row["dialogue_id"] == SEED_ID && row["tag_id"] == id && row["name"] == "重要-标签测试"
    }));

    // 重命名标签。
    let renamed = common::call(post_tag_update, &format!(r#"{{"id":"{}","name":"重要-已改名"}}"#, id));
    assert_eq!(renamed["code"], 200);
    assert_eq!(renamed["data"]["name"], "重要-已改名");

    // 删除标签会清理对话关联。
    let deleted = common::call(post_tag_delete, &format!(r#"{{"id":"{}"}}"#, id));
    assert_eq!(deleted["code"], 200);
    assert_eq!(deleted["data"]["deleted"], true);

    let after = common::call(
        post_dialogue_tag_list,
        &format!(r#"{{"dialogue_id":"{}"}}"#, SEED_ID),
    );
    assert!(tag_names(&after).is_empty(), "删除标签后对话标签应为空");
}

#[test]
fn tag_operations_validate_input() {
    if !common::db_ready() {
        return common::skip("会话标签参数校验");
    }

    let empty = common::call(post_tag_create, r#"{"name":"   "}"#);
    assert_eq!(empty["code"], 400305);

    let too_long = format!(r#"{{"name":"{}"}}"#, "标".repeat(30));
    let too_long = common::call(post_tag_create, &too_long);
    assert_eq!(too_long["code"], 400305);

    let bad_uuid = common::call(
        post_dialogue_tag_set,
        r#"{"dialogue_id":"not-a-uuid","tag_ids":[]}"#,
    );
    assert_eq!(bad_uuid["code"], 400103);

    let missing_dialogue = common::call(
        post_dialogue_tag_set,
        r#"{"dialogue_id":"99999999-9999-4999-8999-999999999999","tag_ids":[]}"#,
    );
    assert_eq!(missing_dialogue["code"], 400303);

    let bad_list = common::call(post_dialogue_tag_list, r#"{"dialogue_id":"bad"}"#);
    assert_eq!(bad_list["code"], 400103);

    let invalid_json = common::call(post_tag_create, "{oops");
    assert_eq!(invalid_json["code"], 400102);
}
