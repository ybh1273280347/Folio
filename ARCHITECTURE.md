# Folio 架构与开发指南

Folio 是 Windows 原生桌面应用。Rust/GPUI 进程负责工作区、文档交互、排版和导出。HTML 预览与 Draw.io 按需使用系统 WebView2。AI 对话界面留在 GPUI 进程内，模型会话及工具宿主运行在独立 Node/Pi 进程中，通过 stdio JSONL 通信。

## 模块归属

```mermaid
flowchart LR
    Main["main.rs · 应用启动"] --> Workspace["Workspace · 空间、文档与面板协调"]
    Workspace --> Panels["Markdown / PDF / 图片 / Draw.io / HTML"]
    Workspace --> Canvas["canvas · 原生知识画布"]
    Workspace --> Tools["workspace/tools · 解析当前工作区上下文"]
    Workspace --> Features["build / tags / annotations"]
    Tools --> Features
    Tools --> Panels
    Tools --> Canvas
    Tools <-->|工具事件与结果| AI["Rust AI 面板和 RPC"]
    AI <-->|stdio JSONL| Host["Node / Pi 宿主"]
    Panels --> SVG["folio-svg · 兼容预处理、字体解析与光栅化"]
    Canvas --> SVG
    Workspace --> Graph["graph · 项目取数与图谱窗格"]
    Tools --> Graph
    Graph --> Engine["folio-graph · 快照、过滤、布局和查询"]
    Workspace --> Database["database · 视图、查询与属性存储"]
    Tools --> Database
    Database --> Properties["folio-properties · 属性契约与 YAML 操作"]
    Panels --> Properties
    Tools --> Properties
```

