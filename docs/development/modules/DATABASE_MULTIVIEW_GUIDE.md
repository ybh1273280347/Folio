# Database 多视图拓展指南

本文档面向后续为 Folio 数据库新增视图（如看板 Board、画廊 Gallery、日历 Calendar 等）的开发者与 AI 助手，说明当前已完成解耦的模块边界、预留拓展点、接入步骤及必须避开的契约陷阱。

---

## 一、四层架构与归属边界

经过 `folio-database` 抽取与 `DatabasePane` 内部拆分，数据库模块现分为四层：

| 层级 | 权威路径 | 职责与约束 |
| --- | --- | --- |
| **1. 无头内核 Crate** | [crates/folio-database/](../../../crates/folio-database/src/lib.rs) | `.base` 文档与视图模型、数据源匹配与路径迁移、文档级属性发现、两阶段查询与各视图投影、拖拽改属性计划等纯计算。**禁止引入 GPUI、SQLite、文件 I/O 或应用 i18n/theme**（仅依赖 `folio-properties`、`serde`、`serde_json`、`chrono`）。 |
| **2. 宿主存储与扫描** | [src/database/store.rs](../../../src/database/store.rs) | 文件扫描、Markdown Frontmatter 缓存与草稿覆盖、PDF `/Info` 混合写入与回滚事务、SQLite 自定义属性、路径迁移与回收站生命周期。**不要搬进 `folio-database`**（事务所有权与宿主 `storage`/`files`/`markdown`/`tags` 强绑定）。 |
| **3. 共享 UI 容器与编辑器** | [src/database/pane/](../../../src/database/pane/mod.rs)、[cell_editor/](../../../src/database/cell_editor/mod.rs)、[toolbar/](../../../src/database/toolbar/mod.rs)、[src/ui/property_pills.rs](../../../src/ui/property_pills.rs) | `DatabasePane` 持有文档、行快照、视图无关的 `matched_rows`、共享工具栏、搜索/快筛、行多选/批量栏、共享属性编辑浮层（单选/多选/标签/日期/文件夹/行菜单）、锚点管理与 `DatabaseEvent` 发射器。与 Markdown 属性区共用的图标/胶囊在 `src/ui/property_pills.rs`。 |
| **4. 视图专属实现** | [src/database/table_view/](../../../src/database/table_view/mod.rs)（以及未来的 `views/<kind>/`） | 仅持有单个视图的交互状态、布局、虚拟滚动、绘制与专属手势（例如表格的 `TableViewState`、`cell.rs`、`render.rs`）。所有持久化写操作统一通过 `DatabaseEvent` 交由 `Workspace` 执行，视图不得直接修改磁盘或伪造权威快照。 |

---

## 二、已预留的 6 个拓展点

### 1. 两阶段查询与视图投影（`folio-database::query`）

查询已拆分为视图无关的基础过滤/排序与视图专属投影两步（见 [crates/folio-database/src/query.rs](../../../crates/folio-database/src/query.rs)）：

1. **`query_rows(...) -> MatchedRows`**（及可指定日期基准的 `query_rows_on_date`）：只执行数据源匹配、搜索、持久化筛选、快速筛选与排序，产出 `{ total_rows, row_indices }`（无列统计、无多值分组展开）。
2. **`project_table(rows, doc, view, &matched) -> TableProjection`**：仅表格消费，负责计算列统计 `stats` 与按 `view.group_by` 展开 `groups`。
3. **`collect_group_members(rows, indices, doc, col) -> GroupedMembers`**：已抽出的公共分组成员收集器，按类型化 `GroupKey` 收集值桶与 `unset` 桶，并自动处理 `CellValue::List` 多重成员及组内去重。

**新增视图接入方式**：在 `folio-database` 中新增平行投影函数（如 `project_board(rows, doc, view, &matched) -> BoardProjection`），直接消费 `MatchedRows` 与 `collect_group_members`，不要复用 `TableProjection` 或在 `group_rows_table` 上叠加布尔开关。

### 2. 类型化分组键 `GroupKey`

[GroupKey](../../../crates/folio-database/src/query.rs) 已将未分组、空值分组与字面值拆开：

- `GroupKey::All`：无分组视图的单一虚拟组（协议字符串 `""`）。
- `GroupKey::Unset`：字段缺失或为空的分组（协议字符串 `"__unset__"`）。
- `GroupKey::Value(String)`：真实字段值（即使字面值恰好等于 `"__unset__"` 也不会与 `Unset` 碰撞）。

**新增看板泳道时**：
- 先按 `PropertySchema.options` 顺序预建所有正式泳道（即便 `row_indices` 为空，也要保留空泳道供拖放）。
- 再把 `collect_group_members` 产出的成员填入对应泳道，并把未在 schema 中声明的遗留值追加到后面。
- 最后按视图配置决定是否展示 `GroupKey::Unset` 泳道（建议默认展示，允许卡片拖入清空该属性）。
- 仅在 `.base` JSON / AI 协议序列化边界使用 `GroupKey::as_protocol_str()` / `from_protocol_str()` 兼容历史字段。

