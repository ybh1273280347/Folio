# Pi 工具原生化基准与交接报告

- **分支**：`feat/pi-native-tools`
- **工作目录**：`D:\projects\my_projects\Latex\gpui-prototype-native-tools`
- **代码基线**：`bbf9546d`（含 `9ca813e5`）
- **环境**：Windows 11 x64 · Node v24.15.0 · Rust Release (`folio-ai-tools-bench.exe`) · Python 3.12 (`pi-host/.venv`)

## 阶段提交清单

1. `d91d9acc` `bench(ai): 建立 Pi 工具原生化统一基准与 Node 基线数据`
2. `76d2c1be` `bench(ai): 补齐 5 万文件 Node 基线原始数据`
3. `3e066d62` `feat(ai): 接入原生工具 RPC 通道并将 batch_search 迁至 Rust`
4. `b03f20bb` `feat(ai): 将 quick_outline 和 read_slices 迁至 Rust 原生引擎`
5. `f3f29270` `feat(ai): 将 apply_edits 迁至 Rust 并保持与内置 edit/write 共享队列及回滚契约`
6. `c191d5a4` `feat(ai): 将 Exa、百度搜索与静态/PDF 抓取迁至 Rust 原生引擎`

## 架构与契约核对

- **无窗口 Rust 引擎**：新建 [crates/folio-ai-tools](../../../../crates/folio-ai-tools/src/lib.rs)，不依赖 GPUI 或 `workspace`，通过 [tests/architecture_boundaries.rs](../../../../tests/architecture_boundaries.rs)。
- **RPC 隔离与防多窗口重复**：[src/ai/rpc.rs](../../../../src/ai/rpc.rs) 在 `Host` stdout 读线程直接拦截 `native_local` 与 `native_web` 通道，不广播至窗口 `routes`（结构性杜绝多窗口重复执行）；`project_roots` 仅在 `RpcClient::connect` 时由 Rust 可信 `cwd` 登记，切走活动项目后原项目后台查询仍绑定原项目根、无法读取新项目，未登记 `projectKey` 直接拒绝；`workspace_tool_cancel` 实时翻转 `AtomicBool` 取消后台任务与子进程。
- **文件树覆盖范围验证**：`src/files/discovery.rs` 仅收录编辑器受支持扩展名（跳过 `.rs`/`.ts`/`.py`/`.json`/`.gitignore` 等），因此 `folio-ai-tools` 独立维护基于真实文件系统的 `ProjectIndexStore`（`DEFAULT_IGNORE_DIRS`、含隐藏文件与非编辑器文件），支持冷遍历、热索引（`notify` + 目录 mtime 实时核验）、索引未完成时直接回退扫盘、外部增删改实时感知。
- **编辑队列与回滚**：`apply_edits` 在 [native-local-tools.mjs](../../../../pi-host/tools/workspace/native-local-tools.mjs) 经 `loadPiSdk()` 从打包入口取得与内置 `edit`/`write` 共享的 `withFileMutationQueue`。Rust 侧同时按排序后的规范路径加锁，保留重复路径合并、CRLF/BOM、`dryRun`、`bestEffort`、硬链接防并发覆盖新建、提交前快照核验、逆序回滚及独立 `rollbackFailures` 报告。
- **网络与专用运行时**：API Key 留在 Rust 进程（随 `Host::shared` 与 `configure` 同步更新）；Exa 通过 WinHTTP `WinHttpGetIEProxyConfigForCurrentUser` + `WinHttpGetProxyForUrl` 校验系统代理（忽略环境代理变量、系统返回 `DIRECT` 时直接拒绝、30 秒缓存、零 PowerShell 启动）；`web_fetch` 静态 HTML 与 PDF 走 Rust WinHTTP + `pdf-inspector` + HTML-to-Markdown，仅动态 JS 网页（`mode=dynamic` 非 PDF）委托 Python `fetch.py` 与 Patchright/Scrapling（保留 `taskkill /T /F` 进程树清理）。

## 核心性能对比（中位数，单位 ms）

### 1. `batch_search`（Node 直接 vs Rust Release 直接 vs 完整 Pi RPC 含 JSONL 往返）

