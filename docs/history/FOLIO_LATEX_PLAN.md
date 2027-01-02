# Folio LaTeX 演进计划与进度文档

> 本文件作为跨会话的唯一进度追踪与架构契约。每次完成子阶段、提交代码或准备测试版验收后，在此同步更新状态、提交哈希与下一步入口。

- **工作分支**：`feat/folio-latex`（从 `main` 切出，验收通过后合入 `main`）
- **方案路线**：**方案 A** —— 从 `lattice-writer/lattice` 的 **Apache-2.0** 后端 `src-tauri/lattice-core` 裁剪抽离纯 Rust LaTeX 内核，构建独立无头库 `crates/folio-latex-core`（零 GPL-3.0、零 WebView2、零 PDFium、零 AI 工具耦合），上层交互与视图沿用 Folio 自有的 `gpui-kit` / `folio-ui` / `folio-pdf-viewer` / `latex-rust` 原生渲染体系。
- **目标画像**：面向计算机专业（CS）科研写作与论文排版（顶会/顶刊严苛页数控制、多文件工程 + Git、密集实验表格与架构图、arXiv 预印本转正式会议引用、代码/伪代码 `minted`、arXiv 打包与 `latexdiff` 返修）。
- **明确不纳入**：`chemnum`、600 dpi TIFF 期刊单图、`.tex` Visual 富文本岛、Overleaf 实时同步、`rtex`（仅 macOS）、独立 Papers 全文库/Tantivy、专属 LaTeX Pi AI 工具（终端 Codex/Claude Code + 报错卡一键复制诊断上下文即可）。

---

## 架构边界与 Crate 归属

```mermaid
flowchart LR
    Core["crates/folio-latex-core (Apache-2.0, 无窗口)"]
    PdfViewer["crates/folio-pdf-viewer (SyncTeX 高亮与反查坐标)"]
    Build["src/build/ (Folio 编译适配)"]
    PdfPane["src/pdf/pane.rs (PDF 窗格与 SyncTeX 事件)"]
    Workspace["src/workspace/ (构建面板、诊断卡片、SyncTeX 调度)"]
    LatexPane["crates/folio-latex (Phase 1B+: 源码编辑增强、大纲、原生公式预览)"]

    Workspace --> Build
    Workspace --> PdfPane
    Workspace --> LatexPane
    Build --> Core
    LatexPane --> Core
    PdfPane --> PdfViewer
```

- `crates/folio-latex-core`：**无 GPUI / 无 `Workspace` 依赖**，只做纯 Rust 领域能力（编译执行、日志结构化解析、SyncTeX、项目语义索引、TexLab LSP、BibTeX 审计、arXiv 打包、`latexdiff`、TeX Doctor），通过显式参数与结果类型向 Folio 暴露契约，满足 [tests/architecture_boundaries.rs](../../tests/architecture_boundaries.rs)。
- **协议合规**：源自 `lattice-writer/lattice`（Apache-2.0）改编的模块，在 `crates/folio-latex-core/LICENSE-APACHE`、`crates/folio-latex-core/NOTICE` 与 `resources/licenses/` 保留完整归属与修改说明。

---

## 阶段总览与实时进度

### Phase 1A：核心编译引擎 + 结构化诊断 + 双向 SyncTeX + 项目索引（首个可体验闭环）

| 序号 | 任务 | 状态 | 说明 / 提交 |
| --- | --- | --- | --- |
| 1A.1 | 建立分支 `feat/folio-latex`、归档 Apache-2.0 声明与本进度文档 | 已完成 | `989a24bc` |
| 1A.2 | `crates/folio-latex-core` 基础骨架：编译引擎、根文档探测、`-shell-escape` 按项目可控、隐藏 aux 目录、卡死检测、进程树清理、TeX 工具探测 | 已完成 | `989a24bc` |
| 1A.3 | `crates/folio-latex-core` 结构化日志诊断引擎：解析 TeX / BibTeX / Biber 日志，人话解释、引擎错配（`xeCJK`/`fontspec`）自动纠偏、CJK 丢字与缺包提示、一键复制诊断上下文文本 | 已完成 | `989a24bc`（11 项单测通过） |
| 1A.4 | `crates/folio-latex-core` 双向 SyncTeX（含 `.bbl -> .bib`、`minted` 源码重定向、段落空行落点修正）与纯 Rust 项目语义索引（`\label` / `.bib` / `\input` / `\graphicspath` / 自定义宏 / `.aux` 编译编号与页码） | 已完成 | `989a24bc`（11 项单测通过） |
| 1A.5 | Folio 编译面板与模型接入：`Project` 增加按项目 `shell_escape` / 按主文件记忆引擎；构建日志区升级为「诊断卡片 + 原始日志」双视图（点击跳源码行、一键复制诊断上下文、引擎错配一键切换重试） | 已完成 | `06e9698f`（`cargo check` / `architecture_boundaries` / `build::` / 真机 TeX Live 冒烟全过） |
| 1A.6 | `folio-pdf-viewer` + `PdfPane` + `Workspace` 双向 SyncTeX 闭环与原地热更新 PDF（保留滚动与缩放）：源码 `Ctrl+Shift+J` / 预览栏 `SyncTeX` 按钮正向跳 PDF 高亮；PDF 双击反向跳源码并闪烁高亮行 | 已完成 | `06e9698f` |
| 1A.7 | Phase 1A 回归验证 + 快速构建测试版 + 准备 CS 样例工程与验收说明 | 已完成 | 验收包：`runtime/folio-latex-phase1a-acceptance/`（待用户体验确认） |

