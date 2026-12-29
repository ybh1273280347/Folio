# Pi 宿主启动分段基准与基线诊断

**分支** `perf/pi-startup` · **基线提交** `bbf9546d` · **环境** Windows 11 x64 / Node `v24.15.0` / `@earendil-works/pi-coding-agent` `1.5.2`

原始数据：[baseline-local.json](baseline-local.json)（本地 `models.json`）· [baseline-http.json](baseline-http.json)（回环 `GET /v1/models`）
独立探针：[scripts/pi-host-startup-benchmark.mjs](../../../../scripts/pi-host-startup-benchmark.mjs)（不依赖 `pi-host/tools/local/batch/*`）

## 复现命令

```pwsh
node scripts/pi-host-startup-benchmark.mjs --cold-runs 3 --warm-runs 3 --models-modes local --out docs/benchmarks/2026-12-30-pi-startup/baseline-local.json
node scripts/pi-host-startup-benchmark.mjs --cold-runs 3 --warm-runs 3 --models-modes http --out docs/benchmarks/2026-12-30-pi-startup/baseline-http.json
```

- **冷缓存（`cold`）**：每轮每个场景进程使用独立新建的空 `NODE_COMPILE_CACHE` 目录，共 3 轮中位数。
- **热缓存（`warm`）**：先跑 1 次不计时的预热进程填充编译缓存，再复用同一目录跑 3 轮中位数。
- **双口径分栏**：连续直达首聊（`direct_new` / `direct_history`，无中间 `list_sessions` 间隙，同时核对本地模拟 SSE 首字）与旧审计间隔口径（`audit_gap`，含 6 次列表查询）分开统计。

## 基线总览（3 轮中位数）

### 1. 连续直达首聊口径（无 `list_sessions` 间隙）

| 指标 | local / cold | local / warm | http / cold | http / warm |
|---|---:|---:|---:|---:|
| 进程启动 → `create_session` 返回 | 337.75 ms | 308.97 ms | 327.63 ms | 329.49 ms |
| `create_session` → 首次 `snapshot` | 1,296.16 ms | 1,074.06 ms | 1,376.19 ms | 1,122.69 ms |
| **启动 → 首个可对话 `snapshot`（新建）** | **1,646.36 ms** | **1,383.04 ms** | **1,703.85 ms** | **1,466.86 ms** |
| 首轮本地模拟 SSE 首字（`prompt → firstText`） | 229.88 ms | 186.81 ms | 211.10 ms | 170.87 ms |
| **启动 → 首轮模拟模型首字（新建）** | **1,870.13 ms** | **1,569.88 ms** | **1,932.96 ms** | **1,636.64 ms** |
| **启动 → 首个历史 `snapshot`（直开历史）** | **1,609.19 ms** | **1,432.56 ms** | **1,770.01 ms** | **1,436.70 ms** |
| 启动 → 历史会话首轮首字 | 1,836.87 ms | 1,629.46 ms | 1,969.27 ms | 1,641.54 ms |
| 第二个新会话（`create + snapshot`） | 27.57 ms | 25.61 ms | 37.22 ms | 30.40 ms |
| 热重开（`release → snapshot`） | 7.57 ms | 6.74 ms | 2.76 ms | 3.41 ms |
| 宿主生命周期内 `/v1/models` 请求次数 | 0 | 0 | 2 | 2 |
| 峰值 RSS（`maxRSS`） / 稳态 RSS | 156.60 / 155.50 MiB | 161.36 / 161.36 MiB | 171.79 / 157.88 MiB | 176.25 / 163.41 MiB |
| 总 CPU 时间（user + sys） | 2,233 ms | 1,921 ms | 2,327 ms | 2,061 ms |

### 2. 审计间隔口径（含 6 次 `list_sessions`）

