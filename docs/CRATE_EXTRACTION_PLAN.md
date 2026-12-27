# Folio 的三阶段 crate 拆分与交接

审计基线为 `main` 的 `bea2bde5`。本轮只处理 SVG、图谱和文档属性。判断依据是已有消费者能否共享稳定契约、能否独立验证底层逻辑，以及迁移能否消除实际重复或双向依赖。没有编译提速目标。

| 阶段 | 分支 | 当前进度 | 完成标志 |
| --- | --- | --- | --- |
| 1 · SVG | `refactor/svg` | 代码与快速构建已完成，待桌面验收 | 渲染库独立，预览与导出验收通过 |
| 2 · 图谱 | 建议 `refactor/graph` | 待开始 | 图计算脱离项目取数，窗格和工具行为不变 |
| 3 · 属性 | 建议 `refactor/properties` | 待开始 | Markdown 和数据库共用同一属性契约，存储与草稿验收通过 |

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

本机运行 `target\acceptance\svg-stage1\Start.cmd`。启动脚本只为验收进程设置 FOLIO_USER_DATA。项目路径指向本机当前检出目录，样例与构建产物位于被 Git 忽略的 target 下，清理前请保留该目录。按 `sample/01-Check.md` 对照大幅 SVG、Mermaid、画布、Draw.io、复杂富文本及 TeX 插图。尚未实际操作桌面，需确认上述显示与导出结果后再合并。

## 阶段二 · folio-graph

**起点**　[图模型](../src/graph/model.rs) 的 `GraphSnapshot::build` 目前同时负责取数和建图。先追 [窗格刷新](../src/workspace/graph.rs) 与 [AI 请求](../src/workspace/tools/graph.rs)，两者都要迁移。保留全局、局部和工具各自的输入差异。

1. **取数与建图分离。** 应用保留 ProjectFile 分类、标签读取、缺失源文件判断及 SQLite。Markdown 与 Canvas 的 `visit_active_links` 必须在同一读事务执行。向库提供已分类的节点和边，库维护 ID 映射、去重、度数和快照。保持 Windows 路径大小写、未解析目标与边方向语义。
2. **过滤与布局。** 迁移 `compute_visible`、VisibleGraph 和 [GraphSimulation](../src/graph/layout.rs)。保留过滤后的邻接关系、双向边绘制与命中一致性、径向布局和刷新时位置复用。GPUI 绘制与交互留在 [pane](../src/graph/pane)。不要强行合并不同方向及过滤规则的遍历。
3. **查询与协议。** 从 [query.rs](../src/graph/query.rs) 提取 neighbors、overview 和 path 的计算，返回有类型的结果。工具参数、JSON 字段、排序、截断和 Failure 映射归应用。库不依赖 SQLite、GPUI 或工作区工具协议。

**验证**　保留应用侧跨索引建图用例，迁移布局与查询用例，关注缺失源文件、零跳附件过滤及局部图深度。预置互链 Markdown、链接到同一目标的画布、附件和未解析链接。用同一项目对照全局与局部图、筛选、拖动后刷新、三种工具查询结果。无需重建链接存储。

## 阶段三 · folio-properties

**起点**　[数据库模型](../src/database/model.rs)、[查询](../src/database/query.rs)、[存储](../src/database/store.rs) 引用 FrontMatterValue，而 [yaml.rs](../src/markdown/frontmatter/yaml.rs) 又引用数据库的 PropertyType 和 PropertySchema。先核对 [正文同步](../src/markdown/frontmatter/sync.rs)、[数据库写入](../src/workspace/database.rs) 和 [标签同步](../src/workspace/tags/actions.rs)。

1. **共享类型。** 统一属性值、PropertyType、PropertySchema 和 SelectOption 的归属。检查现有 CellValue 与 FrontMatterValue 的转换边界，保留缺失值、空值、日期、布尔和多选的区别。保持已有 serde 键、默认值和 .base 格式。
2. **YAML 操作。** 迁移属性解析、标量和列表写入、类型转换、注释及换行保留。Markdown 继续调用编辑器唯一的 `split_frontmatter` 并负责整篇文档拼接。库只接收 YAML 与属性数据，不引入编辑器或 GPUI。
3. **迁移调用方。** 数据库、Markdown 属性区、标签同步和工具共用属性类型。项目 schema 表仍是类型和选项的权威来源。Markdown 正文为准，缓存只反映磁盘解析结果。非 Markdown 自定义属性仍在元数据库。草稿、冲突、搬移与回收站事务留在现有入口。不顺带拆整个数据库。

**验证**　用带注释、引号、CRLF、多选和 tags 的 Markdown，配合同项目 PDF、Canvas 和 .base。对比编辑前后非目标 YAML 与正文，验证标签双向同步、分组筛选、未保存草稿、外部变更冲突、重开、移动和回收恢复。核对非 Markdown 属性与项目 schema，避免将草稿写入磁盘缓存。

三阶段完成后停止。本轮不拆 files、Pi RPC、公式或整个数据库。出现独立消费者或测量证据后再评估。