### Phase 1B：专业 LaTeX 源码编辑体验 + TexLab LSP + 原生公式预览

| 序号 | 任务 | 状态 | 说明 / 提交 |
| --- | --- | --- | --- |
| 1B.1 | `crates/folio-latex-core` 接入 `TexLab` LSP 进程池（诊断、补全、悬停、跳转）及纯 Rust 补全/跳转/重命名/编辑引擎 | 已完成 | `72885c5b`（16 项单测全过） |
| 1B.2 | 复用 `gpui-kit` 原生 `EditorState` 扩展点（`Lsp` 补全/悬停/定义跳转、`DiagnosticSet` 行内波浪线、`.folding(true)` 折叠），零改动外部 fork | 已完成 | `src/latex/lsp.rs` |
| 1B.3 | 独立 `src/latex/` 模块接入上下文补全（`\cite`/`\ref`/`\cref`/`\input`/`\includegraphics`/宏/环境/命令）、F12/`Ctrl+单击` 跳转、Shift+F12 查找所有引用、F2 跨文件重命名 | 已完成 | 通过 `architecture_boundaries` 边界检查 |
| 1B.4 | LaTeX 快捷编辑（`\begin{…}` 回车自动补 `\end{…}`、`\item` 续行与退出、`Ctrl+B` `\textbf`、`Ctrl+I` `\emph`、`Ctrl+Shift+M` `$…$`）与左侧统一导航面板（穿透 `\input` 大纲含 SyncTeX 页码 + 图表 Floats 一键插 `\ref{}`） | 已完成 | 严格遵循 `docs/development/guidelines/FrontExperience.md` 左侧 `26×26` 大纲槽位 |
| 1B.5 | 基于 `latex-rust`（[src/math/mod.rs](../../src/math/mod.rs)）的光标原生公式实时预览（自动展开项目自定义数学宏、Last-Good 淡化防闪烁）与 `\cite`/`\ref`/宏悬停 Markdown 卡片 | 已完成 | 零 WebView2 |
| 1B.6 | Phase 1B 验证、测试版构建与体验验收 | 已完成 | 验收包：`runtime/folio-latex-phase1b-acceptance/`（提交 `9cca3307`） |
| 1B.7 | Phase 1A + 1B 体验打磨：标题栏状态移入 Tooltip、日志抽屉 36px 顶栏对齐 + 单复制图标 + 滑块指示器、SyncTeX 纯图标 + 多行/选区高亮修复、左侧导航抽屉对齐 PDF 动效与可折叠树、公式悬浮预览（Folio popover 规范）+ 双击进入 Markdown 同款编辑 Modal、补全 0ms 同步 + `Ctrl+Space` + 去斜体 + 全量中文化 | 已完成 | 验收包：`runtime/folio-latex-phase1b-r2-acceptance/` |

### Phase 2：CS 学术效率倍增器（已重启 2.5）

> **2027-01-01 更新**：论文返修需要直接比较两版稿件，恢复 2.5 的旧主文件与本地历史对比。其余增强项继续暂缓。

> **决策说明（2026-12-26）**：Phase 2 全部增强能力（CSV→`booktabs` 表格、Draw.io 拖入插图、纯 Rust 引用核验 `citation_audit`、arXiv 体检打包、`latexdiff` 版本对比、Windows TeX Doctor / `texcount` / `latexindent`）**当前统一暂缓、不予实施**。
>
> **理由**：目前实际写作流程中尚未发现这些方向的明确高频痛点；为避免功能膨胀、维护成本上升与界面复杂度增加，遵循极简原则保持 Phase 1A + 1B 的精干闭环，待后续真实使用中出现刚性痛点后再按需逐项重启。