| 指标 | local / cold | local / warm | http / cold | http / warm |
|---|---:|---:|---:|---:|
| 就绪（`create_session`） | 342.50 ms | 290.49 ms | 318.60 ms | 325.53 ms |
| 首次 / 重复历史列表（20 目录 × 100 文件） | 36.62 / 4.54 ms | 39.53 / 4.96 ms | 38.53 / 5.11 ms | 36.92 / 5.37 ms |
| 首次历史 `snapshot` | 1,304.72 ms | 1,240.62 ms | 1,417.93 ms | 1,163.43 ms |
| 就绪 + 首次打开（逐轮求和） | 1,647.22 ms | 1,565.17 ms | 1,750.70 ms | 1,530.61 ms |
| 第二个历史会话 `snapshot` | 31.87 ms | 35.53 ms | 27.08 ms | 31.49 ms |
| 热重开中位数 | 3.67 ms | 4.23 ms | 1.18 ms | 1.23 ms |

## 模块级耗时拆分（`direct_new` 3 轮中位数）

| 阶段 / 子模块 | local / cold | local / warm | http / warm | 备注 |
|---|---:|---:|---:|---|
| `host_static_imports`（启动至静态导入完成） | 186.57 ms | 187.46 ms | 185.57 ms | Node 进程初始化 + `host.mjs` 顶层静态 import |
| `host_import_session_manager` | 85.50 ms | 59.18 ms | 75.32 ms | `./core/session-manager.js` |
| `host_import_config` | 0.26 ms | 0.26 ms | 0.32 ms | `./config.js` |
| `host_boot_ready` | 276.57 ms | 250.61 ms | 265.38 ms | 进程内启动就绪墙钟 |
| **`runtime_imports` 总墙钟（并发，不可相加）** | **1,187.60 ms** | **991.85 ms** | **1,022.04 ms** | **占首次 `createRecord` 的 92.5%** |
| ↳ `sdk_index`（`import('@earendil-works/pi-coding-agent')`） | 1,166.36 ms | 969.24 ms | 998.48 ms | 决定整个并发导入墙钟的绝对关键路径 |
| ↳ `resources_module`（含内部 4 个子导入） | 326.38 ms | 297.17 ms | 316.75 ms | 内部 `mcp/oauth.js` 占 ~22 ms |
| ↳ `python_tool` | 325.35 ms | 295.85 ms | 315.69 ms | 与 `sdk_index` 重叠 |
| ↳ `batch_tools` | 299.49 ms | 272.86 ms | 291.85 ms | 与 `sdk_index` 重叠 |
| ↳ `theme`（`modes/interactive/theme/theme.js`） | 53.39 ms | 67.31 ms | 78.34 ms | 与 `sdk_index` 重叠 |
| ↳ `path_utils` | 7.84 ms | 8.53 ms | 12.55 ms | 与 `sdk_index` 重叠 |
| `model_runtime_create`（首次 / 第二次） | 57.36 / 11.04 ms | 46.23 / 10.34 ms | 50.89 / 11.94 ms | `ModelRuntime.create()` |
| `configure_models`（首次 / 第二次） | 1.88 / 1.53 ms | 1.67 / 1.30 ms | 26.50 / 4.32 ms | HTTP 模式下每个新会话重复请求 `/v1/models` |
| `resources_reload`（首次 / 第二次） | 20.46 / 7.54 ms | 20.05 / 7.89 ms | 20.23 / 8.66 ms | 其中 `resources_extend` 占 13.6 / 5.5 ms，`project_context` 占 2.2 / 1.4 ms |
| `create_agent_session`（首次 / 第二次） | 10.63 / 2.70 ms | 9.07 / 2.91 ms | 9.60 / 3.44 ms | `createAgentSession()` |
| `bind_extensions`（首次 / 第二次） | 1.19 / 0.20 ms | 1.10 / 0.24 ms | 1.35 / 0.34 ms | `session.bindExtensions()` |
| **`firstCreateRecord` 合计** | **1,293.99 ms** | **1,072.16 ms** | **1,120.44 ms** | — |
| **`secondCreateRecord` 合计** | **25.12 ms** | **23.48 ms** | **28.51 ms** | — |

## 关键发现