### 3. 文档级属性发现 vs 表格补列（`BaseDocument`）

[BaseDocument](../../../crates/folio-database/src/model.rs) 已将属性发现与表格补列拆开：

- `discover_properties(rows, project_schemas)`：仅合并项目 schema、从数据源推断新属性并补全 Select/MultiSelect 选项，**不改动任何视图的列或卡片字段**。
- `sync_table_columns()` / `BaseView::sync_table_columns(properties)`：仅为表格视图补充缺失的属性列。
- `BaseView::references_column(col)`：检查视图是否在 columns / filters / sorts / group_by 中引用了某属性，`apply_project_schema` 已基于此判断。

**接入非表格视图时**：在多视图演进后，`sync_table_columns()` 应只对表格视图生效，不要把「发现新属性」等价于「卡片自动展示所有属性」；同时扩展 `references_column` 覆盖新视图引用的字段（如看板的 `card_fields`）。

### 4. `DatabasePane` 容器与 `ViewState` 枚举

[DatabasePane](../../../src/database/pane/mod.rs) 已移除所有表格专属字段，改为持有：

- `matched_rows: MatchedRows`：供 Header 文档计数、快速筛选、数据源摘要、表内搜索计数、`convert_auto_to_manual` 直接使用（完全不依赖表格投影）。
- `view_state: ViewState`（定义于 [src/database/pane/types.rs](../../../src/database/pane/types.rs)）：当前为 `ViewState::Table(TableViewState)`。

**新增视图时**：
1. 在 `src/database/` 下新建独立视图模块（如 `views/board/` 或 `board_view/`），定义专属的 `BoardViewState`（持有 `BoardProjection`、泳道滚动句柄、拖拽/焦点状态、视口尺寸等）。
2. 将 `ViewState` 扩展为 `Table(TableViewState) | Board(BoardViewState)`，利用 Rust 穷尽匹配补齐全部生命周期分派：
   - `recompute_query`：按当前 `view_state` 分派 `project_table` / `project_board`。
   - `render`（[src/database/pane/render.rs](../../../src/database/pane/render.rs)）：按 `view_state` 分派渲染主体。
   - `has_escape_target()` / `clear_transient_interactions()` / `clear_selection_and_edits()` / `prune_stale_targets(&live)` / `viewport_size()`：统一处理 `Escape`、切视图、快照刷新与外部同步时的状态清理。
3. **继续保留单个 `DatabasePane` GPUI 实体**，不要拆成多个嵌套 GPUI `Entity`，避免焦点路由、共享输入框和文档同步复杂度倍增。

### 5. 跨视图共享的属性编辑器、浮层与锚点隔离

- [src/database/cell_editor/mod.rs](../../../src/database/cell_editor/mod.rs) 现只保留跨视图共享的浮层与下拉基础设施（`open_select_editor`、`open_tags_editor`、`open_date_editor`、`open_folder_editor`、`ActiveOverlay::RowMenu`、`render_dropdown`），表格单元格渲染已迁至 [src/database/table_view/cell.rs](../../../src/database/table_view/cell.rs)。
- `DatabasePane::cell_anchor_key(&self, path, col, group)` 已将**当前视图 ID** 纳入锚点键（`cell:{view_id}:{group:?}:{path}:{col}`），避免多视图切换时浮层锚点串位。
- 新视图卡片上的属性点击可直接复用同一套 `open_*_editor` 和 `DatabaseEvent::SetProperty` / `UpdateTags` / `OpenDocument` / `CreateFile` / `DeleteFiles`。

### 6. 看板跨列拖拽的内核变更计划（建议接口）

看板跨泳道拖拽不要在 UI 中拼装属性覆盖逻辑，建议在 `folio-database` 提供纯函数：

```rust
pub fn plan_board_move(
    row: &DocumentRow,
    doc: &BaseDocument,
    view: &BaseView,
    from: &GroupKey,
    to: &GroupKey,
) -> Result<BoardMove, BoardMoveError>;
```

- **看板 UI**：负责命中泳道、拖拽预览与自动滚动，拿到 `from`/`to` 后调用 `plan_board_move`。
- **`folio-database`**：校验分组字段是否支持跨列修改、判断无变化操作、计算目标属性键值。
- **Workspace**：通过 `DatabaseEvent::SetProperty` 复用已有的 Markdown 草稿冲突保护、PDF 混合元数据事务与 SQLite 写入链路，**禁止视图层直接修改共享 `DocumentRow` 快照冒充成功**。

---

## 三、演进多视图时必须避开的 6 个坑

