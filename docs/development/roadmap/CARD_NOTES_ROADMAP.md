# 卡片笔记（Card Notes）开发路线图

> 状态：阶段一～三开发完成，已通过卡片保存、跨视图同步与外部写入冲突的定向验收。
>
> 所属模块：Markdown / 知识空间 / Canvas / 全局排版设置

## 1. 设计目标

引入一种轻量、低成本记录的卡片笔记形态，以私人微博客（灵感集）的交互方式降低碎片化想法的记录门槛，并以便签纸作为统一的跨场景视觉容器，使其自然融入卡片墙、Markdown 正式文档与原生知识画布。

## 2. 已确认的架构与产品决策

| 决策项 | 结论 |
| --- | --- |
| **卡片身份标识** | 采用 `.card.md` 复合后缀（与 `.drawio.svg` 同构），仍归属 `FileKind::Markdown`；纯路径 O(1) 判定，天然继承编辑、反链、图谱、RAG、本地历史、回收站与标签。 |
| **默认存储与聚合** | 快速创建默认落盘至空间内可配置的默认目录（默认 `Cards/`），自动时间戳命名（无需起标题）；卡片墙全空间扫描任意位置的 `.card.md`，允许用户自由移动整理。 |
| **纸张配色、话题与 Frontmatter** | 单卡支持 6 种低饱和度纸张预设（`sand` / `wheat` / `sage` / `mist` / `lavender` / `blush`，亮暗双主题适配），以 YAML `color`、`created` 和独立的 `topics`（**话题**，界面保持轻量 `#话题` 呈现）持久化，与全局文件 `tags` 彻底解耦、互不污染。 |
| **全局手绘字体与画布解耦** | 在全局设置中新增「手绘字体」选项，支持用户选择系统已安装的任意字体；默认保留现有组合（拉丁 `Excalifont` + 中文 `Xiaolai`）。`folio-canvas` 改为消费该配置，解除硬编码 `Xiaolai`；便签容器共用同一项配置。 |
| **长度约束与转换语义** | 卡片建议上限 280 可见字符（跳过 frontmatter 与 Markdown 语法符，图片/块级公式按轻量占位折算）；编辑时采用**软约束**（温和字数提示 + 一键「转为普通笔记」），仅 `.md` → `.card.md` 转换时做硬校验。`.card.md` 转为 `.md` 后路径由 `relocate_document_references` 自动更新，引用处自动退化为普通文档引用/普通 `NoteCard`。 |
| **卡片墙编辑交互** | 遵循 [UI_UX_DESIGN.md](../guidelines/UI_UX_DESIGN.md) 原地展开原则：双击卡片或点击纯图标编辑按钮，在卡片墙原地无框编辑（失焦 / `Ctrl+Enter` 保存），右上角 `↗` 图标可打开完整 Markdown 标签页。 |
| **Markdown 嵌入语义** | 复用 `f71dd0dd` 的 `![[` 与 `[[` 双向切换能力，落盘标准语法 `![](relative/path.card.md)`；行内 `[摘要](path.card.md)` 保持普通链接，块级 `![](path.card.md)` 自动渲染为统一便签容器。 |

## 3. 分阶段实施计划

### 阶段一：基础能力、统一便签容器、卡片墙与手绘字体解耦（已完成）

1. **全局手绘字体设置与画布解耦**
   - `AppSettings` 新增 `handwritten_font`（空值代表默认 `Excalifont + Xiaolai` 组合）、`cards_directory`（默认 `"Cards"`）与 `card_use_handwritten_font`（默认 `true`）；
   - `folio-canvas` 的 `CanvasFontConfig` 读取 `handwritten_font`，渲染与 SVG/PNG/PDF 导出同步解耦；
   - 偏好设置面板复用 `DropdownSearch` 挂载手绘字体选择器与卡片偏好。
2. **文件分类与转换**
   - `src/files/kind.rs` 新增 `is_card_markdown`；
   - `src/files/operations.rs` 提供默认目录卡片创建及 `.card.md` ↔ `.md` 转换入口。
3. **独立领域模块 `src/cards/`**
   - `model.rs`：卡片元信息读取（`created` / `updated` / `color` / `topics` / 正文）和纸张色板。`model/text.rs` 负责可见字符与媒体占位计数、预览文本；
   - `sticky.rs`：**跨场景统一便签容器组件**（低饱和纸面、极细边界、柔光阴影、手绘/正文字体、Markdown + LaTeX + 任务列表渲染、弱化标签与时间脚注、悬停纯图标动作条）；
   - `wall.rs` 管理灵感集状态和瀑布流布局，`wall/filters.rs`、`wall/compose.rs`、`wall/tiles.rs` 分别负责筛选、录入与编辑、卡片展示。
4. **Workspace 与文件树接入**
   - `src/workspace/cards.rs` 参照全局图谱接入顶层卡片墙视图与侧栏入口；
   - 卡片墙优先叠加已打开的 `DocumentBuffer` 草稿，保存与删除走统一文档与回收站链路；
   - 文件树为 `.card.md` 提供便签图标及右键「转为普通笔记 / 转为卡片笔记」入口。

### 阶段二：Markdown 嵌入与 Canvas 便签集成（已完成）

1. **Markdown 嵌入**
   - `src/markdown/pane/slash.rs` 将 `![[` 候选扩展至 `.card.md`，保留 `[[` ↔ `![[` 双向切换；
   - `folio-markdown-editor` 与 `src/markdown/pane/` 识别指向 `.card.md` 的嵌入节点，挂载 `cards::sticky` 渲染，支持右上角 `↗` 跳转源文件与源文档变更实时同步；
   - 同步支持 Markdown PDF 导出的便签回退绘制。
2. **Canvas 集成**
   - `src/canvas/board/note_card.rs` 识别指向 `.card.md` 的 `NoteCard` 锚点，自动切换为 `cards::sticky` 便签外观，实时同步源内容与纸张色；
   - 普通文档节点与卡片便签自然混排，完整保留移动、连线、反链与路径重构；
   - `folio-canvas/src/export.rs` 增加卡片便签的 SVG/PNG/PDF 导出绘制。

### 阶段三：体验打磨与 AI 写作集成（已完成）

1. 结合真实使用反馈完成跨场景原地编辑、连续话题录入、更新时间持久化与外部写入热同步。
2. 在 [folio-markdown 技能](../../../pi-host/skills/folio-markdown/SKILL.md) 与 [pi-host/host.mjs](../../../pi-host/host.mjs) 系统提示中引导 AI 按需创建 `.card.md` 卡片笔记并在文档/画布中复用。

## 4. 验收标准

- **阶段一**：可在数秒内无标题记录想法并落盘 `.card.md`；卡片墙多列瀑布流、搜索/标签/纸色筛选、原地无框编辑、换色、转普通笔记、删除进回收站全部可用；设置中切换手绘字体可同时驱动卡片便签与画布手绘文本。
- **阶段二**：同一张卡片同时嵌入多个 Markdown 文档与画布，修改源文件后各引用处实时同步，三端视觉统一；转为普通 `.md` 后引用自动无损退化；已有 Markdown 与画布功能无回归。
- **阶段三**：AI 能按规范创建与引用卡片，整体工作流顺畅无阻塞。