| 序号 | 任务 | 状态 | 说明 / 暂缓原因 |
| --- | --- | --- | --- |
| 2.1 | 实验数据（CSV/TSV）→ `booktabs` 受管 LaTeX 表格生成器（支持小数位/对齐/再次编辑） | 暂缓不做 | 尚未发现明确痛点，不增加复杂度 |
| 2.2 | 离线 Draw.io → LaTeX 一键插图（拖入 `.drawio` 导出伴生 PDF + 插 `figure`）与剪贴板图片落盘插图 | 暂缓不做 | 尚未发现明确痛点，不增加复杂度 |
| 2.3 | `.bib` 增强与纯 Rust 引用核验（`citation_audit`：arXiv 预印本升级正式会议版、字段 diff 一键修复、DOI/arXiv 快速追加） | 已接入 `.bib` 写入、快速追加与 `\cite` 联动 | 学术库引用弹窗直写 `.bib`、DOI/arXiv 快速追加弹窗、`\cite` 本地学术库悬停提示与分栏开 PDF 已在 `feat/latex-scholar-bib` 落地；整库 `citation_audit` diff 核验继续按需延后 |
| 2.4 | arXiv 一键体检与打包 ZIP（`.fls` 收集、路径大小写敏感检查、`.bbl` 检查、去注释/合并 `\input`、双盲匿名检查、隔离干净编译验证） | 暂缓不做 | 尚未发现明确痛点，不增加复杂度 |
| 2.5 | `latexdiff` 版本对比 PDF | 已接入旧主文件和 Folio 历史 | 旧版 → 当前稿，红删蓝增。Git 提交选择继续暂缓 |
| 2.6 | Windows 专项 TeX Doctor（TeX Live / MiKTeX / Perl / 自动装包检测）+ `texcount` / `latexindent` | 暂缓不做 | 尚未发现明确痛点，不增加复杂度 |
| 2.7 | Phase 1A + 1B 专人验收与合入 `main` | 待验收 | 验收标准见 [LaTeX 验收手册](../development/acceptance/FOLIO_LATEX_ACCEPTANCE_SPEC.md) |

---

## 会话交接日志

- **2026-12-26（Phase 1A 闭环完成）**：
  - 确认方案 A 与 CS 专业导向裁剪清单，切出分支 `feat/folio-latex`。
  - 提交 `989a24bc`：`crates/folio-latex-core` 无头内核（Apache-2.0，编译引擎、根文档探测、卡死看门狗、结构化 TeX/BibTeX/Biber 诊断与剪贴板上下文、双向 SyncTeX、纯 Rust 项目语义索引）+ 11 项单元测试全部通过。
  - 提交 `06e9698f`：接入 Folio 编译管线、按项目 `shell_escape` 与按文档引擎记忆、Folio 风格「诊断卡片 + 原始日志」面板、`folio-pdf-viewer` 双向 SyncTeX 与原地热更新 PDF（保留滚动与缩放）。已通过 `cargo check`、`architecture_boundaries`、`build::` 单测及本机 TeX Live 2024 真机编译冒烟测试。
  - 已构建 `fast-release` 验收包 `runtime/folio-latex-phase1a-acceptance/`（附 CS 多文件论文样例 `sample-cs-paper/` 与 `ACCEPTANCE.txt`），待用户体验反馈后进入 **Phase 1B**（TexLab LSP + 项目级补全/跳转/重命名 + 左侧穿透 `\input` 大纲 + 基于 `latex-rust` 的原生公式预览）。
- **2026-12-26（Phase 1B 闭环完成）**：
  - 提交 `72885c5b`：`crates/folio-latex-core` 新增 `texlab.rs`（可选 TexLab LSP 进程池）、`completion.rs`（上下文补全引擎）、`navigation.rs`（F12 跳转、悬停卡片、Shift+F12 引用搜索、F2 跨文件安全重命名）、`editing.rs`（代码折叠、光标公式提取、自定义数学宏展开、智能回车与格式切换），16 项单测全过。
  - 提交 `9cca3307`：新增独立 `src/latex/` 模块（通过 `architecture_boundaries` 边界守护），直接复用 `gpui-kit` 原生 `EditorState` LSP/折叠/行内诊断能力，落地左侧「大纲 / 图表 Floats」统一导航面板、基于 `latex-rust` 的宏展开原生公式实时预览、Shift+F12 底部引用抽屉、F2 跨文件重命名浮条与快捷编辑。
  - 已构建 `fast-release` 验收包 `runtime/folio-latex-phase1b-acceptance/`（附含自定义宏/图/表的 CS 论文样例与 `ACCEPTANCE.txt`）。
