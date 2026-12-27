# Folio 的三阶段 crate 拆分与交接

审计基线为 `main` 的 `bea2bde5`。本轮只处理 SVG、图谱和文档属性。判断依据是已有消费者能否共享稳定契约、能否独立验证底层逻辑，以及迁移能否消除实际重复或双向依赖。没有编译提速目标。

| 阶段 | 分支 | 当前进度 | 完成标志 |
| --- | --- | --- | --- |
| 1 · SVG | `refactor/svg` | 用户批准合并，已合入本地 main | 独立库与调用方迁移完成，验证范围见下文 |
| 2 · 图谱 | `refactor/graph` | 已合入本地 main | 窗格和工具共用独立引擎，定向验证及桌面验收见下文 |
| 3 · 属性 | `refactor/properties` | 已合入本地 main | 属性契约和 YAML 操作独立，存储、草稿及桌面验收见下文 |

三阶段均已完成，合并保留各阶段提交历史，未推送远端。计划提交为 `95273a95`，SVG 和图谱合并分别为 `bdf15113`、`54a80ac4`。本轮到此结束。

## 阶段一 · folio-svg

**目标**　消除图片查看器与共享 SVG 的重复绘制，把字体资源装配留在应用。依赖方向为应用和 folio-canvas 使用 folio-svg，库不引入 GPUI、画布、主题或资源路径。

1. 从原 `src/svg/{compat,fonts,mod}.rs` 提取清理、CSS 与 foreignObject 兼容处理、字体映射和回退、usvg 配置、Pixmap 与预乘 BGRA。应用缓存字体库，按原路径加载系统和画布字体，构造 RenderImage。
2. 迁移 [查看器](../../src/image/viewer.rs)、灯箱、剪贴板、Mermaid、LaTeX 插图预览及画布的重复实现。保留查看器 0.25 分桶、8 倍上限、过期任务检查和原错误语义。画布资源上限 2048，画布 PNG 上限 4096，两者最多放大 2 倍。LaTeX 保留原独立比例。SVG 原文、PNG 和 PDF 分别走原输出路径。
3. 核对剪贴板尾零、中文回退、透明色与红蓝通道、复杂富文本提示、缩放、Markdown 图片与 Mermaid、Draw.io 以及画布导出。确认 PDF 矢量路径未被预览上限截断。

**交接记录**　实现入口见 [folio-svg](../../crates/folio-svg/src/lib.rs)、[应用装配](../../src/svg/mod.rs)、[画布资源](../../crates/folio-canvas/src/assets.rs) 和 [画布导出](../../crates/folio-canvas/src/export.rs)。新库 5 个用例、画布导出 1 个用例和应用 12 个用例通过，快速构建通过。根目录复跑命令如下。

```pwsh
cargo test --locked -p folio-svg -j 3
cargo test --locked -j 3 -p folio-canvas -p folio-gpui-prototype --lib --bin folio-gpui-prototype svg
pwsh -NoProfile -File .\scripts\fast-release.ps1
```

**阶段结束**　实现提交 `51a36ecb` 已按用户指示合并。代理未实测桌面交互，未记录逐项人工验收结果。需要复查时，本机运行 `target\acceptance\svg-stage1\Start.cmd`，按 `sample/01-Check.md` 操作。脚本单独设置 FOLIO_USER_DATA，验收包位于 Git 忽略的 target 目录。

## 阶段二 · folio-graph

**实现**　从本地 `bdf15113` 开始，移除原有的 `GraphSnapshot::build`。[窗格刷新](../../src/workspace/graph.rs) 和 [AI 请求](../../src/workspace/tools/graph.rs) 共用 [project_graph](../../src/graph/project.rs)。独立文件路径仅由窗格提供。[folio-graph](../../crates/folio-graph/src/lib.rs) 仅依赖标准库。

1. **取数、快照与过滤**（`c9d93d01`）。应用保留文件分类、标签快照和缺失源文件判断。Markdown 与 Canvas 的 `visit_active_links` 在同一 SQLite 读事务执行。GraphBuilder 维护路径索引、边去重、权重和度数。GraphSnapshot 按节点类型和关系投影 VisibleGraph。
2. **布局与模拟**（`ed12f364`）。[GraphSimulation](../../crates/folio-graph/src/layout.rs) 直接查旧快照索引复用位置。径向布局复用局部过滤的父节点，多个候选按节点索引择先。[pane](../../src/graph/pane) 保留 GPUI 绘制、命中、相机与交互。
3. **查询与协议**（`7659fc35`）。[QueryGraph](../../crates/folio-graph/src/query.rs) 一次建立按附件选项过滤的邻接索引和度数，按原边序计算邻域、概览和最短路径。[应用协议](../../src/graph/query.rs) 保留参数、JSON 字段、错误映射、排序和截断。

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

