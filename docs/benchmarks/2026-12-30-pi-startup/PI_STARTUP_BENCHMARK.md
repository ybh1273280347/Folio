# Pi 宿主启动分段基准与基线诊断

**分支** `perf/pi-startup` · **基线提交** `bbf9546d` · **环境** Windows 11 x64 / Node `v24.15.0` / `@earendil-works/pi-coding-agent` `1.5.2`

原始数据：[baseline-local.json](baseline-local.json)（本地 `models.json`）· [baseline-http.json](baseline-http.json)（回环 `GET /v1/models`）
独立探针：[scripts/pi-host-startup-benchmark.mjs](../../../scripts/pi-host-startup-benchmark.mjs)（不依赖 `pi-host/tools/local/batch/*`）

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

- **改动**：[pi-host/host.mjs](../../../pi-host/host.mjs) 按 `modelsConfigVersion + baseUrl` 合并在途 `/v1/models` 请求并缓存结果；`configure` 递增版本号并清空缓存，所有活动会话共享单次刷新；失败时立即清理缓存允许重试；本地 `models.json` 按文件 `stat` 签名复用解析结果；同步修补 `configure` 遇到已移除模型时传 `undefined` 给 `session.setModel` 的问题。
- **验证**：[startup-opt.test.mjs](../../../pi-host/test/startup-opt.test.mjs) 覆盖失败重试、并发在途合并、后续复用、`configure` 失效刷新与 `models.json` 覆盖；回环 HTTP 热缓存复测见 [opt1-models-http-warm.json](opt1-models-http-warm.json)。

| 指标（http / warm，3 轮中位数） | 基线 | 阶段 1 后 | 变化 |
|---|---:|---:|---:|
| 宿主生命周期内 `/v1/models` 请求次数（2 会话） | 2 | **1** | -50%（并发/后续 0 重复请求） |
| 第 2 会话 `configure_models` | 4.32 ms | **1.23 ms** | -71.5%（真实远程网关省去整次 RTT） |

## 优化阶段 2：静态资源快照复用与并发子导入

- **改动**：[pi-host/sessions/resources.mjs](../../../pi-host/sessions/resources.mjs) 并发导入 4 个 SDK 内部子模块；按内置技能、用户技能与提示词目录递归 `stat` 签名缓存静态基础快照，对 `SYSTEM.md`/`APPEND_SYSTEM.md` 按文件 `stat` 缓存；每个会话仍独立创建 `eventBus`、扩展实例与 `extendResources` 覆盖层，项目上下文文件（`AGENTS.md`/`CLAUDE.md`）保持逐次读取。
- **验证**：[startup-opt.test.mjs](../../../pi-host/test/startup-opt.test.mjs) 覆盖新增/编辑用户技能即时失效与跨会话 `extendResources` 隔离；本地热缓存复测见 [opt2-resources-local-warm.json](opt2-resources-local-warm.json)。

| 指标（local / warm，3 轮中位数） | 基线 | 阶段 2 后 | 变化 |
|---|---:|---:|---:|
| 第 2 会话 `resources_reload` | 7.89 ms | **3.99 ms** | -49.5% |
| 第 2 会话 `createRecord` | 23.48 ms | **20.11 ms** | -14.4% |
| 第二个新会话总耗时（`create + snapshot`） | 25.61 ms | **22.16 ms** | -13.5% |