1. **绝对主瓶颈（~992 ms / 占首开 92.5%，占启动到首屏 71.7%）**：`import('@earendil-works/pi-coding-agent')` 走包根桶文件 `dist/index.js`，一次拉入交互式 TUI 组件、CLI 入口、主题高亮等宿主不需要的模块图。
2. **第二大模块加载成本（~187 ms + ~60 ms）**：进程启动静态导入阶段 `host_static_imports` 消耗约 187 ms，顶层 `core/session-manager.js` 消耗约 59–85 ms。
3. **首轮对话首字耗时（~187 ms 本地回环）**：首次 `prompt` 到模拟模型首字高达 ~187 ms（冷缓存 230 ms），说明首次调用模型时仍有显著的延迟初始化或依赖加载（待下阶段拆解）。
4. **单会话初始化可优化项（合计 ~68–98 ms）**：
   - `ModelRuntime.create()` 首次 46–57 ms、每次新会话 10–12 ms；
   - `configureModels` 在 HTTP 模式下每次新会话重复拉取 `/v1/models`（未按配置版本去重缓存），首轮 26.5 ms、次轮 4.3 ms（真实远程网关下代价更高）；
   - `resources_reload` 首次 20 ms、每次新会话 ~8 ms（其中 `resources_extend` 重复扫描内置与用户技能目录占 5.5–13.6 ms）。

## 优化阶段 1：模型发现按配置版本缓存与在途合并

- **改动**：[pi-host/host.mjs](../../../../pi-host/host.mjs) 按 `modelsConfigVersion + baseUrl` 合并在途 `/v1/models` 请求并缓存结果；`configure` 递增版本号并清空缓存，所有活动会话共享单次刷新；失败时立即清理缓存允许重试；本地 `models.json` 按文件 `stat` 签名复用解析结果；同步修补 `configure` 遇到已移除模型时传 `undefined` 给 `session.setModel` 的问题。
- **验证**：[startup-opt.test.mjs](../../../../pi-host/test/startup-opt.test.mjs) 覆盖失败重试、并发在途合并、后续复用、`configure` 失效刷新与 `models.json` 覆盖；回环 HTTP 热缓存复测见 [opt1-models-http-warm.json](opt1-models-http-warm.json)。

| 指标（http / warm，3 轮中位数） | 基线 | 阶段 1 后 | 变化 |
|---|---:|---:|---:|
| 宿主生命周期内 `/v1/models` 请求次数（2 会话） | 2 | **1** | -50%（并发/后续 0 重复请求） |
| 第 2 会话 `configure_models` | 4.32 ms | **1.23 ms** | -71.5%（真实远程网关省去整次 RTT） |

## 优化阶段 2：静态资源快照复用与并发子导入

- **改动**：[pi-host/sessions/resources.mjs](../../../../pi-host/sessions/resources.mjs) 并发导入 4 个 SDK 内部子模块；按内置技能、用户技能与提示词目录递归 `stat` 签名缓存静态基础快照，对 `SYSTEM.md`/`APPEND_SYSTEM.md` 按文件 `stat` 缓存；每个会话仍独立创建 `eventBus`、扩展实例与 `extendResources` 覆盖层，项目上下文文件（`AGENTS.md`/`CLAUDE.md`）保持逐次读取。
- **验证**：[startup-opt.test.mjs](../../../../pi-host/test/startup-opt.test.mjs) 覆盖新增/编辑用户技能即时失效与跨会话 `extendResources` 隔离；本地热缓存复测见 [opt2-resources-local-warm.json](opt2-resources-local-warm.json)。

| 指标（local / warm，3 轮中位数） | 基线 | 阶段 2 后 | 变化 |
|---|---:|---:|---:|
| 第 2 会话 `resources_reload` | 7.89 ms | **3.99 ms** | -49.5% |
| 第 2 会话 `createRecord` | 23.48 ms | **20.11 ms** | -14.4% |
| 第二个新会话总耗时（`create + snapshot`） | 25.61 ms | **22.16 ms** | -13.5% |

## 优化阶段 3：统一接入 Pi 1.5.2 内置 `dist/bundle/index.js` 与延迟 MCP OAuth

