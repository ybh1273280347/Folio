# Folio 画布 AI 工具后续路线图

> 状态：待规划实施（体验迭代完成后按需接入）  
> 关联文档：[CANVAS_BOUNDLESS_PLAN.md](../../history/CANVAS_BOUNDLESS_PLAN.md)  
> 预留挂载点：[src/workspace/tools/canvas.rs](../../../src/workspace/tools/canvas.rs)

## 1. 设计目标

在新一代 `folio-canvas`（基于 Boundless 二开）的人机交互与视觉规范稳定后，将 Folio 自有的 Pi Host + Workspace Tools 能力重新接入画布，使 AI 能够像人类一样以结构化事务方式读取、构建和修改无限白板，且所有 AI 修改均作为**单次可撤销的历史步**进入撤销栈。

## 2. 边界与原则

- **零思维导图自动排版负担**：不再恢复旧版 `CanvasViewMode::Tree`、`parentId` 树形自动布局或 `canvas_auto_layout` 导图模式；AI 布局基于自由坐标与显式空间约束（分组、网格对齐、层次排布）。
- **单向依赖约束**：AI 工具解析与事务校验放在 `crates/folio-canvas`（建议新增 `ops.rs`），Workspace 层 [src/workspace/tools/canvas.rs](../../../src/workspace/tools/canvas.rs) 仅做参数校验、文件读写或打开标签页的热更新桥接。
- **一等知识锚点**：AI 创建或更新 `NoteCard` 与元素挂载的 `ElementLink::Document` 后，必须复用 [src/canvas/index.rs](../../../src/canvas/index.rs) 自动同步 `.folio/metadata.sqlite3` 的 `canvas_links` 表，保证反链与知识图谱实时一致。

## 3. 计划接入的工具集

沿用 `pi-host/tools/workspace/canvas-tools.mjs` 入口并升级契约：

| 工具名 | 职责 | 关键字段与行为 |
| --- | --- | --- |
| `canvas_read` | 读取画布结构摘要或指定区域/元素详情 | 返回视口范围、元素列表（`id / kind / bounds / label / note / link / style`）、连线绑定关系与 `NoteCard` / `LinkCard` 摘要；大画布支持按坐标裁剪或仅返回元数据。 |
| `canvas_add_nodes` | 批量新增节点与卡片 | 支持 `rectangle / diamond / ellipse / text / note_card / link_card`；支持可选 `label`（自动生成绑定文本元素）、`style`（`stroke / background / fill_style / corner_style / roughness / opacity`）及 `link`（外链或项目文档锚点）。 |
| `canvas_add_edges` | 批量新增连线与箭头 | 支持 `arrow / line`、`from_id / to_id`（自动计算起止吸附锚点 `EndpointBinding`）、中间拐点、标签文本与 `straight / curved` 线型。 |
| `canvas_edit` | 局部更新已有元素 | 按 `id` 修改坐标、尺寸、样式、文本/批注内容、挂载链接或 z-order，不覆盖未指定字段。 |
| `canvas_delete` | 按 ID 批量删除元素 | 连带清理绑定文本标签及指向被删元素的箭头端点绑定。 |
| `canvas_clear` | 清空画布（需显式确认参数） | 保留画布背景与网格设置，将全部删除记为单步可撤销历史。 |

## 4. 事务与热更新链路

1. **事务模型（`crates/folio-canvas/src/ops.rs`）**：
   - 定义 `CanvasOp` 与 `Scene::apply_ops(&mut self, ops: &[CanvasOp]) -> Result<ApplyReport, OpError>`；
   - 在副本上预演全部操作，任一引用 ID 不存在或几何参数非法即整体回滚，避免半写入损坏 `.canvas` 文件。
2. **实时视图同步**：
   - 目标 `.canvas` 已在主标签页或分屏阅读栏打开时，通过 Workspace 通知对应 `CanvasPane` 在内存 `Scene` 上执行事务、压入 `History` 快照并触发持久化，确保用户按 `Ctrl+Z` 即可一键撤销整轮 AI 生成。
   - 未打开时直接读写 `.canvas` JSON 并刷新 `canvas_links` 索引。
3. **技能提示词同步**：
   - 同步更新 `pi-host/skills/folio-canvas/SKILL.md`，引导 AI 合理利用圆角矩形、条纹/网格/实心配色、文档卡片与外链挂载，避免节点重叠。

## 5. 接入验收标准

- 单元测试覆盖 `CanvasOp` 全量原语、非法 ID 回滚、箭头绑定自动清理与 `canvas_links` 同步；
- AI 一次对话生成包含图形、箭头、`NoteCard` 和 `LinkCard` 的复合白板后，在打开的画布标签页实时可见，且单次 `Ctrl+Z` 可完整撤销。