原始 JSON：[baseline-node.json](baseline-node.json) · [stage1-batch-search-2k-10k.json](stage1-batch-search-2k-10k.json) · [stage1-batch-search-50k.json](stage1-batch-search-50k.json)

| 规模与场景 | Node 直接 | Rust 直接 (Release) | 完整 Pi RPC | RPC 线缆字节 |
| --- | ---: | ---: | ---: | ---: |
| 2,000 文件 · `glob×6 (mtime)` 冷 / 热 | 63.02 / 43.48 | 29.92 / 12.67 | 22.30 / 13.02 | 7,170 B |
| 2,000 文件 · `text×1` / `text×6` / `text×20` | 122.92 / 407.27 / 1,436.63 | 30.58 / 36.12 / 45.39 | 25.49 / 31.87 / 39.14 | 2.2 / 7.8 / 18.9 KB |
| 2,000 文件 · `fuzzy` (含中文) | 38.55 | 10.32 | 10.44 | 1,004 B |
| 10,000 文件 · `glob×6 (mtime)` 冷 / 热 | 238.52 / 214.67 | 37.22 / 23.58 | 82.97 / 51.28 | 7,179 B |
| 10,000 文件 · `text×1` / `text×6` / `text×20` | 423.98 / 1,455.97 / 4,683.20 | 116.77 / 127.67 / 139.10 | 140.27 / 145.88 / 157.15 | 2.2 / 7.8 / 18.9 KB |
| 10,000 文件 · `fuzzy` (含中文) | 112.48 | 31.67 | 31.29 | 1,007 B |
| 50,000 文件 · `glob×6 (mtime)` 冷 / 热 | 1,737.91 / 1,373.14 | 153.75 / 95.21 | 175.60 / 103.26 | 7,185 B |
| 50,000 文件 · `text×1` | 4,245.15 | 683.84 | 598.21 | 2,188 B |
| 50,000 文件 · `text×6` | 15,091.16 (**超时**) | 675.81 | 696.16 | 7,794 B |
| 50,000 文件 · `text×20` | 52,404.26 (**超时**) | 783.11 | 715.79 | 18,894 B |
| 50,000 文件 · `fuzzy` (含中文) | 832.17 | 173.16 | 166.27 | 988 B |
| 取消延迟（2k / 10k / 50k） | 5.83 / 5.31 / 11.64 | 5.06 / 3.56 / 4.92 | — | 全部 `cancelObserved: true` |

索引未完成回退等价性（`incompleteIndexExactMatch`）与外部增删改实时性（`externalMutationVerified`）在 2k / 10k / 50k 全部为 `true`。

### 2. `quick_outline` 与 `read_slices`

原始 JSON：[stage2-outline-compare.json](stage2-outline-compare.json)

| 场景 | Node 直接 | Rust 直接 | 完整 Pi RPC | 输出字节一致性 |
| --- | ---: | ---: | ---: | --- |
| `quick_outline` (20 文件) | 5.41 ms | 9.60 ms | 12.29 ms (wire 4,769 B) | 3,324 B == 3,324 B == 3,324 B |
| `read_slices` (5,000 行大文件单快照 + 8 切片) | 3.21 ms | 3.90 ms | 8.92 ms (wire 17,237 B) | 15,878 B == 15,878 B == 15,878 B |

### 3. `apply_edits`

原始 JSON：[stage3-edit-compare.json](stage3-edit-compare.json)

| 批量规模 | Node 直接 | Rust 直接 | 完整 Pi RPC | RPC 线缆字节 |
| --- | ---: | ---: | ---: | ---: |
| 1 文件 | 3.02 ms | 1.81 ms | 4.54 ms | 1,337 B |
| 10 文件 | 23.02 ms | 17.68 ms | 22.32 ms | 5,213 B |
| 25 文件 | 53.04 ms | 42.68 ms | 41.56 ms | 11,754 B |
| 50 文件 | 126.64 ms | 72.60 ms | 74.16 ms | 22,654 B |

### 4. `web_fetch`（静态 HTML 与无扩展名 PDF）

原始 JSON：[stage4-fetch-compare.json](stage4-fetch-compare.json)

