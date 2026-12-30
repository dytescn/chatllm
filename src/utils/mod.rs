pub mod chat; // 对话入口（生命周期 + 调用 run_flow）
pub mod cloud; // 云模型调用（cloud_lib.chat_t2t 兜底）
pub mod chat_plugins; // chat_plugins 阶段的逐条插件调用
pub mod cjson; // ffi对话接口
pub mod db; // 结构化数据库
pub mod designdb; // 对象数据库
pub mod dialogue; // 对话内容
pub mod errcode; // 业务错误码
pub mod kv; // 用于对象查询
pub mod local_file; // 本地文件类需求（上传 / 打开文件）路由到本地插件
pub mod message; // 对话消息
pub mod plugins_callback; // 插件方法回调（加载、重入保护、FFI 调用）
pub mod plugins_lib; // designplugin_lib 的 FFI 客户端
pub mod reply; // 助手回复组装
pub mod run_flow; // 对话流程（think → plugins → reply）
pub mod skills; // designplugin_lib 的技能集合
pub mod tags; // 会话标签（dialogue_tag / dialogue_tag_rel）
pub mod task; // 异步对话任务与实时进度事件
pub mod taskflow; // 插件任务流读取
pub mod think; // 模型思考内容
pub mod time; // 时间工具
