# Pi 工具原生化交接

> [!NOTE]
> **已完成并合入 `main`**（`7318f36a`，已与 `perf/pi-startup` `4a3ddef4` 完成整合）。最终对比数据与交接结论见 [Pi 工具原生化报告](../benchmarks/audits/2026-12-30-pi-native-tools/REPORT.md)，以下为历史交接记录。

**分支** `feat/pi-native-tools` · **代码基线** `9ca813e5` · [首轮报告与原始数据](../benchmarks/audits/2026-12-29-pi-host-audit/PI_HOST_PERF_AUDIT.md) · [并行任务](PI_STARTUP_HANDOFF.md)

## 会话 B · 工具原生化

在 Codex 中打开独立工作目录 `D:\projects\my_projects\Latex\gpui-prototype-native-tools`，使用已检出的 `feat/pi-native-tools`。会话 A 使用同级的 `gpui-prototype`。两个目录共用 Git 仓库，各自保留分支、暂存区和未提交文件。

在当前会话的 pwsh 中确认入口。若目录或分支不符，先定位正确的工作目录，不要在主工作目录切换到工具分支。

```pwsh
Set-Location -LiteralPath 'D:\projects\my_projects\Latex\gpui-prototype-native-tools'
git worktree list
git status -sb -uall
git merge-base --is-ancestor 9ca813e5 HEAD
if ($LASTEXITCODE -ne 0 -or (git branch --show-current) -ne 'feat/pi-native-tools') { throw '请核对会话 B 的目录、分支和基线' }
```

## 给接手会话的任务

保留 Pi 的 Agent Loop、工具注册、模型协议和扩展生态。把适合本地执行的文件与网络能力迁入 Folio Rust 进程。允许保留确实依赖 Node、Python 或浏览器的专用能力。首个交付是同一份输入在现有 Node、Rust 引擎及完整 Pi 往返路径上的可比结果，先用只读 batch_search 走通。每阶段独立提交，保留行为证据。用户本轮无需测试包，未授权合并下一阶段或推送。

发现未提交文件先列出并按项目约定询问。读 [架构](../../ARCHITECTURE.md)、[AI 故障记录](../bugs/ai.md)、[宿主指南](../../pi-host/README.md)。涉及面板交互时先读 [前端经验](../development/guidelines/FrontExperience.md)。

## 先建立测量与契约基线

|当前指标|首轮中位数|原有口径|
|---|---:|---|
|batch_search|89.34 ms|2,000 个文件，6 条同根 mtime glob|
|apply_edits|153.87 ms|每批实际修改 25 个文件并验证最终内容|
|静态 HTML / PDF|584.48 / 432.54 ms|Python 冷进程、本机回环服务、产物校验|
|60 KB 写入参数|61,401 B，3 个事件|仅工具调用预览流量，不含以后新增的 Rust 请求及响应|

```pwsh
node scripts/pi-host-stream-benchmark.mjs --audit
node --test --test-force-exit pi-host/test/batch-tools.test.mjs
node --test --test-force-exit pi-host/test/host.test.mjs
```

[综合脚本](../../scripts/pi-host-stream-benchmark.mjs) 的搜索和编辑直接 import Node 实现。先保留可复现的原版基线，迁移时同步更新脚本和测试调用方。用 `FOLIO_BENCH_HOST` 指向基线宿主的绝对路径，确保其相邻依赖可解析。不要为跑旧脚本保留第二份业务实现。原有本机 Python 环境曾损坏，网页测试通过 `FOLIO_FETCH_PYTHON` 指向按照 [锁文件](../../pi-host/requirements.lock) 安装的独立解释器。

1. 同一批样例分别测 Node 直接执行、Rust 引擎直接执行、Pi 发起请求到工具结果返回。记录耗时、往返字节、取消延迟和结果等价性。正式性能用 Release。工具总耗时必须计入协议传输。
2. 扩展到 2 千、1 万、5 万文件，分别记录冷遍历、热索引、索引未完成、外部增删改。加入 1/6/20 条文本查询、跨文件大纲、大文件切片和 1/10/25/50 文件编辑。先覆盖本阶段目标，保留原始 JSON、输入规模和提交号。

## 分阶段执行

### 1. 只读工具与 RPC

沿 [host.mjs](../../pi-host/host.mjs) → [WorkspaceToolBridge](../../pi-host/tools/workspace/bridge.mjs) → [Rust RPC](../../src/ai/rpc.rs) → [Workspace 分派](../../src/workspace/tools/mod.rs) 追踪请求、结果、取消和销毁。复用已有 JSONL 与请求关联机制。文件 I/O 和计算交给后台执行器，避免逐文件 RPC 或把全量项目列表传给 Node。