| 需求 | 从哪里进入 | 该模块负责什么 |
| --- | --- | --- |
| 项目登记、空间切换与会话恢复 | [workspace/projects.rs](src/workspace/projects.rs)、[model.rs](src/model.rs) | 管理项目配置、当前空间和已保存的导航会话。`Project::root_path` 是项目根路径的统一投影，Workspace 的 `canonical_project_root` 统一提供需要磁盘边界判断的规范根路径，调用方不直接从 `folder` 字段重新构造路径。空间菜单切换时先建立监听，最近离开的三个目录空间可复用内存中的文件树快照。恢复文档后后台核对目录和反链，文件树版本变化时重扫，避免覆盖本地操作。构建、图谱、标签、数据库、反链、回收站和 workspace tools 均通过这些项目路径入口获得根路径。 |
| 文件格式、打开与保存 | [files.rs](src/files.rs)、[workspace/documents.rs](src/workspace/documents.rs)、[workspace/documents/](src/workspace/documents/) | `files` 是文件格式分类的唯一来源，统一提供 PDF、Markdown、Canvas、Base、Draw.io 和 TeX 判断。TeX 入口包括主文件选择、编译目标、批量编译、项目登记和工具参数校验，统一使用 `files::is_tex`。该模块同时负责路径边界、读写和磁盘版本校验。普通页签、阅读分栏、改名与会话恢复使用同一分派规则。`DocumentBuffer` 是打开文档草稿、已保存版本、冲突和删除状态的唯一状态来源，Workspace 只协调磁盘写入和后续索引同步。文本窗格共享缓冲，查看器随文件路径重新挂载。页面内部链接只把受支持目标交给 Folio，其余本地文件交给系统默认关联程序。 |
| 文件分类与读写 | [files.rs](src/files.rs) | 文件发现、可打开性、UTF-8 文档读写、磁盘版本校验和项目路径搬移匹配都由此提供。工作区和图谱共用可打开性判断。 |
| 文件树、选区、筛选和回收站 | [workspace/file_tree.rs](src/workspace/file_tree.rs) | 管理目录索引、选区、折叠、搜索、拖放和回收站视图。文件树拖放与数据库搬移共享文档模块的搬移入口；`files` 负责目标预检和禁止覆盖的实际移动，文档模块迁移已打开草稿、窗格和引用。 |
| 窗口布局、右侧面板和弹窗 | [workspace.rs](src/workspace.rs)、[workspace/panels.rs](src/workspace/panels.rs)、[workspace/dialogs.rs](src/workspace/dialogs.rs) | Workspace 组合各视图并协调专注模式。右侧面板管理功能中心、AI 和终端的切换及搜索焦点。确认弹窗保存待恢复的动作，选择后由原动作消费结果。 |
| Markdown 编辑、内容扩展与导出 | [markdown/](src/markdown/) | `pane` 管编辑、选区、大纲、`[[` 快捷插链与面板交互，窗格查找与替换由 [pane/search.rs](src/markdown/pane/search.rs) 管理，`links` 负责 Markdown 链接提取、相对路径自动重构与 SQLite 反链索引，`extensions` 提供编辑器、AI 和批注共用的公式与 Callout 扩展，`pdf` 消费 GPUI 文档绘制操作。通用块模型与输入行为在 [crates/folio-markdown-editor](crates/folio-markdown-editor/)。 |
| 公式、Mermaid、SVG 和字体 | [math.rs](src/math.rs)、[math_layout.rs](src/math_layout.rs)、[mermaid.rs](src/mermaid.rs)、[folio-svg](crates/folio-svg/src/lib.rs)、[svg](src/svg/mod.rs) | 公式排版和图表各自维护渲染生命周期。folio-svg 提供字节清理、兼容预处理、字体匹配、光栅化和预乘 BGRA 转换。应用加载并缓存系统和画布字体，构造 GPUI 预览图像。 |
| 原生知识画布 | [canvas/](src/canvas/)、[workspace/documents/canvas_links.rs](src/workspace/documents/canvas_links.rs) | `canvas` 管理 `.canvas` 模型、交互、树布局、撤销和导出。Workspace 管理共享草稿、文件移动、文档跳转和反链刷新。 |
| 文档管理型数据库 | [database/](src/database/)、[workspace/database.rs](src/workspace/database.rs)、[workspace/tools/database.rs](src/workspace/tools/database.rs) | `database` 管理 `.base`、查询、表格、属性存储和文案。查询层负责筛选候选和视图查询。[workspace/database.rs](src/workspace/database.rs) 接入文档生命周期；AI 工具调用 `database` 的模型与查询契约，写入 `.base` 时由文档模块复核磁盘版本并保护已打开的草稿。 |
| 知识图谱 | [workspace/graph.rs](src/workspace/graph.rs)、[workspace/tools/graph.rs](src/workspace/tools/graph.rs)、[folio-graph](crates/folio-graph/src/lib.rs) | 窗格与 AI 工具共用[项目取数](src/graph/project.rs)和无窗口计算引擎。Workspace 维护全局与局部窗格，协调刷新和文档跳转。[窗格](src/graph/pane/)负责 GPUI 绘制、命中和交互，[工具协议](src/graph/query.rs)负责参数、错误和结果呈现。 |
| PDF | [folio-pdf](crates/folio-pdf/src/lib.rs)、[folio-pdf-viewer](crates/folio-pdf-viewer/src/lib.rs)、[PdfPane](src/pdf/pane.rs) | 无窗口引擎负责解析与解密、目录与链接、文字排版、选区、高亮轮廓和 BGRA 光栅化。批注、知识库和 AI 引用直接依赖引擎。查看器负责 GPUI 图像转换、页面虚拟化和交互，仅依赖引擎与共享 UI 等下层库。窗格提供主题、文案、当前文档的问题标记，处理查看器事件，协调批注、AI、翻译和画布。 |
| 图片预览与 Draw.io | [image/](src/image/)、[drawio/](src/drawio/)、[web_view/](src/web_view/) | 图片模块管理查看器，Draw.io 拥有图表读写、画布通信与导出。WebView2 宿主与本地资源映射由 `web_view` 提供，轻量 HTML 预览也在这里。 |
| 编译与构建预览 | [build/](src/build/)、[workspace/build.rs](src/workspace/build.rs) | `build` 提供公共的构建结果、LaTeX 执行和后台批量策略。Workspace 的构建模块协调前台任务、日志和已发布的 PDF 预览。编译工具通过 [workspace/documents.rs](src/workspace/documents.rs) 的 `save_open_buffers` 完成冲突预检和脏文档保存，再启动后台构建。Markdown、图片各自生成 PDF，通过共享的构建结果回到前台。 |
| 标签、批注与撤销 | [tags/](src/tags/)、[annotations/](src/annotations/) | 标签查询、变更与撤销规则由 `tags` 管理。批注记录、定位和文件搬移由 `annotations` 管理。Workspace 与面板负责把结果反映到文件树、编辑区或阅读区。 |
| 知识库索引、搜索与 PDF 精修 | [rag/](src/rag/)、[workspace/panels/kb.rs](src/workspace/panels/kb.rs)、[kb/jobs.rs](src/workspace/panels/kb/jobs.rs) | [ProjectIndex](src/rag/project_index.rs) 为侧栏任务和 AI 工具提供重建、索引状态与 PDF 精修入口；AI 查询可按需首次建索引，侧栏查询只读取已有索引快照。查询可叠加打开的 Markdown 草稿，但不把草稿写入索引。Workspace 提供项目及草稿快照，并管理请求取消、面板进度和结果发布。 |
| AI 会话、工具和取消 | [ai/](src/ai/)、[workspace/tools/](src/workspace/tools/)、[pi-host/](resources/pi-host/) | Rust AI 层负责面板、会话视图和消息路由，[composer](src/ai/composer.rs) 管理发送确认与草稿恢复。Node 负责 Pi 会话和工具注册。Workspace 工具模块持有待完成的请求，按通道分派；项目切换时取消旧知识库请求，不把其结果发布到新项目的面板。 |
| 设置、主题、文案与终端 | [model.rs](src/model.rs)、[preferences.rs](src/preferences.rs)、[storage.rs](src/storage.rs)、[workspace/appearance.rs](src/workspace/appearance.rs) | `AppSettings` 定义默认值和显示范围。`storage` 负责旧设置迁移，界面和快捷操作使用相同范围，Workspace 应用变更并同步各面板。[theme.rs](src/theme.rs) 将设置投影到全局主题。[i18n/](src/i18n/) 与 [terminal/](src/terminal/) 分别负责文案和终端生命周期。 |

