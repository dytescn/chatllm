# 消息文档 `messages`

存储位置：`path = <dialogue_id>`、`collection = messages`，按 `seq` 升序。
轮次记录见 [`round.md`](round.md)。

## 普通消息

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `_id` | TEXT | 消息 id，UUID v4 |
| `dialogue_id` | TEXT | 对话 uuid |
| `seq` | INTEGER | 递增序号 |
| `role` | TEXT | `user` / `assistant` / `think` / `plugins` / `reply`；轮次记录无该字段 |
| `content` | TEXT / ARRAY | 普通消息正文；阶段消息为阶段 JSON；轮次记录为阶段数组 |
| `created_at` | INTEGER | Unix 毫秒 |

```json
{
  "_id": "b7e2f0c1-9a4d-4f6e-8c21-5d3a0b7e9f10",
  "dialogue_id": "11111111-1111-4111-8111-111111111111",
  "seq": 1,
  "role": "user",
  "content": "你好",
  "created_at": 1793785051554
}
```

写入流程：读取 `dialogue.last_seq` → `seq + 1` → 插入消息 → 更新
`dialogue.last_seq`、`message_count`、`updated_at`。

## 阶段消息

每个阶段完成后，除更新轮次记录外，还会单独插入一条阶段消息：

- `role = "think"`：think 阶段结果；
- `role = "plugins"`：plugins 阶段结果；
- `role = "reply"`：reply 阶段结果。

`content` 为该阶段的 JSON 对象，与轮次记录 `content` 数组中的对应元素一致。

## 读取视图

`chat_detail` 读取时做字段映射：

| 输出字段 | 来源 | 说明 |
| --- | --- | --- |
| `uuid` | `_id` | 移除 `_id` |
| `id` | `seq` | 新增，与 `seq` 相同 |
| `seq` | `seq` | 保留 |
| `dialogue_id` | 原字段 | 对话 uuid |
| `role` | 原字段 | `user` / `assistant` |
| `content` | — | 列表不返回（轮次记录 / 阶段消息的 JSON 可能很大） |
| `content_html` | 固定空字符串 | markparse 已移除 |
| `created_at` | 原字段 | Unix 毫秒 |

列表视图会移除 `content` 字段，避免轮次记录与阶段消息的 JSON 撑大响应。

## 展示列表与 flow

`chat_detail` 的 `messages.list` 只返回普通 `user` / `assistant` 消息：轮次记录
还原为 `user`（正文优先取 `user.display`，否则取 `user.content`，并附带 `files`），
阶段消息（`role = think` / `plugins` / `reply`）与无法识别的记录不返回。

轮次记录中的任务流摘要会生成 `flow` 附加到紧随其后的 `assistant` 消息上
（该轮没有 assistant 时回退到对应的 user 消息）：

```json
{
  "status": "ok",
  "duration_ms": 6,
  "stages": [
    {
      "key": "think",
      "status": "ok",
      "duration_ms": 2,
      "prompts": ["问候"],
      "outputs": ["测试你好"],
      "calls": []
    },
    {
      "key": "plugins",
      "status": "ok",
      "duration_ms": 3,
      "inputs": ["测试你好"],
      "outputs": ["插件结果"],
      "calls": [
        {
          "step": 1,
          "plugin": "do_test_chat",
          "callbacks": ["chat"],
          "response": "插件结果",
          "status": "ok",
          "duration_ms": 3
        }
      ]
    },
    {
      "key": "reply",
      "status": "ok",
      "duration_ms": 1,
      "input": { "content": "插件结果" },
      "outputs": ["插件结果"]
    }
  ]
}
```

- `stages` 按 `think` / `plugins` / `reply` 顺序输出实际写入的阶段；
- `duration_ms` 由 `end_time - start_time` 计算；
- 长文本（`params` / `prompt` / `response` / `outputs` 等）在摘要中会截断到
  2,000 或 4,000 字符并追加 `…`，避免撑大 `chat_detail` 响应；
- `flow` 只用于展示，不参与 `message_history` 模型上下文。

列表不会返回轮次记录顶层 `user` / `sys` 字段；`content` 仍只包含展示文本，
阶段消息的 JSON 不直接返回。assistant 消息的 `content` 若为插件 / 模型返回的
JSON 信封（`{"data":{"prompts":[...],"outputs":[...]}}` 或 `{"outputs":[...]}`），
只展示 `outputs` 文本（`reply::normalize_content`），与 chat_ui 展示层规则一致。

`message_history`（供应商上下文）只返回 `user` / `assistant` 消息：普通消息
按 `role` 取出，轮次记录由 `user` / `sys` 还原；不附加 `content_html`。
