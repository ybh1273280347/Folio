# Folio 文档

| 要做什么 | 从这里开始 |
| --- | --- |
| 使用 Folio | [功能、快捷键和数据位置](../README.md) · [Markdown 写作](guide/FOLIO_MARKDOWN.md) · [公式支持范围](guide/LATEX_SUPPORT_BOUNDARIES.md) |
| 本地运行或发布 | [Windows 环境与构建](development/build.md) · [正式发布](development/build.md#正式发布) |
| 修改代码 | [模块归属与数据流](../ARCHITECTURE.md) · [仓库约定](../AGENTS.md) · [按模块验证](development/verification.md) |
| 排查问题 | [按症状查历史故障](../BugExperience/README.md) · [内存与资源回收](development/MemoryExperience.md) · [性能基准](benchmarks/README.md) |

## 按模块深入

| 模块 | 实现与约定 | 验收或后续计划 |
| --- | --- | --- |
| 文档与 Markdown | [编辑器内核](../crates/folio-markdown-editor/README.md) · [源码与快照](development/MARKDOWN_SOURCE.md) | [保存、批注与大纲](development/DOCUMENT_LIFECYCLE_ACCEPTANCE.md) · [编辑样例](fixtures/) |
| LaTeX | [编译诊断与 SyncTeX](../crates/folio-latex-core/README.md) · [扩展公式语法](development/LATEX_EXTENSION_GUIDE.md) | [验收手册](development/FOLIO_LATEX_ACCEPTANCE_SPEC.md) · [阶段记录与待验项](development/FOLIO_LATEX_PLAN.md) |
| 原生画布 | [当前模块分工](../ARCHITECTURE.md#修改原生知识画布) · [设计方案](development/CANVAS_BOUNDLESS_PLAN.md) | [AI 接入计划](development/CANVAS_AI_ROADMAP.md) |
| 界面与交互 | [前端经验](../FrontExperience.md) · [共享组件](../crates/folio-ui/README.md) | [Windows 帧调度](benchmarks/windows-frames/README.md) |
| AI 助手 | [Pi 宿主、工具与打包](../pi-host/README.md) | [Pi 启动优化基准](benchmarks/2026-12-30-pi-startup/PI_STARTUP_BENCHMARK.md) · [Pi 工具原生化报告](benchmarks/2026-12-30-pi-native-tools/REPORT.md) · [流式 Markdown](benchmarks/STREAMED_CODE_BENCH.md) |
| GPUI 依赖 | [Fork 补丁流程](../GPUI-FORK-PATCHING.md) · [维护边界](../vendor/GPUI-1.0-MAINTENANCE.md) | [补丁记录](../vendor/FOLIO-PATCHES.md) |

## 历史记录

追溯当时的取舍、提交和验收结果时，查阅[架构重构](history/ARCHITECTURE_REFACTOR_PLAN.md)、[大文件拆分](history/OVERSIZED_FILE_SPLIT_PROGRESS.md)和 [SVG、图谱、属性拆分](history/CRATE_EXTRACTION_PLAN.md)。当前职责以[架构指南](../ARCHITECTURE.md)为准。

新增文档时，用户操作放在 `guide/`，开发和验收放在 `development/`，测量方法与数据一起放在 `benchmarks/`。模块自己的接口和扩展说明留在模块目录，在这里链接。一次性交接完成后，保留可复用的结论，移除临时指令。