新增代码先按行为归属现有模块。模块目录收纳同一功能的实现、状态和测试。顶层共享组件服务于实际存在的多个调用方。只有 Workspace 才掌握当前窗口和文档上下文，功能层通过参数获得需要的路径、源内容或快照。

工作区子模块显式导入依赖。右栏、构建面板、图谱、知识库、标签和回收站的可变状态由各自模块维护。窗口装配通过状态查询和操作入口协调面板显隐、专注模式与空间切换。文件树与工具读取文件或标签快照，修改标签统一经过快照发布与 Markdown 属性同步。

## 依赖方向

拆分记录和阶段验收见[三阶段 crate 拆分与交接](docs/CRATE_EXTRACTION_PLAN.md)。

- [folio-properties](crates/folio-properties/src/lib.rs) 仅依赖 serde 和 serde_json。Markdown 属性区、数据库、Workspace 和 AI 工具直接使用同一套 `PropertySchema`、`PropertyType`、`SelectOption` 和值类型。[YAML 模块](crates/folio-properties/src/yaml.rs) 只处理 YAML 内容与换行约定，负责解析、局部写入和类型转换。日期选择器和属性控件留在应用。
- [Markdown 同步](src/markdown/frontmatter/sync.rs) 通过编辑器唯一的 [split_frontmatter](crates/folio-markdown-editor/src/import.rs) 取得围栏、YAML 和正文，负责保留 BOM、拼接文档及合并标签增量。数据库扫描通过此入口读取整篇 Markdown 的属性。标签名称匹配、去重与分配仍由应用处理，无法安全识别的 tags 不自动覆盖。
- `FrontMatterValue` 表示 YAML 的文本、布尔、列表和原始结构。`CellValue` 表示可持久化和查询的单元格。扫描跳过 tags、原始结构与空值，保留未经 schema 转换的标量。查询和 AI 行输出通过 `DocumentRow::cell_value` 应用列类型，非法数字保留为文本。主动改列类型时，YAML 转换仍按原规则清空不匹配的数字或日期。AI 的 JSON 参数与结果映射只在 [workspace/tools/database.rs](src/workspace/tools/database.rs) 处理。

- 应用和 [folio-canvas](crates/folio-canvas/src/assets.rs) 直接使用 folio-svg。调用方指定缩放和尺寸限制，画布资源、导出和 LaTeX 插图预览保留各自的策略。PNG 编码使用原始 Pixmap，GPUI 图像使用预乘 BGRA。矢量 PDF 直接使用解析树。