- **改动**：
  - 新增共享入口 [pi-host/sessions/pi-sdk.mjs](../../../../pi-host/sessions/pi-sdk.mjs)，指向未修改的 `@earendil-works/pi-coding-agent@1.5.2` 自带 `dist/bundle/index.js`（由 `scripts/package.ps1` 的 `robocopy /E pi-host` 完整随包发行，无 Pi fork、无空实现）。
  - [pi-host/host.mjs](../../../../pi-host/host.mjs) 运行时导入切至 `loadPiSdk()`，并直接通过打包入口的 `initTheme('dark', false)` 初始化主题，移除未打包 `modes/interactive/theme/theme.js` 导入。
  - [pi-host/sessions/resources.mjs](../../../../pi-host/sessions/resources.mjs) 从 `loadPiSdk()` 获取 SDK 导出，且在 `ai/mcp.json` 与 `ai/extensions/*.{js,ts}` 均不存在时延迟加载 `mcp/oauth.js` 与 `auth-storage.js`。
  - `pi-host/tools/local/batch/edit.mjs`（合并工具原生化分支 `7318f36a` 后已移除，由 [native-local-tools.mjs](../../../../pi-host/tools/workspace/native-local-tools.mjs) 接续经 `loadPiSdk()` 共享队列）在当时仅调整顶部 2 行导入改走 `loadPiSdk()`，保持与 Pi 内置 `edit`/`write` 同源的 `withFileMutationQueue` 实例，避免重新拉入未打包 `dist/index.js`。
  - [pi-host/tools/local/python.mjs](../../../../pi-host/tools/local/python.mjs) 改用 `loadPiSdk().createBashToolDefinition` + Pi 轻量 `utils/shell.js` 与 `utils/child-process.js`，避免导入未打包 `core/tools/bash.js`。
- **验证**：`host.test.mjs`、`batch-tools.test.mjs`、`startup-opt.test.mjs`、`startup-profile.test.mjs` 共 36 项定向用例全部通过（含真实 `.ts` 用户扩展、`codemode` QuickJS WASI 执行、MCP 隔离、Python 审批与 `apply_edits` 队列/回滚）；原始数据见 [opt3-bundle-local.json](opt3-bundle-local.json) 与 [opt3-bundle-http.json](opt3-bundle-http.json)。

| 指标（3 轮中位数） | 基线 local/warm | 阶段 3 local/warm | 变化 | 基线 local/cold | 阶段 3 local/cold | 基线 http/warm | 阶段 3 http/warm |
|---|---:|---:|---:|---:|---:|---:|---:|
| `runtime_imports` 总墙钟 | 991.85 ms | **207.23 ms** | **-79.1%** | 1,187.60 ms | **373.41 ms** | 1,022.04 ms | **224.73 ms** |
| `create_session → 首次 snapshot` | 1,074.06 ms | **276.69 ms** | **-74.2%** | 1,296.16 ms | **446.55 ms** | 1,122.69 ms | **331.34 ms** |
| **连续直达首聊：启动 → 首次 `snapshot`（新建）** | **1,383.04 ms** | **512.03 ms** | **-63.0%** | **1,646.36 ms** | **766.02 ms** | **1,466.86 ms** | **584.78 ms** |
| 首轮模拟 SSE 首字（`prompt → firstText`） | 186.81 ms | **85.87 ms** | **-54.0%** | 229.88 ms | **110.46 ms** | 170.87 ms | **73.79 ms** |
| **连续直达首聊：启动 → 首轮模拟首字（新建）** | **1,569.88 ms** | **586.72 ms** | **-62.6%** | **1,870.13 ms** | **886.07 ms** | **1,636.64 ms** | **664.47 ms** |
| 审计间隔口径：就绪 + 首次历史 `snapshot` | 1,565.17 ms | **510.42 ms** | **-67.4%** | 1,647.22 ms | **662.78 ms** | 1,530.61 ms | **753.22 ms** |
| 第二个新会话（`create + snapshot`） | 25.61 ms | **17.01 ms** | **-33.6%** | 27.57 ms | **19.59 ms** | 30.40 ms | **22.19 ms** |
| 稳态 RSS（`direct_new`） | 161.36 MiB | **117.88 MiB** | **-26.9% (-43.5 MiB)** | 155.50 MiB | **117.07 MiB** | 163.41 MiB | **119.73 MiB** |
| 总 CPU 时间（`direct_new`） | 1,921 ms | **749 ms** | **-61.0%** | 2,233 ms | **999 ms** | 2,061 ms | **890 ms** |