- 当前 Node 本地工具绑定会话目录。Rust 侧从可信的会话上下文确定项目根，验证路径、符号链接和目录逃逸。切换到项目 B 后，A 的后台查询不能读到 B，也不能被无条件改成只允许活动项目执行。防止多窗口重复执行同一请求。
- 依赖选区、画布、草稿或活动文档的工具继续使用 Workspace 的活动项目校验。第一阶段保持磁盘文件语义。改变草稿读取、保存或撤销语义前单独讨论。
- 先验证现有文件树是否完整覆盖 AI 可搜索范围，特别是隐藏文件、非编辑器文件、忽略规则与索引尚未完成的情况。以文件系统结果为正确性参照。已有模块能承接时直接复用，独立无窗口引擎确有需要时再建立 crate。

### 2. 查询与读取

从 [search.mjs](../../pi-host/tools/local/batch/search.mjs)、[outline.mjs](../../pi-host/tools/local/batch/outline.mjs) 和 [shared.mjs](../../pi-host/tools/local/batch/shared.mjs) 迁移。保持查询顺序、大小写、Glob、模糊路径、正则、多行上下文、结果预算和只读 Git 限制。当前内容搜索已优先用 rg，先测进程成本和重复读盘。复用同文件快照及行索引，确保大纲和多个切片来自同一版本。

### 3. 文件修改

从 [edit.mjs](../../pi-host/tools/local/batch/edit.mjs) 追踪 Pi 1.5.2 的 `withFileMutationQueue`。当前 apply_edits 与内置 edit/write 共享队列。迁移期间三个入口始终要有同一个修改协调机制。先核对 SDK 的 ReadOperations、EditOperations、WriteOperations 与实际注册入口，避免逐次 RPC 传输整个文件。

- 保留重复路径合并、同一原文定位、CRLF/BOM、dryRun、bestEffort、提交前版本核对、新建不覆盖、取消和逆序回滚。可并行准备文件，发布顺序与失败语义必须可验证。
- `details.files` 只含真实提交结果，`rollbackFailures` 单独报告。检查实时差异与重开会话一致。禁止用请求参数补造失败后的修改。保留显式删除拦截、审批和回收站通道。

### 4. 网络和专用运行时

从 [web/tools.mjs](../../pi-host/tools/web/tools.mjs)、[fetch.py](../../pi-host/tools/web/fetch.py) 和 [http.rs](../../src/http.rs) 开始。优先 Exa、百度和 HTTP 下载。Exa 必须确认目标地址经过系统代理，禁用环境代理覆盖，系统返回 DIRECT 时拒绝。现有 WinHTTP 自动代理选项不能独自保证这一点。

用 [抓取基准](../../scripts/pi-host-fetch-benchmark.mjs) 对比静态、PDF 和动态路径。HTML 核对正文、代码、链接及复杂表格。PDF 核对页码、文本、类型、OCR 页提示和落盘产物。验证等价前保留必要的专用解析器和浏览器。命令进程管理另行评估，保留解释器、审批、取消与子进程清理。

## 并行约定与交接

- 已分配两个工作目录，无需再建 worktree。只在本目录编辑、暂存、提交。分支引用与 stash 由两边共享，不要操作对方的分支或暂存记录。错开编译和性能测量，使用本目录的 `target/`、`pi-host/node_modules/`、`pi-host/.venv/` 和独立编译缓存。手动运行宿主时将 `FOLIO_USER_DATA`、`PI_CODING_AGENT_DIR` 指向本目录下的隔离测试数据。
- 本分支负责工具工厂、`customTools`、通道注册、`rpc.rs` 请求路由和工具基准。启动分支负责 `host.mjs` 运行时加载、模型配置、会话初始化及 `Host::shared` 的启动参数。删除已迁移工具的动态导入时先协调同一个导入块，避免整文件重排。
- 每阶段核对真实请求、响应、取消、超时、跨项目与多窗口归属。同步迁移脚本、文档和调用方，清理被替代执行逻辑。改动网络边界时同步更新架构指南。禁止空实现和静默降级。
- 建议启动分支先验收合入。本分支先完成独立对比，再同步更新后的 main，重新验证宿主加载、工具注册、取消和端到端耗时。交接记录 HEAD、阶段、原始结果位置、共享文件变动、未验证项与下一步。