- [folio-graph](crates/folio-graph/src/lib.rs) 只依赖标准库。`project_graph` 使用 `files` 分类、匹配标签，在同一 SQLite 只读事务内依次访问 Markdown 和 Canvas 反链。只有取数前已列出的文件可以发出边。窗格在无项目文件时可传入独立文件，工具仅使用目录空间文件。引擎按路径建索引，按源、目标和边类型聚合权重并计算度数。
- [布局](crates/folio-graph/src/layout.rs) 按旧快照的节点 ID 复用坐标，局部径向布局使用可见性过滤产生的父节点。绘制与命中共用过滤后的有向边对。[查询](crates/folio-graph/src/query.rs) 从完整快照按附件选项构造邻接索引，保留入链、出链和最短路径的方向语义。工具排序、截断和 JSON 编码归应用。
- [folio-rag](crates/folio-rag/src/lib.rs) 负责文本和 PDF 页面分块、SQLite 索引、混合检索、重排、侧栏快照和摘要定位。它依赖 `folio-inference` 的分词能力，通过 `QueryEmbedder` 和 `Reranker` 使用调用方提供的模型服务。引擎不读取项目设置、批注文件或导出清单。
- [rag/extract.rs](src/rag/extract.rs) 从 PDF 和批注提取内容，[rag/pipeline.rs](src/rag/pipeline.rs) 将项目文件、OCR 缓存和向量增量同步到索引。[ProjectIndex](src/rag/project_index.rs) 按路径和内容哈希识别未修改的 PDF 导出稿，供检索结果去重和共享原文件配额。
- [folio-inference](crates/folio-inference/src/lib.rs) 管理 Qwen3 分词器、查询指令和 Windows 原生 CUDA 推理。分块与推理共享分词器，HTTP 与 CUDA 共用查询格式。[rag/client.rs](src/rag/client.rs) 根据应用设置选择后端，负责服务进程管理、回退和触发空闲释放。

- `files`、`model` 和 `storage` 提供无窗口的路径、格式、配置和持久化基础契约，不依赖 `Workspace` 或 GPUI 视图。
- `database`、`tags`、`annotations`、`rag`、`graph`、`canvas` 和 `build` 拥有各自的业务模型、查询与后台任务。它们通过参数、快照和结果类型与 Workspace 交互，不持有 Workspace 的可变状态。
- `workspace` 是当前空间、窗口、打开文档和面板的协调层。`workspace/tools` 从请求解析活动项目和共享文档，再调用功能模块的稳定入口。
- `ai` 维护会话与 RPC 协议，不能通过隐式全局状态访问文件或面板。Node/Pi 宿主只依赖 JSONL 工具契约。
- 新模块只能沿这些方向增加依赖。需要反向访问时，先把所需数据收敛为快照或显式操作参数，再由 Workspace 负责装配。[源码边界检查](tests/architecture_boundaries.rs) 在 CI 中阻止指定功能模块反向依赖 `workspace`，并禁止用 `#[path]` 重定向模块归属。

## 数据由谁维护