## 优化阶段 4：模型发现与运行时导入并行、ModelRuntime 与资源重载并行

- **改动**：[pi-host/host.mjs](../../../../pi-host/host.mjs) 将 `resolveMagpieModels()` 抽离并在 `createRecord` 入口与 `runtime_imports` 并行触发，使远程 `/v1/models` 网络等待与 SDK 模块加载重叠；随后并行执行 `ModelRuntime.create()` 与 `folioMcp + loader.reload()`。
- **验证**：[startup-opt.test.mjs](../../../../pi-host/test/startup-opt.test.mjs) 全部通过；原始数据见 [opt4-overlap-warm.json](opt4-overlap-warm.json)（本地/回环 0 ms）与 [opt4-overlap-http-150ms.json](opt4-overlap-http-150ms.json)（模拟 150 ms 远程网关 RTT）。

| 指标（warm，3 轮中位数） | 阶段 3 http/0ms | 阶段 4 http/0ms | 阶段 4 local | 阶段 4 http/150ms RTT |
|---|---:|---:|---:|---:|
| `create_session → 首次 snapshot` | 331.34 ms | **307.42 ms** | 309.36 ms | 445.50 ms（与 211.7 ms 运行时导入重叠） |
| 启动 → 首次 `snapshot`（新建） | 584.78 ms | **556.89 ms** | 544.26 ms | 678.24 ms |
| 启动 → 首轮模拟首字（新建） | 664.47 ms | **627.68 ms** | 630.51 ms | 749.13 ms |
| 第二个新会话（`create + snapshot`） | 22.19 ms | **17.05 ms** | 19.28 ms | — |

## 阶段 5：预热定量评估（纯阅读 / 首次打开 / 恢复会话）

按 [src/ai/manager.rs](../../../../src/ai/manager.rs) 与采样数据（`opt3-bundle-local.json` / `opt4-overlap-warm.json`）：`AiPane::new` 仅初始化空壳（`host: None`），直到用户实际打开 AI 面板触发 `control()` 才调用 `rpc::Host::shared()` 启动 Node 子进程。

| 场景 / 策略 | 新增进程 | 额外 CPU | 额外常驻 RSS | 启动收益与代价评估 |
|---|---:|---:|---:|---|
| **从未打开 AI（纯阅读/编辑，当前默认）** | **0** | **0 ms** | **0 MiB** | 符合 [MemoryExperience.md](../../../development/guidelines/MemoryExperience.md)“昂贵资源由实际工作触发”原则 |
| 若应用启动即拉起 `pi-host`（停在 `host_ready`） | +1 Node | +218–249 ms | +61.0–62.4 MiB | 纯阅读场景新增常驻进程与 ~62 MiB 内存，不推荐 |
| 若应用启动即拉起并预热 `runtime` | +1 Node | +~560 ms | +105–108 MiB | 纯阅读场景新增 ~108 MiB 内存与半秒 CPU，不推荐 |
| 已打开 AI 面板，不预热（当前默认） | 1 Node（按需） | `host_ready` 218 ms | `host_ready` 61.0 MiB；首开后 105–119 MiB | 连续直达首聊已降至 **~512–557 ms**（热缓存）/ **~766 ms**（独立空缓存 3 轮中位数），`create_session → snapshot` 约 **277–309 ms**，历史列表 `firstListMs` **31.8 ms** 无争抢 |
| 已打开 AI 面板，列表后后台预热 `runtime` | 同上 | +~300 ms（若未开会话则浪费） | +~45 MiB（61 → 106 MiB） | 对连续直达首聊和直接恢复会话收益为 **0 ms**；仅当用户在历史列表停留 >200 ms 再点开会话时可把 `firstHistoryOpenMs` 从 ~245 ms 压至 ~50 ms，且单线程编译 `dist/bundle/index.js`（~207 ms）存在争抢列表刷新风险 |
| **恢复会话**（冷启直开历史 / 宿主内热重开） | 1 Node（按需） | 冷启 780–905 ms；热重开可忽略 | 112–117 MiB | 连续直开历史 `spawn → snapshot` 为 **515.37 ms**（热缓存）/ **664.81 ms**（空缓存）；闲置复用热重开 **0.86–2.19 ms** |

