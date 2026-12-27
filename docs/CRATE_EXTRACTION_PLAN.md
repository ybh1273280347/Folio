# Folio 的三阶段 crate 拆分与交接

审计基线为 `main` 的 `bea2bde5`。本轮只处理 SVG、图谱和文档属性。判断依据是已有消费者能否共享稳定契约、能否独立验证底层逻辑，以及迁移能否消除实际重复或双向依赖。没有编译提速目标。

| 阶段 | 分支 | 当前进度 | 完成标志 |
| --- | --- | --- | --- |
| 1 · SVG | `refactor/svg` | 用户批准合并，已合入本地 main | 独立库与调用方迁移完成，验证范围见下文 |
| 2 · 图谱 | `refactor/graph` | 已合入本地 main | 窗格和工具共用独立引擎，定向验证及桌面验收见下文 |
| 3 · 属性 | 建议 `refactor/properties` | 下一阶段，从更新后的本地 main 开始 | Markdown 和数据库共用同一属性契约，存储与草稿验收通过 |

## 下一次会话从这里开始

1. 先看 `git status --short --branch`、`git log -8 --oneline`、[开发约定](../AGENTS.md) 和 [架构指南](../ARCHITECTURE.md)。检查前一阶段的提交是否已经进入本地 main。若仍待验收，先接续该阶段，不在其分支上叠加新阶段。
2. 每阶段从更新后的 main 在当前目录开一个分支。按下列顺序分批提交，迁移调用方后删除旧实现。不要复制契约、保留临时转发层或新建通用 core。同步更新架构指南与本表。
3. 对所在 crate 运行定向用例。新增 path 依赖后同步根 Cargo.lock。根目录用 `cargo test --locked -p <库名> <过滤词>` 和 `cargo test --locked --bin folio-gpui-prototype <过滤词>`，按现有用例选择过滤词。
4. 用 `pwsh -NoProfile -File .\scripts\fast-release.ps1` 构建，将 exe、同目录 WebView2Loader.dll、隔离数据目录和预设样例一起交付。记录实际通过的检查、未验证项和验收包位置。桌面验收通过后才保留历史合入 main。远端推送单独处理。

## 阶段一 · folio-svg

**目标**　消除图片查看器与共享 SVG 的重复绘制，把字体资源装配留在应用。依赖方向为应用和 folio-canvas 使用 folio-svg，库不引入 GPUI、画布、主题或资源路径。

1. 从原 `src/svg/{compat,fonts,mod}.rs` 提取清理、CSS 与 foreignObject 兼容处理、字体映射和回退、usvg 配置、Pixmap 与预乘 BGRA。应用缓存字体库，按原路径加载系统和画布字体，构造 RenderImage。
2. 迁移 [查看器](../src/image/viewer.rs)、灯箱、剪贴板、Mermaid、LaTeX 插图预览及画布的重复实现。保留查看器 0.25 分桶、8 倍上限、过期任务检查和原错误语义。画布资源上限 2048，画布 PNG 上限 4096，两者最多放大 2 倍。LaTeX 保留原独立比例。SVG 原文、PNG 和 PDF 分别走原输出路径。
3. 核对剪贴板尾零、中文回退、透明色与红蓝通道、复杂富文本提示、缩放、Markdown 图片与 Mermaid、Draw.io 以及画布导出。确认 PDF 矢量路径未被预览上限截断。

**交接记录**　实现入口见 [folio-svg](../crates/folio-svg/src/lib.rs)、[应用装配](../src/svg/mod.rs)、[画布资源](../crates/folio-canvas/src/assets.rs) 和 [画布导出](../crates/folio-canvas/src/export.rs)。新库 5 个用例、画布导出 1 个用例和应用 12 个用例通过，快速构建通过。根目录复跑命令如下。

```pwsh
cargo test --locked -p folio-svg -j 3
cargo test --locked -j 3 -p folio-canvas -p folio-gpui-prototype --lib --bin folio-gpui-prototype svg
pwsh -NoProfile -File .\scripts\fast-release.ps1
```

**阶段结束**　实现提交 `51a36ecb` 已按用户指示合并。代理未实测桌面交互，未记录逐项人工验收结果。需要复查时，本机运行 `target\acceptance\svg-stage1\Start.cmd`，按 `sample/01-Check.md` 操作。脚本单独设置 FOLIO_USER_DATA，验收包位于 Git 忽略的 target 目录。

## 阶段二 · folio-graph

**实现**　从本地 `bdf15113` 开始，移除原有的 `GraphSnapshot::build`。[窗格刷新](../src/workspace/graph.rs) 和 [AI 请求](../src/workspace/tools/graph.rs) 共用 [project_graph](../src/graph/project.rs)。独立文件路径仅由窗格提供。[folio-graph](../crates/folio-graph/src/lib.rs) 仅依赖标准库。