| 数据 | 权威来源与写入入口 |
| --- | --- |
| 文档与草稿 | 文档保存于原路径。[DocumentBuffer](src/workspace/documents/buffer.rs) 持有当前草稿、已保存快照和外部冲突，统一处理保存、磁盘同步和删除。[workspace/documents.rs](src/workspace/documents.rs) 统一项目文档和独立文件的版本化读写。前台与 AI 编译共用 [批量保存](src/workspace/documents/save_batch.rs)。前台按顺序保存并在首次失败时停止，AI 编译在任何写入前拒绝已知冲突或删除。Markdown 批注通过文档模块取得草稿快照并在提交时复核，保存成功同时提交共享正文和磁盘版本。数据库和知识库通过文档模块取得仍有对应文件的未保存草稿；删除后的草稿保留给编辑与退出提示，但不进入查询。 |
| Markdown 编辑事务 | 可视编辑器在 [SourceDocument](crates/folio-markdown-editor/src/source.rs) 保存原始 Markdown 和语法范围。命令提交时更新源码与编辑投影，撤销历史共享各版 Rope。窗格在同一轮 GPUI 事件中向工作区发布不可变源码快照。源码视图编辑也发布最新文本。保存、构建和获取草稿不再要求窗格生成 Markdown。详见[源码编辑和验收](docs/MARKDOWN_SOURCE.md)。 |
| 知识画布与反链 | 打开的画布以共享文档缓冲为准，关闭的画布以磁盘上的 `.canvas` 文件为准。文件采用 JSON Canvas 格式，Folio 扩展保存 `parentId`、视图模式、自由视图坐标和文档锚点等状态。SQLite 的 `canvas_links` 与 `markdown_links` 分别从已保存的画布和 Markdown 链接派生，Workspace 在打开项目、保存、重命名/移动、监测到外部改动和删除时同步反链并自动重构 Markdown 引用路径。项目及默认空间使用 `.folio/metadata.sqlite3`，独立文件使用应用数据目录的 `loose-metadata.sqlite3`。 |
| 空间、标签页和设置 | 默认空间 `~/.Folio`、已登记项目和独立文件分别保存导航状态。`projects.json`、`workspace-sessions.json` 与 `preferences.json` 在 Folio 数据目录，默认 `%APPDATA%\folio-gpui`，可通过 `FOLIO_USER_DATA` 指定。打开的面板和文件树可从配置与磁盘重建。 |
| 文件标签与批注 | 标签以 SQLite 数据库为准，项目及默认空间使用 `.folio/metadata.sqlite3`，独立文件使用应用数据目录的 `loose-metadata.sqlite3`。Markdown 批注保存在文件旁的 `.folio/annotations.json`，内联高亮写入正文。PDF 的荧光与批注保存在同目录的 `.folio/pdf-marks.json`，可独立修改和删除。 |
| 视图与属性定义 | `.base` 视图定义以纯文本 JSON 保存于原路径，打开时走 `DocumentBuffer`。项目类型和选项以 `project_property_schemas` 为准。[Workspace](src/workspace/database.rs) 只从已有 `.base` 补入项目表中缺少的定义。 |
| Markdown 属性与草稿 | 属性值来自正文 YAML。打开文档的写入走共享草稿，冲突或删除时拒绝数据库写回。关闭文档按磁盘版本保存。[扫描](src/database/store.rs) 优先读取有效草稿，只把磁盘解析结果写入 `document_properties_cache`。标签操作合并到 Markdown，正文中的 tags 经 [标签同步](src/workspace/tags/actions.rs) 更新 SQLite 分配。 |
| 非 Markdown 属性与路径 | PDF、Canvas 等的属性值由 `document_custom_properties` 维护，项目与独立文件使用各自的元数据库。改名或移动由文档生命周期调用存储事务迁移路径。回收时属性与条目 ID 关联，恢复时迁回目标路径，彻底删除时清理该条目。 |
| 元数据库与知识索引 | [storage](src/storage.rs) 定义项目与独立文件的元数据库位置，表结构由各功能模块维护。[项目索引模块](src/rag/project_index.rs) 将 PDF OCR 提醒的忽略记录保存在项目元数据库。[RagStore](crates/folio-rag/src/store.rs) 定义另一个可重建的 `.folio/rag.sqlite3`，供知识库、AI 查询和回收站共用。 |
| AI 会话 | Pi JSONL 保存对话和会话名称。Folio 的 `ai-tabs.json` 与 `ai-session-metadata.json` 保存标签、置顶和标题来源等应用状态。面板切换只改变交互视图，运行中任务仍由原会话承接。 |
| 构建产物、预览和缓存 | 成功的编译或导出发布 PDF，前台预览跟随成功结果。失败时保留上一份有效预览。PDF 页图、图表光栅图、导出布局和文件树索引可从源内容重建。 |
| 导出产物来源 | [export_provenance.rs](src/export_provenance.rs) 管理项目内的 PDF 和 Markdown 来源指纹。导出方登记生成时的内容，知识库索引读取登记以识别派生副本。PDF 可按指纹识别改名后的副本，Markdown 导出被编辑后可以独立索引。 |

## 常见改动怎么做

### 新增一种文档或编辑能力

1. 从 [files.rs](src/files.rs) 与 [workspace/documents.rs](src/workspace/documents.rs) 检查文件分类、打开方式、标签页及阅读分栏的入口。涉及持久化文本时沿用文档缓冲、版本冲突和文件移动流程。类型创建入口在 [workspace/file_tree.rs](src/workspace/file_tree.rs)。
2. 界面交互放到拥有该面板的模块。若行为属于 Markdown 块模型、输入或通用选择，优先在 vendored 编辑器的已有接口处实现，然后由 Folio 接入。
3. 用正常打开或编辑入口检查作用范围，特别是已打开文档与磁盘外部变化、保存后重新打开，以及适用时的阅读分栏。

文件或目录完成重命名或拖放后，`Workspace::relocate_document_references` 依次调度标签、知识索引、画布、Markdown 引用与文档数据库属性迁移。各模块根据自己的数据契约更新引用。[files.rs](src/files.rs) 定义完整路径分段匹配，Markdown 链接在 Windows 上另保留对手写路径大小写的兼容。

