# folio-latex-core 使用指导说明书

`folio-latex-core` 是 Folio 的无头 LaTeX 引擎与编辑智能内核（纯 Rust、Apache-2.0，零 GUI / WebView2 依赖），配合主应用 `src/latex/` 与 `src/workspace/` 提供完整的 LaTeX 论文编写、编译、双向同步与语义导航体验。

这份文档前半部分面向**日常写论文速查**（忘掉快捷键或功能入口时直接翻这里），后半部分面向**模块结构与维护**。

---

## 一、常用快捷键与手势速查表

| 快捷键 / 手势 | 功能 | 生效场景 |
| --- | --- | --- |
| `Ctrl+Enter` | 编译当前 LaTeX 文档（自动识别主文件与引擎） | 全局工作区 |
| `Ctrl+Shift+J` | **正向 SyncTeX**：源码光标行 / 多行选区 → PDF 多行高亮 | `.tex` / `.bib` 编辑器 |
| PDF 页面 **双击左键** | **反向 SyncTeX**：PDF 正文或参考文献 → 跳回 `.tex` / `.bib` 原行 | 右侧编译预览 PDF |
| `Ctrl+Space` | 手动唤起上下文智能补全（输入 `\`、`{`、`,`、`/`、`:` 等也会自动弹出） | `.tex` 编辑器 |
| `Enter` | **智能回车**：未闭合 `\begin{env}` 自动补 `\end{env}`；列表 `\item` 自动续行 / 空项退出 | `.tex` 编辑器（无选区） |
| `Ctrl+B` | 切换 `\textbf{...}`（再次按下剥离光标所在最内层包裹并保留光标位置） | `.tex` 编辑器 |
| `Ctrl+I` | 切换 `\emph{...}`（再次按下剥离包裹并保留光标位置） | `.tex` 编辑器 |
| `Ctrl+Shift+M` | 切换行内公式 `$...$`（再次按下剥离包裹并保留光标位置） | `.tex` 编辑器 |
| `F12` 或 `Ctrl+左键单击` | **跳转定义**：跳至 `.bib` 文献、`\label` 定义、`\input` 子文件、插图或自定义宏 | `.tex` 编辑器 |
| `Shift+F12` | **查找所有引用**：底部展开全项目 `定义` / `引用` 列表，点击跳转 | 光标在 `\label` / `\ref` / `\cite` 键上 |
| `F2` | **跨文件安全重命名**：原子更新全项目 `.tex` 与 `.bib` 中所有定义与引用 | 光标在 `\label` / `\ref` / `\cite` 键上 |
| **`Ctrl` + 鼠标悬停** | **轻量预览**：悬停在公式上看原生渲染（自动展开自定义宏）；悬停在 `\includegraphics` 或带图 `\ref` 上看图片/PDF 缩略图 | `.tex` 编辑器 |
| 公式源码区 **双击左键** | 打开居中**公式编辑器弹窗**（半透明背景，继承当前编辑器字体与字号，`Ctrl+Enter` 回写，`Esc` 取消） | `.tex` 公式内部 |
| 标签栏最左侧树形图标 | 开关左侧**文档结构抽屉**（可折叠大纲树含 `P1` 页码 + 图表浏览与一键插 `\ref{}`） | 打开任意 `.tex` 文件时 |

---

## 二、核心功能使用指南

### 1. 编译、多文件项目与构建选项

- **自动识别主文件**：即使当前正在编辑子文件（如 `sections/method.tex`），按 `Ctrl+Enter` 也会按以下优先级自动找到主文件编译：
  1. 子文件顶部的魔法注释 `% !TEX root = ../main.tex`
  2. 项目下拉菜单里手动指定的主文件
  3. 自动扫描项目内含 `\documentclass` 的根 `.tex`
- **按文档记忆引擎与魔法注释**：
  - 点击顶部标题栏编译按钮旁的设置图标，可切换 `XeLaTeX` / `pdfLaTeX` / `LuaLaTeX`（自动按主文件记忆）。
  - 也支持在 `.tex` 文件头部写 `% !TEX program = xelatex`（或 `pdflatex` / `lualatex`）。
- **`-shell-escape`（`minted` / TikZ 外部化）**：
  - 在编译设置下拉菜单中勾选 **启用 `-shell-escape` (minted/TikZ)**（按项目持久化记忆，默认关闭更安全）。
- **清理缓存并重编**：
  - 遇到交叉引用错乱、旧 `.aux` 残留报错时，在编译设置下拉菜单点击 **清理缓存并重新编译**。
- **查看上次编译详情**：
  - 编译成功后标题栏不常驻文字；将鼠标悬停在顶部 **编译** 按钮上，Tooltip 会显示耗时、页数、识别到的顶会模板（如 NeurIPS / ICML / CVPR）与当前引擎。
- **PDF 原地热刷新**：
  - 重编成功后右侧 PDF 预览原地更新，保持当前缩放比例与阅读滚动位置，不黑屏。

### 2. 结构化诊断面板与日志

- 编译出错时右侧自动滑出日志抽屉（也可点击顶部日志图标手动开关），顶部提供 **诊断 (N)** 与 **原始日志** 两个页签。
- **点击报错卡片跳行**：点击任意诊断卡片直接打开对应 `.tex` / `.bib` 文件并闪烁定位到出错行，同时编辑器行内会同步显示波浪线。
- **常见错误一键修复**：
  - `xeCJK` / `fontspec` / 中文文档误用 `pdfLaTeX`，或 `\pdfoutput` 等 pdfTeX 专用原语误用 `XeLaTeX` → 卡片下方自动出现 **切换至 `<推荐引擎>` 并重编** 按钮。
  - `minted` 等缺少 `-shell-escape` → 卡片下方自动出现 **启用 `-shell-escape` 并重编** 按钮。
- **单图标智能复制**：
  - 右上角仅保留 1 个复制图标：在 **诊断** 页签点击会复制带出错文件 `±3` 行源码的结构化上下文（方便直接粘贴给终端里的 Codex / Claude Code 排查）；在 **原始日志** 页签点击则复制完整原始日志。

### 3. 双向 SyncTeX 联动

- **正向同步（源码 → PDF）**：
  - 按 `Ctrl+Shift+J` 或点击右侧 PDF 预览顶栏的圆点准星图标。
  - 若单行 `.tex` 源码在 PDF 中折成了多行，会一次性高亮**全部折行**。
  - 若在编辑器里**框选了多行源码**再按 `Ctrl+Shift+J`，会汇总高亮整块选区对应的所有 PDF 视觉行。
- **反向同步（PDF → 源码）**：
  - 在右侧 PDF 预览页面正文任意处**双击左键**，自动打开对应子 `.tex` 文件并高亮对应行。
  - 在 PDF 末尾**参考文献条目**处双击，会自动穿透 `.bbl` 跳转回项目 `.bib` 文件的原始条目行。

### 4. 上下文智能补全（正体无斜体、0ms 响应）

输入 `\`、`{`、`,`、`/`、`:` 或字母自动触发，随时可按 `Ctrl+Space` 手动呼出；保存 `.tex` 或 `.bib` 后索引自动刷新：

- `\cite{` / `\citep{` / `\citet{` → `.bib` 文献（支持按 key、标题、作者过滤及逗号分隔多文献；右侧说明卡展示标题、作者、年份、会议与来源）。
- `\ref{` / `\cref{` / `\eqref{` → 全项目 `\label`（编译后附带 `.aux` 编号与页码及原行上下文）。
- `\` → 优先列出前导区 `\newcommand` / `\DeclareMathOperator` 自定义宏，其次列出常用学术命令（含 `booktabs` 三线表、数学字体等）。
- `\begin{` / `\end{` → 常见论文环境（`figure`/`figure*`/`table*`/`equation`/`align`/`algorithm`/`minted`/`theorem`/`proof` 等）。
- `\input{` / `\include{` → 项目内 `.tex` 文件（自动去除 `.tex` 后缀）。
- `\includegraphics{` → 项目内图片/矢量 PDF（自动剥离 `\graphicspath` 前缀）。
- **可选 TexLab 增强**：若系统 `PATH` 已安装 `texlab`，自动后台融合其补全、悬停与跳转；未安装时完全由纯 Rust 内核同步驱动，零报错、零延迟。

### 5. 智能回车、行内格式与代码折叠

- **智能回车（无选区按 `Enter`）**：
  - `\begin{env}|`（后文尚无配对 `\end{env}`）→ 自动补全缩进体与 `\end{env}`，光标落在中间行；若已闭合则不重复生成。
  - 在 `itemize` / `enumerate` / `description` 内，非空 `\item ...|` 后回车 → 自动续写下一行同缩进 `\item `；空 `\item |` 再回车 → 自动清除空 `\item` 退出列表续写。
- **行内格式切换（`Ctrl+B` / `Ctrl+I` / `Ctrl+Shift+M`）**：
  - 选中文本时：包裹为 `\textbf{...}` / `\emph{...}` / `$...$`。
  - 无选区且不在包裹内：插入空包裹并将光标放在中间。
  - 无选区且光标位于同类包裹内（如 `\textbf{ab|c}`）：再次按下剥离最内层包裹，保留正文与光标位置（`ab|c`）。
- **代码折叠**：导言区、章节（`\section`..`\paragraph`）、`\begin{...}...\end{...}` 环境及连续 `≥3` 行注释块自动生成左侧折叠箭头。

### 6. 悬停信息、跨文件导航与重构

- **悬停信息卡片**：鼠标普通悬停在 `\cite{...}`、`\ref{...}`、`\input{...}`、`\includegraphics{...}` 或自定义宏上查看中文详情。
- **跳转定义（`F12` / `Ctrl+单击`）**：跨文件跳转到 `.bib`、`\label`、子 `.tex`、插图文件或宏定义行。
- **查找所有引用（`Shift+F12`）**：在 `\label` / `\ref` / `\cite` 键上触发，底部抽屉列出全项目所有 `定义` 与 `引用`。
- **跨文件安全重命名（`F2`）**：在 `\label` / `\ref` / `\cite` 键上触发，右上角输入新名称回车，一次性原子修改所有 `.tex` 与 `.bib` 文件（包括已打开缓冲与磁盘上的未打开文件）。

### 7. 公式与图片预览、公式弹窗编辑

- **平时零打扰**：普通键盘移动光标或普通鼠标划过公式/图片不会弹出任何卡片。
- **`Ctrl` + 悬停预览公式**：按住 `Ctrl` 悬停在任意数学公式（`$...$`、`$$...$$`、`\[...\]`、`equation`、`align` 等）上，紧凑轻量卡片会在公式正上方（或正下方）原生渲染结果，并自动展开项目前导区的 `\newcommand` / `\DeclareMathOperator` 宏；松开 `Ctrl` 立即收起。
- **`Ctrl` + 悬停预览缩略图**：按住 `Ctrl` 悬停在 `\includegraphics{...}` 或带图表的 `\ref{fig:...}` 上，直接预览图片缩略图（支持 PNG / JPG / WEBP / SVG 及 PDF 矢量图第 1 页）。
- **双击进入公式编辑器**：在 `.tex` 任意公式区域内**双击左键**，弹出与 Markdown 一致的居中公式编辑弹窗（半透明背景、继承当前编辑器字体字号、实时宏展开预览）；按 `Ctrl+Enter` 或点击 **应用** 精确回写并保留原定界符，按 `Esc` 取消。

### 8. 左侧文档结构抽屉（大纲 + 图表）

- 打开 `.tex` 文件后，点击标签栏最左侧树形图标展开左侧抽屉（可拖拽右边缘调宽）。
- **大纲**：按阅读顺序穿透 `\input` / `\include` 构建可折叠层级树，支持平滑展开/收起动效，右侧显示 SyncTeX 解析页码（如 `P1`），点击跨文件跳转。
- **图表**：集中列出全论文带 `\label` 的 Figure / Table / Algorithm 及其编译编号与标题；点击行跳转定义，悬停行右侧浮现 `+` 图标可一键在光标处插入 `\ref{...}`。

---

## 三、Crate 结构与开发维护

```text
crates/folio-latex-core/
├── Cargo.toml
├── LICENSE-APACHE
├── NOTICE
├── README.md
└── src/
    ├── lib.rs              # 核心类型（LatexEngine / Diagnostic / BuildRequest / UiLang）
    ├── tex_env.rs          # TeX Live / MiKTeX / TinyTeX 发现与 Windows 无黑框命令构造
    ├── root.rs             # % !TEX root / program 解析与多文件根文档探测
    ├── stall.rs            # 编译卡死看门狗（防死循环与静默交互阻塞）
    ├── diagnostics.rs      # TeX / BibTeX / Biber 结构化诊断、引擎错配识别与中文化
    ├── build.rs            # latexmk 编译管线、进程树终止与缓存清理
    ├── synctex.rs          # 双向 SyncTeX（多行合并、多行选区、.bbl→.bib、minted 回退）
    ├── synctex_records.rs  # 纯 Rust SyncTeX 解析器与缩放盒修正
    ├── index.rs            # 纯 Rust 项目语义索引（大纲、\label、宏、\graphicspath、.bib、.aux）
    ├── completion.rs       # 6 类上下文补全引擎（中英双语）
    ├── navigation.rs       # 符号识别、F12 跳转、悬停卡片、Shift+F12 引用、F2 安全重命名
    ├── editing.rs          # 代码折叠、公式提取、项目宏展开、智能回车、行内格式切换
    └── texlab.rs           # 可选 TexLab stdio JSON-RPC 客户端池（OnceLock 缓存可用性）
```

### 运行内核单测

```powershell
cargo test --manifest-path crates/folio-latex-core/Cargo.toml --target-dir target
```

> 根项目为单包 Cargo 布局，运行上述命令后若生成了临时 `crates/folio-latex-core/Cargo.lock`，可顺手删除保持目录整洁。

### 许可与归属

本 crate 遵循 **Apache-2.0** 协议（见 [LICENSE-APACHE](LICENSE-APACHE) 与 [NOTICE](NOTICE)），部分无头编译、诊断与 SyncTeX 思路改编自 [Lattice](https://github.com/lattice-writer/lattice) 的 `src-tauri/lattice-core`（Apache-2.0）。