- **2026-12-26（Phase 1A + 1B 体验打磨 R2 完成）**：
  - 按用户逐项验收反馈完成全面 UI/交互打磨与 Bug 修复：标题栏成功态不再常驻文字（详情进 Tooltip）、日志抽屉严格 36px 对齐 + 单复制图标（带对勾反馈）+ 滑块指示器、SyncTeX 纯图标 + 修复多行折行与多行选区高亮、左侧 LaTeX 导航抽屉完整对齐 PDF 左侧栏动效/拖拽调宽/共享滑块/可折叠大纲树、公式交互重构为「正常滑动光标零打扰 + 鼠标悬浮 Folio 规范预览 + 双击进入 Markdown 同款公式编辑 Modal」、补全缓存 `TexlabPool::available()` 消除丢包 + 绑定 `Ctrl+Space` + 保存刷新索引 + 全量中文化并彻底去除补全与悬停中的斜体。
  - 已构建最新 `fast-release` 验收包 `runtime/folio-latex-phase1b-r2-acceptance/`。
- **2026-12-26（Phase 1A + 1B 体验收口 R3 + 明确暂缓 Phase 2）**：
  - 修复公式编辑 Modal 外层缺少 `.absolute().inset_0()` 导致的背景不透明遮挡问题，恢复与 Markdown 一致的半透明背景；
  - 将悬浮预览移至 Workspace 根窗口坐标系，修复左栏/大纲关闭时坐标与不显示问题，并改为 **`Ctrl` + 悬停** 触发、轻量薄边框紧凑卡片、去除「双击公式编辑」文字、智能定位在公式正上方或正下方；
  - 新增 **`Ctrl` + 悬停** 图片/矢量 PDF 缩略图预览（支持 `\includegraphics{...}` 与带图的 `\ref{fig:...}`，涵盖 PNG/JPG/WEBP/SVG/PDF 首页）；
  - 左侧大纲折叠升级为与 Markdown 完全一致的 `sample_disclosure` + `fold_chevron` + `disclosure_body` 动效，页码降噪为 `P1`；
  - 修复编译预览（含空态）与编译日志面板内容矩形溢出外层 `canvas_card` 圆角的历史视觉问题；
  - 明确 **Phase 2 增强内容全部暂缓不做**（当前尚未发现明确痛点，不增加复杂度），并新增专人验收标准文档 [LaTeX 验收手册](../development/acceptance/FOLIO_LATEX_ACCEPTANCE_SPEC.md)。
  - 已构建最新 `fast-release` 验收包 `runtime/folio-latex-phase1b-r3-acceptance/`（附带可编译且支持缩略图预览的 `figures/arch.png` 样例与 `ACCEPTANCE.md`）。

- **Phase 1A / 1B 核心库审查**（`fix/latex-core-audit`，`b1262f5b`）
  - 统一多文件路径解析和 BibTeX 条目识别，读取主 aux 引用的子 aux。查找引用和 F2 共用扫描规则，重命名按同一份文件内容计算范围并生成结果，读失败或目标定义冲突时拒绝整批计划。
  - 修复长环境重复补全、公式源码范围和宏展开问题。SyncTeX 多行查询复用映射和页内校正，超过 41 行的 TeX 选区可直接扫描映射，仍以首个匹配页为准。
  - 25 项定向测试通过。本机 TeX Live 2024 和 TexLab 实测覆盖多文件编译、章节编号与页码、双向定位、跨 52 行选区、子文件错误行和语言服务补全。
  - 与 `59a5ae6d` 对比，Release 下 1 万条文献、每组 51 次，空查询、key 前缀、作者匹配的中位耗时分别从 11.40 / 11.54 / 13.03 ms 降至 0.44 / 0.45 / 1.81 ms。三组前 60 项完全一致。仅测内核调用。
  - 后续验收需单独检查桌面交互。N4 的写回由 `src/workspace/latex.rs` 逐文件执行，中途失败时尚无跨文件回滚，本次核心库验证不覆盖这一承诺。