1. **`.base` JSON 双向兼容与未知视图保护**
   - 推荐将 `BaseView` 内部演进为 `layout: ViewLayout::Table(TableConfig) | Board(BoardConfig)`，在 serde 边界保持旧 Table 扁平 JSON 形状（缺 `kind` 视为 `table`），避免把所有视图字段平铺堆到 `BaseView` 顶层。
   - **特别注意**：[source.rs::patch_json](../../../crates/folio-database/src/model/source.rs) 会保留未知字段，但 [pane/actions.rs::emit_document_change](../../../src/database/pane/actions.rs) 是整份 `BaseDocument::to_json()` 重写。对于不认识的显式 `kind`，**绝不能静默解析成 Table**，否则用户一保存就会永久丢失该视图配置（应保留原始 JSON 节点或在编辑前明确拒绝/提示）。

2. **多视图切换与 `active_view_id` 归属**
   - `active_view_id` 目前持久化在 `.base` 文档内。如果每次切视图都写回文档，多窗口打开同一份共享草稿时会互相切换视图，也会因纯浏览动作把文件标脏。
   - 正式加入视图切换栏时，建议区分「文档默认视图（`document.active_view_id`）」与「窗格当前浏览视图（`pane.active_view_id`）」，并在界面明确什么时候更新文档默认视图。

3. **多值字段的「一文件多出现」语义**
   - 当按 `Tags` 或 `MultiSelect` 分组时，同一文件会出现在多个泳道/分组中。
   - 必须严格区分三种身份：**文件身份**（`path`，用于写属性/打开/删除）、**行索引**（`usize`，用于低成本投影）、**出现位置**（`(view_id, group_key, path)`，用于焦点、锚点和拖拽来源）。
   - 首版看板建议**只开放 `Select` 作为可拖拽修改的泳道字段**（`Kind`/`Modified` 只读，`Folder` 涉及真实文件移动，`Tags` 需走标签写入链路，`MultiSelect` 拖向「未设置」存在「仅移出当前项 vs 清空全部项」的产品语义歧义，待定稿后再开放）。

4. **看板自动排序 vs 手动排序**
   - 首版看板直接复用 `view.sorts` 自动排序即可，开启自动排序时不要展示会误导用户的同列插入指示线。
   - 若未来支持手动排序，应设计为视图级/泳道级顺序配置，避免向所有 Markdown YAML 写入全局 `rank` 字段，并明确处理文件改名/筛选隐藏/跨列写入部分失败等边界。

5. **泳道内新建文件的默认属性冲突**
   - 可直接复用 [default_properties_for_new_row_in_group](../../../crates/folio-database/src/query.rs)。
   - 注意：当在 `GroupKey::Unset` 泳道新建文件且视图存在同字段的 `AND` 等值筛选时，需明确以筛选条件优先还是阻止在该泳道新建，避免新文件创建后立刻跳入另一泳道。

6. **AI 工具协议与 Node 宿主同步**
   - [src/workspace/tools/database.rs](../../../src/workspace/tools/database.rs) 当前写死 `"kind": "table"`，且查询在分组展开后截断 `limit`（允许 `returned_rows > filtered_rows`）。
   - 新增 Board 视图时需同步更新 Rust 工具的 `view.kind`、创建参数校验、空泳道返回语义，以及 [pi-host/tools/workspace/database-tools.mjs](../../../pi-host/tools/workspace/database-tools.mjs) 与 `pi-host/test/database-tools.test.mjs`。

---

## 四、推荐的看板（阶段三）实施顺序

1. **内核演进**：在 `folio-database` 引入 `ViewLayout::Table / Board`（含旧 Table JSON 兼容与未知 `kind` 保护）、`project_board`（含空泳道）与 `plan_board_move`（首版 `Select`），补全纯单测。
2. **多视图切换栏**：在 `DatabasePane` 顶部增加视图切换/新建/重命名/删除交互，维护 `ViewState` 切换与瞬态状态清理。
3. **看板视图 UI**：新增 `BoardViewState` 与泳道/卡片渲染、卡片字段配置、跨泳道拖拽（走 `plan_board_move` + `DatabaseEvent`）和泳道内新建文件。
4. **AI 工具同步与验收**：更新 `workspace/tools/database.rs` 和 `pi-host` 工具测试，构建 `fast-release` 验收包完成 Table ↔ Board 切换、空泳道拖入、草稿冲突与 PDF 元数据写入回归。

---

## 五、改动后的定向验证命令

```pwsh
# 1. 验证无头内核依赖图与纯单元测试（无 GPUI / SQLite）
cargo tree --locked -p folio-database --depth 2
cargo test --locked -j 3 -p folio-database --lib

# 2. 验证模块归属与反向依赖边界
cargo test --locked -j 3 --test architecture_boundaries

# 3. 验证应用侧数据库、Markdown 属性区、文档搬移与 AI 工具
cargo test --locked -j 3 --bin folio-gpui-prototype -- database:: markdown::frontmatter:: workspace::tools::database workspace::documents::base_source_tests workspace::documents::relocation_tests

# 4. 验证 Node 侧数据库工具转发
node --test pi-host/test/database-tools.test.mjs

# 5. 构建桌面验收包
pwsh -NoProfile -File .\scripts\fast-release.ps1
```