1. **取数、快照与过滤**（`c9d93d01`）。应用保留文件分类、标签快照和缺失源文件判断。Markdown 与 Canvas 的 `visit_active_links` 在同一 SQLite 读事务执行。GraphBuilder 维护路径索引、边去重、权重和度数。GraphSnapshot 按节点类型和关系投影 VisibleGraph。
2. **布局与模拟**（`ed12f364`）。[GraphSimulation](../crates/folio-graph/src/layout.rs) 直接查旧快照索引复用位置。径向布局复用局部过滤的父节点，多个候选按节点索引择先。[pane](../src/graph/pane) 保留 GPUI 绘制、命中、相机与交互。
3. **查询与协议**（`7659fc35`）。[QueryGraph](../crates/folio-graph/src/query.rs) 一次建立按附件选项过滤的邻接索引和度数，按原边序计算邻域、概览和最短路径。[应用协议](../src/graph/query.rs) 保留参数、JSON 字段、错误映射、排序和截断。

**验证**　库 3 项、应用 3 项、架构边界 2 项和 Node 宿主 1 项通过。覆盖收敛、径向分层、双向边、位置复用、零跳附件、跨索引建图、缺失源和工具参数。桌面编译检查与快速构建通过。定向复跑命令如下。

```pwsh
cargo test --locked -j 3 -p folio-graph --lib
cargo test --locked -j 3 --bin folio-gpui-prototype graph::
cargo test --locked -j 3 --test architecture_boundaries
node --test resources/pi-host/test/graph-tools.test.mjs
pwsh -NoProfile -File .\scripts\fast-release.ps1
```

**本机验收**　运行 `target\acceptance\graph-stage2\Start.cmd`，脚本设置独立的 `FOLIO_USER_DATA` 并打开 `sample/01-Start.md`。实测全局 5 节点、局部一跳 3 节点、二跳新增 Board，附件、仅孤立、仅关联、拖动后刷新以及从边定位画布卡片和 Markdown 链接通过。

另用一次性检查从样例建立临时 SQLite 索引并执行 Rust 工具请求，原始结果保存在验收包的 `queries.jsonl`。依次为限一条的概览、入口二跳邻域、入口到画布的无向路径和有向路径、含附件的概览。重复引用权重为 2，无向两跳经 Hub，有向不通，含附件时边数从 4 增至 5。一次性检查已移除。未通过真实模型会话调用工具，未逐项实测标签着色、搜索和独立文件空间。

**后续交接**　第二阶段在本地合并，未推送远端。下一阶段按下文处理属性，尚未改动其实现。

## 阶段三 · folio-properties

**起点**　[数据库模型](../src/database/model.rs)、[查询](../src/database/query.rs)、[存储](../src/database/store.rs) 引用 FrontMatterValue，而 [yaml.rs](../src/markdown/frontmatter/yaml.rs) 又引用数据库的 PropertyType 和 PropertySchema。先核对 [正文同步](../src/markdown/frontmatter/sync.rs)、[数据库写入](../src/workspace/database.rs) 和 [标签同步](../src/workspace/tags/actions.rs)。

1. **共享类型。** 统一属性值、PropertyType、PropertySchema 和 SelectOption 的归属。检查现有 CellValue 与 FrontMatterValue 的转换边界，保留缺失值、空值、日期、布尔和多选的区别。保持已有 serde 键、默认值和 .base 格式。
2. **YAML 操作。** 迁移属性解析、标量和列表写入、类型转换、注释及换行保留。Markdown 继续调用编辑器唯一的 `split_frontmatter` 并负责整篇文档拼接。库只接收 YAML 与属性数据，不引入编辑器或 GPUI。
3. **迁移调用方。** 数据库、Markdown 属性区、标签同步和工具共用属性类型。项目 schema 表仍是类型和选项的权威来源。Markdown 正文为准，缓存只反映磁盘解析结果。非 Markdown 自定义属性仍在元数据库。草稿、冲突、搬移与回收站事务留在现有入口。不顺带拆整个数据库。

**验证**　用带注释、引号、CRLF、多选和 tags 的 Markdown，配合同项目 PDF、Canvas 和 .base。对比编辑前后非目标 YAML 与正文，验证标签双向同步、分组筛选、未保存草稿、外部变更冲突、重开、移动和回收恢复。核对非 Markdown 属性与项目 schema，避免将草稿写入磁盘缓存。

三阶段完成后停止。本轮不拆 files、Pi RPC、公式或整个数据库。出现独立消费者或测量证据后再评估。
