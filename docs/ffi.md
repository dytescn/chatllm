# chatllm C ABI 接口

`chatllm` 编译为 `cdylib`，导出 C ABI `post_*` 函数。
对话流程为 `think → chat_plugins → reply`；`check` 已移除，后续以插件形式提供。

## 1. 调用约定

```c
int (*)(const char *json_in, char *json_out);
```

| 约定 | 说明 |
| --- | --- |
| 输入 | NUL 结尾的 UTF-8 JSON；空指针 `400100`，非 UTF-8 `400101` |
| 输出 | 调用方提供 65,536 字节缓冲区；超限返回 `-2` |
| 返回值 | `0` 已写入；`-1` 输出指针为空；`-2` 缓冲区不足 |
| 响应 | `{"code":200,"data":{...},"msg":"success"}` |

## 2. 接口

| 导出函数 | 说明 | 文档 |
| --- | --- | --- |
| `post_chat` | 新建 / 续聊并执行对话流程 | [`ffi/chat.md`](ffi/chat.md) |
| `post_dialogue_list` | 对话分页列表（`archived: 1` 列出已归档会话） | [`ffi/dialogue_list.md`](ffi/dialogue_list.md) |
| `post_dialogue_update` | 更新对话字段 | [`ffi/dialogue_update.md`](ffi/dialogue_update.md) |
| `post_dialogue_search` | 按标题搜索 | [`ffi/dialogue_search.md`](ffi/dialogue_search.md) |
| `post_chat_detail` | 读取对话与消息 | [`ffi/chat_detail.md`](ffi/chat_detail.md) |
| `post_tag_list` | 列出会话标签（含关联对话数量） | — |
| `post_tag_create` | 创建会话标签（同名幂等） | — |
| `post_tag_update` | 更新标签名称 / 颜色 | — |
| `post_tag_delete` | 删除标签并清理对话关联 | — |
| `post_dialogue_tag_list` | 查询单个对话标签 / 全部对话-标签关联 | — |
| `post_dialogue_tag_set` | 覆盖设置对话的标签集合 | — |

### 会话标签接口参数

| 接口 | 入参 | 出参 |
| --- | --- | --- |
| `post_tag_list` | `{}`（可省略） | `{ list: [{ id, name, color, created_at, updated_at, dialogue_count }] }` |
| `post_tag_create` | `{ name, color? }` | `{ id, name, color, created_at, updated_at }`；同名标签已存在时返回已有标签 |
| `post_tag_update` | `{ id, name?, color? }` | `{ id, name, color, created_at, updated_at }` |
| `post_tag_delete` | `{ id }` | `{ id, deleted: true }` |
| `post_dialogue_tag_list` | `{ dialogue_id? }` | 传 `dialogue_id` 返回 `{ dialogue_id, list: [tag...] }`；不传返回 `{ list: [{ dialogue_id, tag_id, name, color }] }` |
| `post_dialogue_tag_set` | `{ dialogue_id, tag_ids: [...] }` | `{ dialogue_id, list: [tag...] }`；不存在的 `tag_id` 忽略 |

标签存于 `dialogue.db` 的 `dialogue_tag` / `dialogue_tag_rel` 表，见 [`db/dialogue.md`](db/dialogue.md)。

## 3. 错误码

| 码 | 含义 |
| --- | --- |
| `400100` | `json_in` 为空 |
| `400101` | 请求非 UTF-8 |
| `400102` | 请求 JSON 非法 |
| `400103` | uuid 非法 |
| `400300` | 创建对话失败 |
| `400301` | 追加 user 消息失败 |
| `400302` | 对话列表失败 |
| `400303` | 读取 / 更新对话失败 |
| `400304` | 插件未命中 / 信息缺失 / 调用失败 |
| `400305` | 标签操作失败（名称为空 / 过长 / 标签不存在） |

## 4. 相关文件

| 文件 | 内容 |
| --- | --- |
| `src/ffi/chat.rs` | FFI 入口 |
| `src/ffi/types.rs` | 请求结构 |
| `src/utils/run_flow.rs` | 流程编排 |
| `src/utils/taskflow.rs` | taskflow 读取 |
| `src/utils/think.rs` | `chat_think` 检索与回调 |
| `src/utils/chat_plugins.rs` | `chat_plugins` 逐条检索 → taskflow → 回调 |
| `src/utils/reply.rs` | `chat_reply` 与回复组装 |
| `src/utils/tags.rs` | 会话标签（`dialogue_tag` / `dialogue_tag_rel`） |
| `src/utils/plugins_lib.rs` | designplugin_lib 的 FFI 客户端，接口与参数见 [`plugins_lib.md`](plugins_lib.md) |


### 内部 / 隐藏对话（`skip_plugins`）

`post_message` 请求可带 `"skip_plugins": true`：跳过 `think` 与 `chat_plugins` 阶段，直接走云模型生成回复；`uuid` 不存在时默认按既有规则创建 `show_status = 2` 的隐藏对话（用于 plugins_uid 回调 / screen 首次加载优化等后台隐藏对话），若请求显式传 `"show_status": 1` 则以该 uuid 创建**可见**对话（如 workspace 设计文件以其 `fuid` 作为对话 uuid 的一对一对话），轮次记录照常写入（`think` / `plugins` 标记 `skipped`）。
