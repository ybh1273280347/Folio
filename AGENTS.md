# Folio 项目开发约定

## 动手前

1. **先读 [ARCHITECTURE.md](ARCHITECTURE.md)。** 新增、修改或移除功能时，从现有入口追到负责该行为、状态或持久化数据的模块。
2. **先确认改动归属。** 明确哪些已有子模块需要改，新增能力由谁拥有，以及调用方向。只有职责独立、现有模块没有合适归属时才新增子模块。顶层共享组件应有明确的跨模块调用方。
3. **沿现有边界接入。** Workspace 负责上下文和协调，功能规则留在对应模块。修改 vendored 或随仓库维护的上游代码时，优先使用可直接实现需求的生命周期或 API 边界。
4. **涉及界面、组件或交互实现时，先读 [docs/development/guidelines/UI_UX_DESIGN.md](docs/development/guidelines/UI_UX_DESIGN.md) 与 [docs/development/guidelines/FrontExperience.md](docs/development/guidelines/FrontExperience.md)。** 遵循其中的视觉克制、图标交互、布局、动效和性能约定。
5. **排查隐蔽故障或修改高风险边界时，先读 [docs/bugs/](docs/bugs/README.md)。** 复盘后将具有普遍警示意义的隐蔽 Bug 按模块补充进对应文档。

## 交付

- 按架构文档中的开发路径确认正常入口和主要调用方。保留现有文件格式、错误语义和可见行为，需求明确变更的部分除外。
- 运行与改动范围对应的编译检查或行为验证。实际未验证的运行路径在交付时说明。
- Windows 日常功能和端到端验收默认用快速构建。执行 `pwsh -NoProfile -File .\scripts\fast-release.ps1`，从 `target\fast-release\` 取 `folio-gpui-prototype.exe` 和同目录的 `WebView2Loader.dll` 制作验收包。直接运行 `cargo build --profile fast-release` 会漏掉脚本传给主程序的 ThinLTO 和 LLD 参数。
- 日常本机更新桌面版使用 `scripts/update-local.ps1`（`本机编译并更新桌面.cmd`，通过目录联接复用 `pi-host` 与 `resources/drawio`）。正式对外发布、验证独立发行包、测量正式版性能或用户明确要求 Release 时，使用 `cargo build --release`，打包沿用 `scripts/package.ps1`（`编译并打包发布版.cmd`）。不要用快速构建产物替换正式版。
- 需要端到端验证或涉及 GUI 交互验收的改动，必须主动构建可运行的验收包并帮用户直接启动（不要等用户提醒），随包提供预设的验收文本，写明启动方式、操作步骤和预期结果。验收需要输入材料时，一并准备可直接使用的样例。
- 端到端验收产物（测试版可执行文件、验收说明、样例、启动脚本等）统一放进 `dist/acceptance/<topic>-<YYYYMMDD>/`，验收用独立数据目录统一放进 `runtime/qa-<topic>/`；禁止将验收包或临时测试文件散落在 `dist/`、`dist/releases/` 或 `target/` 根目录，以便 `scripts/clean-build.ps1`（`清理构建产物.cmd`）按统一规范清理且不误伤编译与测试缓存。

## 分支与合并

- 开始任务前检查当前工作目录的 Git 状态。发现未提交修改时，先列出涉及的文件，请用户决定如何处理，得到明确答复后再动手。
- 只有用户明确指示新建 Git worktree 时才允许创建。需要分支时，默认在当前工作目录创建或切换分支。
- 需求明确、范围小且可通过定向检查完成验证的改动，直接在 `main` 上完成。
- 范围较大、实现方案或影响范围尚不确定的改动，从最新的 `main` 新建分支，按可独立验证的阶段推进。同一阶段可以有多笔职责清楚的提交。
- 每个阶段完成改动和对应验证后，直接提交本阶段的改动，无需等待用户另行确认或提醒。
- 每次提交结束后必须保持工作区完全干净（`git status --short` 为空），不得残留测试或构建产生的临时未跟踪文件（如独立子 crate 的 `Cargo.lock` 等）。
- 提交信息统一使用 `<英文前缀>(英文scope): <中文说明>`（无独立模块时可省略 scope，如 `feat(trash): ...`、`fix(canvas): ...`、`refactor(trash): ...`、`docs: ...`、`merge(trash): ...`）。
- 需要端到端验收的改动在分支上完成，测试版验收通过后才能合入 `main`。其他分支改动完成对应验证后即可合并。合并保留提交历史，下一阶段从更新后的 `main` 开始。
