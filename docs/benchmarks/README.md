# 性能基准

[返回文档导航](../README.md) · [准备构建环境](../development/workflow/build.md)

| 想测什么 | 方法与记录 |
| --- | --- |
| 日常修改后要编译多久 | [快速构建与 Release](fast-release.md) · [PDF 引擎和查看器拆分前后](pdf-compile/README.md) |
| 空间切换何时可用 | [空间切换](SPACE_SWITCH_BENCH.md) |
| 长文档输入、滚动与定位 | [源码快照](../development/modules/MARKDOWN_SOURCE.md#基线与复测) · [布局与滚动](MARKDOWN_LAYOUT_BENCH.md) |
| AI 长回复中的代码与公式 | [流式代码](STREAMED_CODE_BENCH.md) · [公式缓存](FORMULA_CACHE_BENCH.md) |
| Pi 宿主启动、历史刷新、会话切换与原生工具 | [首轮审计](audits/2026-12-29-pi-host-audit/PI_HOST_PERF_AUDIT.md) · [启动优化分段基准](audits/2026-12-30-pi-startup/PI_STARTUP_BENCHMARK.md) · [工具原生化报告](audits/2026-12-30-pi-native-tools/REPORT.md) |
| 画布撤销历史占多少内存 | [历史记录的内存与耗时](CANVAS_HISTORY_BENCH.md) |
| 静止窗口和动画触发多少次绘制 | [Windows 帧调度与原始 CSV](windows-frames/README.md) |
| 高频用户工作流还有哪些 10×～1000× 热点 | [五阶段性能优化归档（2026-12-29）](audits/2026-12-29-perf-phases/README.md) · [热点摸排与路线图](audits/2026-12-29-perf-phases/WORKFLOW_PERF_AUDIT.md) · [Phase 1](audits/2026-12-29-perf-phases/PHASE1_PERF_BENCH.md) · [Phase 2](audits/2026-12-29-perf-phases/PHASE2_PERF_BENCH.md) · [Phase 3](audits/2026-12-29-perf-phases/PHASE3_PERF_BENCH.md) · [Phase 4](audits/2026-12-29-perf-phases/PHASE4_PERF_BENCH.md) · [Phase 5](audits/2026-12-29-perf-phases/PHASE5_PERF_BENCH.md) |

复测时记录提交、构建配置、输入规模和缓存状态。正式版性能使用 Release。历史数据只说明对应环境和样例下的结果。
