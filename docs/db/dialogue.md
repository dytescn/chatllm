# 对话表 `dialogue`

存储对话元数据；消息内容在 `designdb/<dialogue_id>/messages`。

| 列 | 类型 / 默认 | 说明 |
| --- | --- | --- |
| `id` | TEXT PK | 对话 UUID |
| `title` | TEXT DEFAULT '' | 标题 |
| `token_count` | INTEGER DEFAULT 0 | 预留 |
| `status` | INTEGER DEFAULT 0 | 预留 |
| `is_pinned` | INTEGER DEFAULT 0 | 是否置顶 |
| `is_archived` | INTEGER DEFAULT 0 | 是否归档 |
| `show_status` | INTEGER DEFAULT 1 | `1` 显示，`2` 不显示 |
| `system_prompt` | TEXT | 对话级 system |
| `message_count` | INTEGER DEFAULT 0 | 消息条数 |
| `last_seq` | INTEGER DEFAULT 0 | 最后消息序号 |
| `created_at` | DATETIME | 创建时间（UTC） |
| `updated_at` | DATETIME | 更新时间（UTC） |

列表默认过滤 `is_archived = 0 AND show_status != 2`，按
`is_pinned DESC, updated_at DESC` 排序；`dialogue_list` 传 `"archived": 1` 时
只返回 `is_archived = 1 AND show_status != 2` 的已归档会话。消息新增后同步
`message_count` 与 `last_seq`。

## 会话标签表

### `dialogue_tag`（标签定义）

| 列 | 类型 / 默认 | 说明 |
| --- | --- | --- |
| `id` | TEXT PK | 标签 UUID |
| `name` | TEXT NOT NULL UNIQUE | 标签名称（≤ 24 字符） |
| `color` | TEXT DEFAULT '' | 颜色（如 `#2563eb`） |
| `created_at` | DATETIME | 创建时间（UTC） |
| `updated_at` | DATETIME | 更新时间（UTC） |

### `dialogue_tag_rel`（对话 - 标签关联）

| 列 | 类型 / 默认 | 说明 |
| --- | --- | --- |
| `dialogue_id` | TEXT NOT NULL | 对话 UUID |
| `tag_id` | TEXT NOT NULL | 标签 UUID |
| `created_at` | DATETIME | 关联时间（UTC） |
| 主键 | `(dialogue_id, tag_id)` | 同一对话同一标签只保留一条 |

表由 `setup.json` 在安装期用 `CREATE TABLE IF NOT EXISTS` 创建（可重复执行）；
`src/utils/tags.rs` 首次访问时调用 `dialogue::ensure_schema` 幂等建表。

表由 `setup.json` 在安装期用 `CREATE TABLE IF NOT EXISTS` 创建（可重复执行）；
`src/utils/dialogue.rs` 在首次访问时也会执行同一建表语句，并在旧库缺少
`system_prompt` 列时先查 `pragma_table_info` 再补列。因此宿主未执行 init（例如
缺少 cyctron）时，对话接口仍会自动建表，不再返回 `no such table: dialogue`。

轮次记录见 [`round.md`](round.md)，普通消息见 [`messages.md`](messages.md)。
