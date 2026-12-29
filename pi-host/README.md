# Folio `pi-host` 扩展开发指南

`pi-host` 是 Folio 桌面端的 Node.js AI 运行时宿主（基于 `@earendil-works/pi-coding-agent`），通过 JSONL over stdio 与 Rust 侧通信。

---

## Skill 与 MCP 配置

Host 使用 `FOLIO_USER_DATA/ai/`，Windows 默认位置为 `%APPDATA%\folio-gpui\ai\`。修改后新建 AI 会话即可加载。

历史和新建空页签先加载 Pi 的会话存储，首次打开会话时经 [sessions/pi-sdk.mjs](sessions/pi-sdk.mjs) 统一加载 Pi 1.5.2 打包入口（`dist/bundle/index.js`），并与 Magpie 模型发现（按配置版本缓存及在途合并）并发执行；`sessions/resources.mjs` 复用静态技能与提示词目录快照，在无 `ai/mcp.json` 与用户扩展时延迟加载 MCP OAuth 模块。宿主最多保留 3 个已释放且已落盘的闲置会话，命中时沿用该会话的扩展和 MCP 连接。外部修改会话文件后重新打开会重载。要立即重新加载扩展配置，请新建会话。Exa 代理校验在 Rust 侧经 WinHTTP 复用系统代理决定最多 30 秒，系统返回直连时仍拒绝请求。

性能复测分别运行 `node scripts/pi-host-stream-benchmark.mjs --audit`、`node scripts/pi-host-startup-benchmark.mjs` 与 `node scripts/pi-native-tools-benchmark.mjs`，参见[首轮审计](../docs/benchmarks/audits/2026-12-29-pi-host-audit/PI_HOST_PERF_AUDIT.md)、[启动优化分段基准](../docs/benchmarks/audits/2026-12-30-pi-startup/PI_STARTUP_BENCHMARK.md)与[工具原生化报告](../docs/benchmarks/audits/2026-12-30-pi-native-tools/REPORT.md)。

- 内置的六个 Skill 随 `pi-host/skills/` 发版。用户安装到 `ai/skills/<名称>/SKILL.md`，脚本和附属文件随目录一起复制。Pi 按内置、用户的顺序解析，同名保留内置项并产生冲突诊断。
- MCP 只读写 `ai/mcp.json`，使用 Pi 的 `{"mcpServers":{}}` 格式。文件缺省时不启动服务。OAuth 凭据和服务日志分别使用 `ai/mcp-auth.json` 和 `ai/mcp.log`。
- 不自动发现全局 Pi 包、全局或项目的 Skill、MCP 及扩展。只有 Folio 自有的内联扩展和用户主动放入 `ai/extensions/` 的顶层 JS、TS 扩展会执行。扩展具有本机代码执行权限，只安装可信代码。
- 模型、认证、会话和 Pi 的上下文文件继续走原有路径。聊天的 `folio_ocr_parse` 和知识库共用「设置 → API 服务」里的 PaddleOCR Token，留空时依次检查 `PADDLEOCR_ACCESS_TOKEN`、`PADDLEOCR_MCP_AISTUDIO_ACCESS_TOKEN`。无需 PaddleOCR MCP。

## 1. 目录结构与打包规则

- 运行时入口：[host.mjs](host.mjs)
- 首次打开会话时并行加载 SDK 和发现模型。配置变更会使旧的远程模型列表失效，在途发现结果按配置版本复核。启动环境变量和后续 `configure` 只传入 `baseUrl`、`titleModelId`，搜索密钥由 Rust 管理。
- 会话与 SDK 运行时：[sessions/pi-sdk.mjs](sessions/pi-sdk.mjs)（统一加载 Pi 1.5.2 打包入口，避免双实例状态分裂）、[sessions/registry.mjs](sessions/registry.mjs)（会话生命周期与初始化去重）、[sessions/resources.mjs](sessions/resources.mjs)（静态资源快照复用与隔离加载）、[sessions/partial-log.mjs](sessions/partial-log.mjs)（流式中断增量日志）与 [sessions/profile.mjs](sessions/profile.mjs)（按需启动分段探针）。
- Workspace 工具：[tools/workspace/](tools/workspace/) 按 annotation、canvas、compile、drawio、graph、rag、tag、trash、native_local 通道归档工具定义，[bridge.mjs](tools/workspace/bridge.mjs) 管理请求与取消。
- 本地工具：[tools/local/](tools/local/) 管理本机子进程工具（`python.mjs`、`command-policy.mjs`）。批量检索、大纲、切片与编辑（`batch_search`、`quick_outline`、`read_slices`、`apply_edits`）已迁入 Rust [folio-ai-tools](../crates/folio-ai-tools/src/lib.rs)，经 [native-local-tools.mjs](tools/workspace/native-local-tools.mjs) 与 `native_local` 通道执行，并在宿主侧经 `loadPiSdk()` 与 Pi 内置 `edit`/`write` 共享同一 `withFileMutationQueue` 实例。
- 联网工具：[tools/web/](tools/web/) 的 `exa_search`、`baidu_qianfan_search` 与静态/PDF `web_fetch` 经 `native_web` 通道由 Rust `folio-ai-tools` 执行（API Key 留在 Rust 进程，Exa 经 WinHTTP 强制校验系统代理并拒绝直连）；动态 JS 网页（`mode=dynamic`）继续委托 `fetch.py` 与 Patchright/Scrapling。
- 共用工具错误类型：[ToolFailure](tools/tool-result.mjs)
- 开发测试：`test/`（仅测试用，不进入发行包）
- 打包脚本：[../scripts/package.ps1](../scripts/package.ps1)

> [!IMPORTANT]
> `package.ps1` 使用 `robocopy /E` 全量同步 `pi-host` 到发行包的 `pi-host/`，仅排除 `test`、`__pycache__`、`.pytest_cache` 与 `*.log`/`*.tmp`。
> - 新增运行时 `.mjs` 模块或子目录会自动打包，无需修改 `package.ps1`。
> - 不要把本机调试文件、大体积临时数据放到 `pi-host` 根目录下。

Draw.io 工具提供文件级 `folio_drawio_read`、`folio_drawio_create`、`folio_drawio_update`，以及当前画布级 `folio_drawio_get_selection` 和 `folio_drawio_edit_cells`。画布级工具操作当前活动的 `.drawio` 页签。修改支持新增顶点/连线、按 ID 更新文本/样式/几何/端点，以及按 ID 删除。文件级工具只接受项目内 `.drawio` 相对路径，创建不会覆盖已有文件，写入内容必须是根元素为 `mxfile` 的有效 XML。
新版知识画布的 AI 通道尚待接入。[工具定义](tools/workspace/canvas-tools.mjs)保留了读写和布局参数，[Rust 处理入口](../src/workspace/tools/canvas.rs)对非取消请求返回 `canvas_ai_pending_phase4`。接入计划见[画布 AI 路线图](../docs/development/roadmap/CANVAS_AI_ROADMAP.md)。

---

### 本地批量编辑的一致性边界

`apply_edits` 编辑磁盘上的 UTF-8 文本，不读取编辑器未保存的草稿。一次调用中，同一实际路径的所有 hunk 都基于同一份原文定位。默认先校验全部文件，再逐文件发布。修改使用同目录临时文件替换，新建使用硬链接避免覆盖并发创建的文件，文件系统不支持时会返回错误。

同一宿主内与 Pi 的 `edit`、`write` 共用文件队列。外部进程不受队列约束，发布及回滚前会复核内容，检查和替换之间仍存在竞争窗口。其他读取者可能看到中间状态，进程崩溃或断电后没有跨文件恢复保证。

已有文件按 Pi 使用的实际路径去重后按固定顺序入队。写入请求发出后，取消、超时或关闭会话会通知 Rust 停止操作。宿主等 Rust 返回提交或回滚结果后才释放队列，因此超时时间是发出取消请求的时限，清理可能需要额外时间。

默认模式遇到写入失败或取消时逆序回滚，`bestEffort` 保留已成功的文件。若回滚不完整，先检查 `details.rollbackFailures` 中的路径，再决定如何重试。`details.files` 只包含已确认提交的差异，`dryRun` 不写入文件。

## 2. 新增工具的两种方式

### 方式 A：纯 JS / 本地子进程工具
适用于不需要读写 Folio 内存状态（编辑器未保存缓冲、项目配置、文件树、标签库等）的工具。
1. 在 `pi-host/tools/local/` 新增工具模块，按 `@sinclair/typebox` 定义参数。
2. 在 `host.mjs` 的 `createAgentSession({ customTools: [...] })` 中展开注册。
3. 若需命令审批弹窗，在 `host.mjs` 的 `tool_call` 钩子中处理确认逻辑。

### 方式 B：桥接到 Rust `Workspace` 的工具（推荐模式）
适用于需要复用 Rust 原生能力（如 `latexmk` 编译、标签存储、批注持久化、静默保存未落盘缓冲）的工具。

优先在已有功能的通道中增加操作。新增独立能力时，按以下步骤接入。

1. **JS 工具模块**（如 `tools/workspace/compile-tools.mjs`）：
   - 导出工厂函数 `(request) => [...]`，调用 `await request('<operation>', params, signal)`。
   - 参照同类工具将结构化结果转换为 Pi 的工具结果，保留错误码和取消状态。
2. **注册 JS 通道**（[host.mjs](host.mjs)）：
   - 在 `workspaceToolChannels` 中登记 `channel`、工具工厂和该通道的超时、重试规则。
   - 宿主创建对应的 bridge，注册工具并按 `channel` 路由响应。会话释放时清理该会话的待完成请求。
3. **Rust RPC 协议**（[rpc.rs](../src/ai/rpc.rs) 与 [manager.rs](../src/ai/manager.rs)）
   - 各通道复用 `workspace_tool_request`、`workspace_tool_cancel` 与 `workspace_tool_response`。通道、请求 ID 和会话归属由现有 RPC 与宿主处理。
4. **Rust Workspace 接入**（[workspace/tools/](../src/workspace/tools/) 与 [workspace/mod.rs](../src/workspace/mod.rs)）
   - 在 `AiPaneEvent::WorkspaceTool` 按 `channel` 分派。工具接入代码取得当前项目或文档、维护当前用例的取消状态，再直接调用功能模块。
   - 如需友好工具卡片标题，在 [../src/ai/mod.rs](../src/ai/mod.rs) 的 `summarize_tool_call` 与 [../src/i18n/ai.rs](../src/i18n/ai.rs) 中补充文案。

Pi `message_update` 的 live JSONL 事件只传 usage 与当前 assistant delta；工具调用增量附带当前完整工具调用参数。累计消息仍由宿主持有，并只通过显式 snapshot 返回，用于会话恢复。

---

## 3. 常见踩坑与约束

1. **`stdout` 是纯 JSONL 协议通道**
   - 禁止向 `stdout` 打印调试文本；`host.mjs` 已将 `console.log` 重定向到 `console.error`，第三方模块或子进程也不得污染 `stdout`。
2. **开发态与打包态的路径差异**
   - `cargo run` 读取仓库中的 `pi-host/host.mjs`；打包版 `dist/Folio/Folio.exe` 读取可执行文件同级 `pi-host/host.mjs`。验证桌面打包版前务必重新运行打包脚本或同步 `dist/Folio/pi-host/`。
3. **Rust 工具模块按需导入**
   - `src/workspace/mod.rs` 引入了 GPUI 的宏。工具子模块显式导入需要的父模块类型，避免把 GPUI 测试宏带入普通 Rust 测试。
4. **不要切走前台标签页或占用全局 `Workspace::build`**
   - AI 后台工具应拥有独立的取消句柄（如 `Arc<AtomicBool>`）与隔离的工作目录，不应调用 `open_file` 切换用户当前视图或锁死手动编译。
   - 读写工作区文件前，静默检查 `self.documents.open` 中的 `buffer.deleted` / `buffer.conflict` 与 `is_dirty()`，遇到冲突直接返回结构化错误而非弹出阻塞窗口。
5. **项目路径与权限边界**
   - 核对 `request.project_key` 与当前活动项目一致，沿用能力已有的项目路径校验。创建新文件时校验其父目录及目标文件名。

---

## 4. 验证命令

```pwsh
# JS 宿主、工具桥接与协议端到端测试
npm --prefix pi-host test

# Rust 原生工具引擎与 RPC 路由测试
cargo test --manifest-path crates/folio-ai-tools/Cargo.toml --target-dir target
cargo test --bin folio-gpui-prototype ai::rpc::tests

# Rust 二进制单元测试（排除集成/耗时 UI 用例）
cargo test --bin folio-gpui-prototype

# 全量编译与静态检查（含测试目标）
cargo check --bin folio-gpui-prototype --tests
```

用可控本地 SSE 模型重复测量宿主流式事件的协议字节数、事件数、首文本时间和 settle 时间：

```pwsh
node scripts/pi-host-stream-benchmark.mjs
```

可通过 `FOLIO_BENCH_ROUNDS`、`FOLIO_BENCH_CHUNKS` 和 `FOLIO_BENCH_CHUNK_BYTES` 调整轮数与响应尺寸。该基准包含 SDK 初始化开销的首轮结果；比较首文本与 settle 时间时，应将首轮和后续稳定轮次分别观察。
