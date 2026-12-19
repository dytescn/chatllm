// tests/utils_local_file.rs —— 本地文件 / 项目保存意图识别与路径提取
use chatllm::utils::local_file::{
    extract_target_path, is_open_intent, is_project_intent, is_split_material_intent,
};

#[test]
fn project_intent_detects_default_directory_reply() {
    assert!(is_project_intent("默认目录创建。"));
    assert!(is_project_intent("按默认目录创建"));
    assert!(is_project_intent("帮我创建项目文件夹并保存文件"));
    assert!(is_project_intent("把当前文档另存为项目版本"));
    assert!(is_project_intent("保存到 D:\\项目\\263项目\\"));
}

#[test]
fn project_intent_ignores_questions_and_plain_chat() {
    assert!(!is_project_intent("怎么保存文件？"));
    assert!(!is_project_intent("如何创建项目文件夹"));
    assert!(!is_project_intent("你好"));
    assert!(!is_project_intent("介绍一下 CorelDRAW"));
}

#[test]
fn project_intent_ignores_material_library_requests() {
    // 素材 / 素材库保存走 think → chat_plugins（project_plugins 素材意图），不是项目保存。
    assert!(!is_project_intent("将图片内容保存到素材库"));
    assert!(!is_project_intent("把图片保存到素材库中"));
    assert!(is_project_intent("把当前文档另存为项目版本"));
}

#[test]
fn open_intent_detects_file_requests() {
    assert!(is_open_intent("打开文件"));
    assert!(is_open_intent("open file C:/tmp/a.cdr"));
    assert!(is_open_intent("上传文件"));
    assert!(is_open_intent("打开这个文件"));
    assert!(!is_open_intent("你好"));
    // 指代当前已打开的文件，不是「打开文件」请求。
    assert!(!is_open_intent("只是当前打开的这个文件。"));
    assert!(!is_open_intent("已经打开的文件"));
}

#[test]
fn target_path_extracts_absolute_paths() {
    assert_eq!(
        extract_target_path("保存到 D:\\项目\\263项目\\").as_deref(),
        Some("D:\\项目\\263项目\\")
    );
    assert_eq!(
        extract_target_path("请把 263.cdr 另存为 E:/tmp/263.cdr").as_deref(),
        Some("E:/tmp/263.cdr")
    );
    assert_eq!(extract_target_path("保存到默认项目目录"), None);
    assert_eq!(extract_target_path("帮我创建项目文件夹"), None);
}

#[test]
fn split_material_intent_detects_material_requests() {
    assert!(is_split_material_intent("将现在的文件，拆分成一些素材，放到我的素材库中。"));
    assert!(is_split_material_intent("将现在打开的cdr文件，拆解为素材。"));
    assert!(is_split_material_intent("把当前设计拆成素材"));
    assert!(!is_split_material_intent("怎么把 cdr 拆分成素材？"));
    assert!(!is_split_material_intent("开始编辑 263.cdr 文件了。"));
    assert!(!is_split_material_intent("你好"));
}