## 阶段三 · folio-properties

从本地 `54a80ac4` 开始。[folio-properties](../../crates/folio-properties/src/lib.rs) 的直接依赖只有 serde 和 serde_json。根 Cargo.lock 已同步。

1. **属性契约与调用方**（`fd6d11df`）。迁移 PropertyType、PropertySchema、SelectOption、FrontMatterValue 和 CellValue，所有调用方直接导入。原始结构只在 YAML 一侧保留，单元格保留原有带类型的 serde 格式。去掉无人使用的读取时类型提示，扫描与按 schema 查询分开。
2. **YAML 操作**（`719da1e4`）。[yaml.rs](../../crates/folio-properties/src/yaml.rs) 统一解析、格式化、行级改写及七种类型转换，移除重复的 FieldType。两个日期选择器使用 chrono 已有的月份天数接口。[Markdown 同步](../../src/markdown/frontmatter/sync.rs) 继续使用编辑器的 split_frontmatter 和原有整篇文档拼接规则。
3. **属性区与标签**（`6dc8f00b`）。复用单选、多选和标签列表解析。保留标签名称去重、草稿差量合并与不支持结构的保护。显式转为多选时布尔值可成为选项，读取标签时不接受布尔值。
4. **数据库与工具**（`081b0123`）。[工具行序列化](../../src/workspace/tools/database.rs) 与数据库视图共用 DocumentRow 的单元格投影。补测旧值、缺失键、空字符串与 null 的工具输出，并在草稿覆盖查询后直接断言 SQLite 缓存仍等于磁盘解析值。
5. **引号保留**（`961d6e58`）。桌面验收发现旧逻辑会去掉被编辑的普通标量引号。写回时沿用单、双引号及相应转义，保留布尔、列表和清空值的转换规则。

**数据归属**　项目 schema 由 project_property_schemas 维护。Markdown 属性以正文为准，DocumentBuffer 持有草稿与冲突，document_properties_cache 只保存磁盘解析值。PDF 和 Canvas 的值由 document_custom_properties 维护。事务、路径迁移、回收与恢复仍在[存储层](../../src/database/store.rs)及原文档生命周期入口。

**定向验证**　49 项通过，包括属性库 4 项、Markdown 8 项、数据库及工具与文档和标签 35 项、架构边界 2 项。另有 Node 宿主 1 项通过。桌面编译检查和脚本快速构建通过。以下从根目录执行。

```pwsh
cargo tree --locked -p folio-properties --depth 2
cargo test --locked -j 3 -p folio-properties --lib
cargo test --locked -j 3 --bin folio-gpui-prototype -- markdown::frontmatter:: database:: workspace::documents::buffer::behavior_tests workspace::documents::save_batch::behavior_tests workspace::documents::base_source_tests workspace::documents::relocation_tests tags::tests::
cargo test --locked -j 3 --test architecture_boundaries
node --test resources/pi-host/test/database-tools.test.mjs
pwsh -NoProfile -File .\scripts\fast-release.ps1
```

**本机验收**　双击 `target\acceptance\properties-stage3\Start.cmd`，同目录 README.md 有步骤与预期结果。独立 FOLIO_USER_DATA 和样例项目在 Git 忽略目录。桌面操作使用另一份副本。

- Overview.base 加载 4 行。两组按评分降序为 10、4.5 和 8、2。修改 Markdown 状态后分组从 2/2 变为 1/3。筛选带逗号的单个主题 `Data, QA` 只命中 01-Start。
- 数据库修改 Markdown 布尔值后逐字节比对，只有 false 改成 true。打开 Markdown 导入 Folio 和 QA 标签，给未打开的 Note 添加 QA 后，YAML 保留原来的 Folio 并追加 QA，表格显示两者。
- PDF 和 Canvas 的 done 写入 SQLite，两个源文件哈希保持不变。拖动 Paper.pdf 到 Archive 后 5 项属性随路径迁移。
- 最终构建用全新副本复验单选写回。先打开 Overview.base 加载项目 schema，切回 Markdown 将 Reading 改为 Done，关闭后重开仍显示 Done。整份文件与原件逐字节比较，仅 Reading 变为 Done，单引号、注释、CRLF 和正文保持原样。
- 外部冲突、删除草稿保护、重命名相关路径逻辑、回收恢复和彻底删除由定向测试覆盖，未逐项操作桌面。AI 只验证 Rust 请求与行输出及 Node 工具转发，未调用真实模型。
