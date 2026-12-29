# 性能基准

[返回文档导航](../README.md) · [准备构建环境](../development/build.md)

| 想测什么 | 方法与记录 |
| --- | --- |
| 日常修改后要编译多久 | [快速构建与 Release](fast-release.md) · [PDF 引擎和查看器拆分前后](pdf-compile/README.md) |
| 空间切换何时可用 | [空间切换](SPACE_SWITCH_BENCH.md) |
| 长文档输入、滚动与定位 | [源码快照](../development/MARKDOWN_SOURCE.md#基线与复测) · [布局与滚动](MARKDOWN_LAYOUT_BENCH.md) |
| AI 长回复中的代码与公式 | [流式代码](STREAMED_CODE_BENCH.md) · [公式缓存](FORMULA_CACHE_BENCH.md) |
| 画布撤销历史占多少内存 | [历史记录的内存与耗时](CANVAS_HISTORY_BENCH.md) |
| 静止窗口和动画触发多少次绘制 | [Windows 帧调度与原始 CSV](windows-frames/README.md) |
| 高频用户工作流还有哪些 10×～1000× 热点 | [高频工作流全链路性能热点摸排](WORKFLOW_PERF_AUDIT.md) · [Phase 1 实测对照](PHASE1_PERF_BENCH.md) · [Phase 3 实测对照](PHASE3_PERF_BENCH.md) · [Phase 4 实测对照](PHASE4_PERF_BENCH.md) · [Phase 5 实测对照](PHASE5_PERF_BENCH.md) |

复测时记录提交、构建配置、输入规模和缓存状态。正式版性能使用 Release。历史数据只说明对应环境和样例下的结果。