### 修改原生知识画布

1. 将节点、连线、锚点和视图切换规则放在 [canvas/model.rs](src/canvas/model.rs)。树结构以节点的 `parentId` 为准，改挂父节点时同步更新对应的层级边。批量操作先在独立文档快照上执行并检查循环层级，成功后一次提交。
2. [canvas/pane.rs](src/canvas/pane.rs) 管理鼠标交互和选区，[canvas/history.rs](src/canvas/history.rs) 保存画布撤销历史。键盘和菜单删除共用同一个撤销事务入口。手动编辑与 AI 修改通过 Workspace 写回共享草稿，同步标签页和阅读分栏。[canvas/layout.rs](src/canvas/layout.rs) 先测量可见子树的跨度，再据此放置节点。自由视图切入树视图时保存手摆坐标，切回时恢复。
3. 文档跳转和文件移动从 [canvas_links.rs](src/workspace/documents/canvas_links.rs) 接入。修改引用要同时核对打开的草稿、已保存的画布和 [反链索引](src/canvas/index.rs)。项目内文档锚点使用项目相对路径，图片的相对路径以画布所在目录为基准。

### 修改渲染或导出

- **Markdown** 从同一文档布局生成编辑视图与导出绘制操作。影响布局、字体或 Markdown 节点的改动要检查屏幕和 PDF 两条路径。更新公式或 Callout 扩展时，也检查 AI 文本和批注定位的消费者。在 [markdown/pdf.rs](src/markdown/pdf.rs) 修改分页、字形嵌入或绘制操作转换。
- **原生知识画布** 由 [folio-canvas/export.rs](crates/folio-canvas/src/export.rs) 从画布模型生成 SVG，再按目标格式输出 SVG、PNG 或 PDF。画布图片资源预览和整图 PNG 导出分别向 folio-svg 传入 2048 和 4096 的尺寸上限。改动节点可见性或连线几何时，同时检查屏幕绘制、命中检测和导出。
- **图片与 Draw.io** 复用 [folio-svg](crates/folio-svg/src/compat.rs) 的预处理和[应用字体配置](src/svg/mod.rs)，各自保有导出尺寸、选区和错误策略。Draw.io 文件协议在 [drawio/file.rs](src/drawio/file.rs)，当前画布和导出在 [drawio/mod.rs](src/drawio/mod.rs)。`files::is_drawio` 用于视图分类，包含 `.drawio.svg`；直接读写原生 XML 的工具用 `files::is_drawio_xml`，不把原生 XML 写进 SVG 容器。Draw.io 的 AI 工具页面侧逻辑位于 vendored [Draw.io App.js](resources/drawio/js/diagramly/App.js) 的应用初始化和画布生命周期中。
- **维护 vendored 资源** 优先在已有生命周期或 API 边界修复，记录 Rust vendor 补丁到 [vendor/FOLIO-PATCHES.md](vendor/FOLIO-PATCHES.md)。[install-drawio.ps1](scripts/install-drawio.ps1) 会重新解包整个 Draw.io 目录。升级时把 Folio 的本地集成迁到新版源码，再验证离线打开、选区、编辑与导出。

### 新增或修改 AI 工具

1. **确认运行位置。** 独立联网或 Python 工具由 Node 宿主注册并执行。需要活动空间、未保存文档、画布或原生存储时，复用已有 workspace tool 通道，或在确有独立归属时登记一个新通道。
2. **沿现有调用链。** Node 侧在 [host.mjs](resources/pi-host/host.mjs) 注册工具及超时，由现有 bridge 发送 `workspace_tool_request`。Rust RPC 解码，Workspace 按 `channel` 分派到 [workspace/tools/](src/workspace/tools/)，功能模块返回结果后，由 Rust AI 层发送 `workspace_tool_response`。
3. **保持请求归属与错误语义。** 宿主以通道、请求 ID 和所属会话关联回复。Workspace 各通道共用 [活动项目解析](src/workspace/tools/mod.rs)，由各通道处理路径校验与错误映射。后台操作处理 `workspace_tool_cancel`，依赖活动文档版本的写入在提交前复核版本。编译和知识库工具完成时复核活动项目，再更新对应的前台状态。

