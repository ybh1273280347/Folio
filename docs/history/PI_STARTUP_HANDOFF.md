# Pi 启动优化交接

> [!NOTE]
> **已完成并合入 `main`**（`4a3ddef4`，并与工具原生化于 `7318f36a` 完成整合）。最终分段数据与结论见 [Pi 启动优化基准](../benchmarks/audits/2026-12-30-pi-startup/PI_STARTUP_BENCHMARK.md)，以下为历史交接记录。

**分支** `perf/pi-startup` · **代码基线** `9ca813e5` · [首轮报告与原始数据](../benchmarks/audits/2026-12-29-pi-host-audit/PI_HOST_PERF_AUDIT.md) · [并行任务](PI_NATIVE_TOOLS_HANDOFF.md)

## 会话 A · 启动优化

在 Codex 中打开主工作目录 `D:\projects\my_projects\Latex\gpui-prototype`，使用已检出的 `perf/pi-startup`。会话 B 使用同级的 `gpui-prototype-native-tools`。两个目录共用 Git 仓库，各自保留分支、暂存区和未提交文件。

在当前会话的 pwsh 中确认入口。若目录或分支不符，先定位正确的工作目录，不要在另一个会话的目录切换分支。

```pwsh
Set-Location -LiteralPath 'D:\projects\my_projects\Latex\gpui-prototype'
git worktree list
git status -sb -uall
git merge-base --is-ancestor 9ca813e5 HEAD
if ($LASTEXITCODE -ne 0 -or (git branch --show-current) -ne 'perf/pi-startup') { throw '请核对会话 A 的目录、分支和基线' }
```

## 给接手会话的任务

保留 Pi 1.5.2 的 Agent Loop，找出首次打开会话仍需约 1 秒的原因，按实测贡献逐项优化。先提交可复现的分段基准，再逐项提交实现和对比数据。首个交付是能解释首开耗时构成的测量结果。用户本轮无需测试包，未授权合并下一阶段或推送。

发现未提交文件先列出并按项目约定询问。读 [架构](../../ARCHITECTURE.md)、[AI 故障记录](../bugs/ai.md)、[内存经验](../development/guidelines/MemoryExperience.md) 和 [宿主指南](../../pi-host/README.md)。涉及面板交互时先读 [前端经验](../development/guidelines/FrontExperience.md)。

## 已完成与待解问题

首轮已延迟导入完整 SDK，启用 Node 编译缓存，将 RPC 改为事件唤醒，按目录缓存历史摘要并保留最多 3 个已落盘闲置会话。三轮基准中位数如下。

|指标|当前值|如何使用|
|---|---:|---|
|进程启动到空会话返回|292.67 ms|只表示取得会话 ID|
|首次历史 snapshot|1,080.10 ms|首次真正加载 AgentSession|
|就绪与首次打开逐轮求和|1,372.13 ms|主比较指标，空编译缓存首轮为 1,582.86 ms|
|首次 / 重复历史列表|35.21 / 5.38 ms|避免预热争抢历史加载|
|热切换|0.81 ms|只计 snapshot，不含释放和绘制|

原脚本在创建与首次打开之间插入 6 次列表查询。求和指标排除了查询用时，后台预热可以利用这段间隙。新增一条从启动直接进入首个可对话快照的连续测量，并核对首轮本地模拟模型首字。两种口径分栏，防止把延后工作算成提速。此前提出的 500 ms 合计耗时是探索目标，尚无实测保证。

## 第一笔提交与实施顺序