| 路径 | Python `fetch.py` | Rust 独立进程 (`--fetch`) | 完整 Pi RPC（驻留进程内执行） | 等价性 |
| --- | ---: | ---: | ---: | --- |
| 静态 HTML（正文+代码+链接+复杂表） | 380.14 ms（冷 883.48） | 54.53 ms | **5.36 ms**（冷 23.34，wire 2,461 B） | `title` 一致，正文/代码/链接/表格完整 |
| PDF (`annotations.pdf`) | 286.11 ms（冷 331.52） | 84.47 ms | **9.07 ms**（冷 19.59，wire 1,285 B） | `pdf_type`/`page_count`/`needs_ocr_pages`/`markdown`（50 B）与 `source.pdf` 完全一致 |

## 共享文件变动

- `pi-host/host.mjs`（`+20/-3`）：仅注册 `native_local` 与 `native_web` 通道并移除已删除的 `batch/index.mjs` 动态导入，未重排文件或修改启动/模型初始化逻辑。
- `src/ai/rpc.rs`（`+284/-6`）：仅在 stdout 读线程拦截原生通道、`RpcClient::connect` 记录可信 `project_roots`、`RpcClient::send` 同步 `configure` 的 Web API Key，未改 `Host::shared` 启动参数。
- `Cargo.toml` / `Cargo.lock`：新增 `folio-ai-tools` path 依赖。
- `ARCHITECTURE.md` / `pi-host/README.md`：同步更新原生工具与网络边界说明。

## 已验证与未验证项

- **已验证**：
  - `cargo test --manifest-path crates/folio-ai-tools/Cargo.toml --target-dir target`：19/19 通过（含真实本地 WinHTTP CONNECT 代理测试、DIRECT 拒绝、Exa 30s 代理复用、百度北京时间过滤、HTML/PDF 抓取与动态移交、并发编辑、回滚与外部改动保护、不完整索引回退与外部变更刷新）。
  - `cargo test --test architecture_boundaries`：2/2 通过。
  - `cargo test --bin folio-gpui-prototype ai::rpc::tests`：3/3 通过。
  - `pi-host/test/*.test.mjs`：47/48 通过（唯一失败的 `drawio-plugin.test.mjs` 因本 worktree 未执行 `install-drawio.ps1` 缺少外部 Draw.io 资源，与本改动无关）。
  - `node scripts/pi-host-stream-benchmark.mjs --audit`：通过（`toolBytes: 61401 / 3 events` 不变）。
- **未验证**：
  - 未运行真实外网 Exa / 百度千帆 API 与真实动态 JS 网页（`--dynamic`）。
  - 未构建桌面端 `fast-release` / `Release` 测试包，未在 GPUI 桌面窗口中手工验收多窗口与项目切换 UI。
  - `pi-host/package.json` 中的 `undici` 已无代码引用，为避免与启动分支 `package-lock.json` 冲突暂未删锁文件，建议与启动分支合入 `main` 后统一清理。

## 合并与后续状态

1. 已完成：`perf/pi-startup`（`4a3ddef4`）与 `feat/pi-native-tools`（`7318f36a`）已统一合入 `main`，已解决 `pi-host/host.mjs` 冲突并将 [native-local-tools.mjs](../../../../pi-host/tools/workspace/native-local-tools.mjs) 与 [batch-tools.test.mjs](../../../../pi-host/test/batch-tools.test.mjs) 的 `withFileMutationQueue` 对齐至 `loadPiSdk()` 打包实例。
2. 合并后审查已移除宿主直接依赖的 `undici`，保留 Pi SDK 的传递依赖。启动与重新配置只向 Node 发送模型地址和标题模型 ID。Exa 不采用仅为 HTTP 目标指定的代理。热索引增量刷新沿用冷扫描的目录过滤规则。批量编辑取消与回滚的队列边界见 [pi-host 说明](../../../../pi-host/README.md#本地批量编辑的一致性边界)。
3. 待验证：桌面端快速构建端到端验收（多窗口、项目切换后台查询、审批、取消、重开会话差异恢复）与 `cargo build --release` 合并后正式复测。