命令工具在宿主 [command-policy.mjs](resources/pi-host/tools/local/command-policy.mjs) 检查显式文件删除操作，命中时在会话审批前拒绝。完全访问只跳过普通命令和批量移入废纸篓的确认。批量工具通过 [trash 通道](src/workspace/tools/trash.rs) 校验文件树路径和草稿状态，再复用文件树的回收站操作。静态检查无法限制外部程序或动态脚本的全部文件系统行为。
4. **验证两端。** 用针对性宿主测试核对请求、响应和取消，有文档或画布状态的工具同时检查 Rust 入口和相关行为。开发版使用仓库中的资源，打包版使用可执行文件旁的 `pi-host/` 与 `drawio/`。资源改动需要用正确的版本验证。详见 [Pi 宿主扩展开发指南](resources/pi-host/README.md)。

Pi 宿主的通道注册同时用于工具装配、回复分派和会话清理。[tool-result.mjs](resources/pi-host/tools/tool-result.mjs) 定义模型结果与 Pi 会话详情的封装。标签审批凭据放在会话详情中，供 Folio 恢复。

知识画布工具的参数定义在 [canvas-tools.mjs](resources/pi-host/tools/workspace/canvas-tools.mjs)，通过 `canvas` 通道进入 [workspace/tools/canvas.rs](src/workspace/tools/canvas.rs)。修改已有画布前先读取 `revision`，批量编辑和布局均可传入 `expected_revision`。修改打开的画布时，Workspace 在回复前同步更新共享草稿，整批修改进入对应画布窗格的一步撤销。修改关闭的画布时，写入前复核磁盘版本。

## 开发验证

修改 Markdown 编辑器内核时，运行 `pwsh -NoProfile -File ./scripts/verify-markdown-editor.ps1`。性能改动加上 `-Benchmark`，同时检查长文档连续输入期间每次发布的快照。参见[编辑器内核防回归](docs/MARKDOWN_SOURCE.md#编辑器内核防回归)。

涉及启动、后台任务或大对象分配时，参考 [Folio 内存管理经验](MemoryExperience.md) 确定资源归属、回收时机和验证口径。

```powershell
# 桌面编译检查
cargo check --locked --bin folio-gpui-prototype
cargo test --locked --test architecture_boundaries

# 按改动选择对应的行为用例
cargo test --locked -p folio-properties --lib
cargo test --locked --bin folio-gpui-prototype -- markdown::frontmatter:: database::
cargo test --locked -p folio-graph --lib
cargo test --locked --bin folio-gpui-prototype graph::
node --test resources/pi-host/test/graph-tools.test.mjs
cargo test --locked --bin folio-gpui-prototype annotations::tests
cargo test --locked --test fold_callouts
cargo test --locked --bin folio-gpui-prototype appearance_tests
cargo test --locked --bin folio-gpui-prototype char_count_tests
cargo test --locked --bin folio-gpui-prototype workspace::documents::
cargo test --locked --bin folio-gpui-prototype drawio::file::tests
cargo test --locked --bin folio-gpui-prototype canvas
node --test resources/pi-host/test/canvas-tools.test.mjs
node --test resources/pi-host/test/database-tools.test.mjs
node --test resources/pi-host/test/drawio-plugin.test.mjs
```

构建前置条件和打包命令见 [README](README.md#构建与运行)。共享文档保存、批注写回和大纲交互可用 [桌面验收步骤与样例](docs/DOCUMENT_LIFECYCLE_ACCEPTANCE.md) 复验。涉及 WebView、文件选区或 PDF 的改动，自动化通过后用独立的 `FOLIO_USER_DATA` 和临时文件走一次相关桌面入口。安装包或编译缓存属于本地生成产物，源码提交只包含运行所需资源、依赖清单和可复用的验证样例。

## 核心代码维护顺序

以自有应用源码 `src/` 和 `resources/pi-host/` 为治理范围。按可独立验证的行为推进，每阶段迁完所替代实现的调用方，再删除旧入口。修改共享契约和调用方的工作合在同一阶段。契约稳定后，功能模块可以在各自的路径内并行修改。文件格式判断必须经过 `files`，文档保存状态必须经过 `DocumentBuffer::apply_save`，禁止在 Workspace 或功能面板中重新按扩展名或版本字段实现同一规则。

后续修改知识库编排时，应验证索引重建保留 OCR 忽略记录、草稿只参与查询，以及取消旧请求不影响新项目或新任务。索引和 OCR 不应把侧栏或 AI 会话状态带入 `rag`。