1. 从 [Host::shared](../../src/ai/rpc.rs) 追到 [host.mjs](../../pi-host/host.mjs) 的存储模块导入、`create_session`、`target`、`createRecord`。在独立启动探针中对比新建、打开已有历史、第二个新会话和热重开。记录 Node 版本、Pi 版本、缓存状态、峰值和稳态 RSS、CPU 时间。仅在基准模式记录诊断，stdout 保持协议纯净，不记录凭据、提示词或用户路径。
2. 拆分 `runtime` 的并发导入、`ModelRuntime.create`、`configureModels`、[资源加载](../../pi-host/sessions/resources.mjs)、`createAgentSession`、`bindExtensions` 和快照返回。并行导入记录总墙钟和各项完成时间，不能把重叠时长相加。分别测本地 models.json 和回环 /models 服务，区分 SDK 成本与网络等待。
3. 按测量结果选择第一处优化。若模型发现重复，按实际配置版本合并在途请求，配置变化时失效，失败后允许重试。若资源读取占主导，检查静态资源复用与项目变更失效。维持独立的扩展事件总线、会话状态、审批、MCP 关闭和凭据写入生命周期。核对 [SessionRegistry](../../pi-host/sessions/registry.mjs) 的打开去重、驱逐与回退。
4. 若模块加载仍占主导，再比较 SDK 原生入口与打包产物。检查动态 import、import.meta.resolve、主题、Skills、JS/TS 扩展、MCP、codemode 和实际发行资源路径。不可用空实现或运行时注入替代依赖。引入长期维护的 Pi fork 或改变扩展契约前先说明证据和代价，交由用户决定。
5. 最后评估预热，分别统计从未打开 AI、首次打开和恢复会话。报告纯阅读场景是否新增进程、CPU 和常驻内存成本。

## 复现和验收

在独立工作目录的仓库根目录执行。以下命令仅为本次测量创建新的编译缓存目录。第一次为空，后两次复用，原始输出分开保存。

```pwsh
$run = Join-Path $PWD "target/pi-startup-$([guid]::NewGuid())"
New-Item -ItemType Directory -Path $run | Out-Null
$env:NODE_COMPILE_CACHE = Join-Path $run 'cache'
1..3 | ForEach-Object {
    node scripts/pi-host-stream-benchmark.mjs --audit > "$run/run-$_.json"
    if ($LASTEXITCODE) { throw 'Pi benchmark failed' }
}
node --test --test-force-exit pi-host/test/host.test.mjs
```

- 使用独立 pwsh 会话，确保 `FOLIO_BENCH_HOST` 未覆盖当前宿主。比较版本使用同一探针、隔离数据和各自空缓存。补充多次独立空缓存样本后再判断冷启。保留原始 JSON 和统计口径。
- 对改动覆盖的路径做定向验证，重点检查首次审批、独立会话、退出释放、回退、崩溃恢复及历史跨项目隔离。涉及 Rust 时做相应编译检查。正式发行性能必须使用 Release。标明未验证的真实 MCP、GUI、打包路径。

## 并行约定与交接

- 已分配两个工作目录，无需再建 worktree。只在本目录编辑、暂存、提交。分支引用与 stash 由两边共享，不要操作对方的分支或暂存记录。错开编译和性能测量，使用本目录的 `target/`、`pi-host/node_modules/` 和独立编译缓存。手动运行宿主时将 `FOLIO_USER_DATA`、`PI_CODING_AGENT_DIR` 指向本目录下的隔离测试数据。
- 本分支负责 `host.mjs` 的运行时导入、模型配置、会话初始化和 `rpc.rs` 的进程启动参数。工具分支负责工具工厂、注册清单、通道、请求路由及工具依赖移除。保留 `customTools` 和工具工厂入参，避免整文件格式化。若需同时调整同一导入块，先约定由一方集中接线。
- 新建独立启动探针。现有综合脚本直接导入 Node 工具实现，其迁移由工具分支负责。启动探针不依赖即将移除的工具文件。
- 建议启动分支先验收合入。工具分支同步更新后的 main，再复测启动和工具链。每次交接写明 HEAD、已完成阶段、基准命令及数据位置、未验证项、共享文件变化和下一步。不要把另一个分支移除依赖带来的收益归入本分支。