**结论**：当前阶段**不启用**应用启动预拉起或面板内投机性后台预热。实测无预热已将连续直达首聊压至 ~512–557 ms（较基线下降 60%–63%）、RSS 下降 ~43.5 MiB、CPU 下降 ~57%–61%，且纯阅读场景保持 0 额外进程 / CPU / 内存成本。

## 综合脚本复测对比（`pi-host-stream-benchmark.mjs --audit`）

使用新建独立空缓存目录连续运行 3 轮（第 1 轮空缓存、第 2–3 轮复用），原始结果：[audit-after-1.json](audit-after-1.json)、[audit-after-2.json](audit-after-2.json)、[audit-after-3.json](audit-after-3.json)。

| 指标（3 轮中位数） | 首轮报告基线（`9ca813e5`） | 本分支优化后 | 变化 |
|---|---:|---:|---:|
| 进程启动 → 空会话返回（`readyMs`） | 292.67 ms | 324.81 ms | +32.14 ms（未动顶层工具导入块） |
| 首次历史 `snapshot` | 1,080.10 ms | **302.29 ms** | **-72.0% (-777.81 ms)** |
| 就绪与首次打开逐轮求和 | 1,372.13 ms | **627.09 ms** | **-54.3% (-745.04 ms)** |
| 首次 / 重复历史列表 | 35.21 / 5.38 ms | 36.75 / 6.28 ms | 持平（无预热争抢） |
| 热切换（`switchMs[2..]`） | 0.81 ms | 1.16 ms | 持平（~1 ms） |
| 60 KB 写入参数流量 / 事件数 | 61,401 B / 3 | 61,401 B / 3 | 保持一致 |
| 文本流首字 / 结束（宿主已初始化） | 88.47 / 106.84 ms | **41.09 / 49.79 ms** | **-53.6% / -53.4%** |

> 注：综合脚本第 1 轮单次空缓存出现偶发系统扫描抖动（`readyMs` 808.3 ms + `firstOpen` 930.7 ms = 1,739.0 ms，第 2/3 轮稳定在 627.1 / 612.5 ms）；独立探针 3 轮各自空缓存中位数见上文（`auditGapFlow` 为 **662.78 ms**，连续 `direct_new` 为 **766.02 ms**，连续 `direct_history` 为 **664.81 ms**）。

## 验证范围与未验证项

- **已验证**：`host.test.mjs`、`batch-tools.test.mjs`、`startup-opt.test.mjs`、`startup-profile.test.mjs`、`partial-log.test.mjs`、`command-policy.test.mjs` 共 43 项定向用例全部通过；`pi-host-startup-benchmark.mjs`（冷/热缓存、本地 `models.json` / 回环 HTTP / 150 ms 模拟远程 RTT）与 `pi-host-stream-benchmark.mjs --audit` 3 轮通过。未修改任何 Rust 源码（`src/` 零改动）。
- **未验证**：真实外网 Magpie 网关、真实多 MCP 服务（含 OAuth 登录流）、GPUI 桌面端界面交互及正式 Release / `scripts/package.ps1` 打包运行路径。
- **共享文件变动提示（给并行工具分支 `feat/pi-native-tools`）**：
  - `pi-host/tools/local/batch/edit.mjs` 当时仅改动顶部 2 行导入改走 `sessions/pi-sdk.mjs`（合并 `7318f36a` 后该文件已移除，对应队列对齐已落到 [native-local-tools.mjs](../../../../pi-host/tools/workspace/native-local-tools.mjs)）；
  - [pi-host/tools/local/python.mjs](../../../../pi-host/tools/local/python.mjs) 改为复用 `sessions/pi-sdk.mjs` 的 `createBashToolDefinition` 与 Pi 轻量 `utils/shell.js` / `utils/child-process.js`；
  - [pi-host/host.mjs](../../../../pi-host/host.mjs) 保留全部 `workspaceToolChannels`、`customTools` 与工具工厂静态导入块未重排。
- **合并状态**：本分支已于 `4a3ddef4` 合入 `main`，并与 `feat/pi-native-tools` 于 `7318f36a` 完成整合。





