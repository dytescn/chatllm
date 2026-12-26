# chat

- **导出函数**：`post_chat`
- **用途**：新建 / 续聊对话，执行 `think → chat_plugins → reply`

## 请求

| 字段 | 类型 | 必填 | 说明 |
| --- | --- | --- | --- |
| `prompt` | string | 是 | 用户消息 |
| `uuid` | string | 否 | 续聊已有对话 |
| `plugin_uuid` | string | 否 | 插件 uuid：作为对话 id 复用 / 新建；新建时把该插件 skills 写入 `system_prompt` |
| `show_status` | number | 否 | `1` 显示，`2` 不显示 |
| `title` | string | 否 | 标题；缺省取 `prompt` 前 20 字符 |
| `display_prompt` | string | 否 | 用户消息的展示文本（仅用于消息列表展示，不参与模型上下文；缺省同 `prompt`） |
| `max_tokens` | number | 否 | 兼容字段，当前忽略 |

目标对话优先级：`uuid` > 自动生成。

```json
{ "prompt": "你好", "title": "新对话" }
```

## 流程

1. `think`：先按用户输入检索 `chat_think`（可配置多条模拟对话），未命中回退固定关键词 `base`，命中插件并回调，结果直接交给 plugins；
2. `plugins`：用 think 的 Top1 `value` 检索 `chat_plugins`，按 `plugin_uuid` 读取 taskflow，执行回调；
3. `reply`：合并结果检索 `chat_reply`，命中插件并回调；未命中原样输出合并结果。

安全拦截：`think` 插件返回 `data.blocked = true` 时（如 `think_safety_call`），
跳过 `plugins` 与云模型，直接把 `data.outputs[0]` / `data.content` 作为回复返回，
轮次记录中 `think.blocked` 保存拦截文案、`plugins.status = "skipped"`。

回复内容规范化：若插件 / 模型返回 JSON 信封（`{"data":{"outputs":[...]}}` 或
`{"outputs":[...]}`），`reply` 只保留 `outputs` 文本作为 assistant 内容。

`check` 已移除，后续以插件形式提供。

## 响应

| 字段 | 类型 | 说明 |
| --- | --- | --- |
| `uuid` | string | 对话 id |
| `created` | boolean | 是否新建 |
| `content` | string | reply 阶段处理后的最终内容 |

```json
{
  "code": 200,
  "data": {
    "uuid": "11111111-1111-4111-8111-111111111111",
    "created": true,
    "content": "你好，有什么可以帮你？"
  },
  "msg": "success"
}
```

轮次记录见 [`../db/round.md`](../db/round.md)，消息字段见
[`../db/messages.md`](../db/messages.md)。
