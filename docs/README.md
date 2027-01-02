# Folio 文档

| 要做什么 | 从这里开始 |
| --- | --- |
| 使用 Folio | [功能、快捷键和数据位置](../README.md) · [Markdown 写作](guide/FOLIO_MARKDOWN.md) · [公式支持范围](guide/LATEX_SUPPORT_BOUNDARIES.md) |
| 本地运行或发布 | [Windows 环境与构建](development/workflow/build.md) · [正式发布](development/workflow/build.md#正式发布) |
| 修改代码 | [模块归属与数据流](../ARCHITECTURE.md) · [仓库约定](../AGENTS.md) · [按模块验证](development/workflow/verification.md) |
| 排查问题 | [按症状查历史故障](bugs/README.md) · [内存与资源回收](development/guidelines/MemoryExperience.md) · [性能基准](benchmarks/README.md) |

## 按模块深入

| 模块 | 实现与约定 | 验收、路线图或基准 |
| --- | --- | --- |
| 文档与 Markdown | [编辑器内核](../crates/folio-markdown-editor/README.md) · [源码与快照](development/modules/MARKDOWN_SOURCE.md) | [保存、批注与大纲](development/acceptance/DOCUMENT_LIFECYCLE_ACCEPTANCE.md) · [卡片笔记路线图](development/roadmap/CARD_NOTES_ROADMAP.md) · [编辑样例](fixtures/) |
| LaTeX | [编译诊断与 SyncTeX](../crates/folio-latex-core/README.md) · [扩展公式语法](development/modules/LATEX_EXTENSION_GUIDE.md) | [验收手册](development/acceptance/FOLIO_LATEX_ACCEPTANCE_SPEC.md) |
| 原生画布 | [当前模块分工](../ARCHITECTURE.md#修改原生知识画布) | [AI 接入路线图](development/roadmap/CANVAS_AI_ROADMAP.md) |
| 数据库 | [无头内核](../crates/folio-database/src/lib.rs) · [多视图拓展指南](development/modules/DATABASE_MULTIVIEW_GUIDE.md) | [模块边界](../ARCHITECTURE.md) |
| 界面与交互 | [UI/UX 设计准则](development/guidelines/UI_UX_DESIGN.md) · [前端经验](development/guidelines/FrontExperience.md) · [共享组件](../crates/folio-ui/README.md) | [Windows 帧调度](benchmarks/windows-frames/README.md) |
| AI 助手 | [Pi 宿主、工具与打包](../pi-host/README.md) | [Pi 启动优化基准](benchmarks/audits/2026-12-30-pi-startup/PI_STARTUP_BENCHMARK.md) · [Pi 工具原生化报告](benchmarks/audits/2026-12-30-pi-native-tools/REPORT.md) · [流式 Markdown](benchmarks/STREAMED_CODE_BENCH.md) |
| GPUI 依赖 | [Fork 补丁流程](development/workflow/GPUI-FORK-PATCHING.md) · [维护边界](../vendor/GPUI-1.0-MAINTENANCE.md) | [补丁记录](../vendor/FOLIO-PATCHES.md) |

## 历史记录

追溯当时的取舍、提交、阶段计划和交接结论时，查阅 `history/`：

- 架构与拆分：[架构重构](history/ARCHITECTURE_REFACTOR_PLAN.md) · [大文件拆分](history/OVERSIZED_FILE_SPLIT_PROGRESS.md) · [SVG、图谱、属性拆分](history/CRATE_EXTRACTION_PLAN.md)
- 已完成专项计划与交接：[画布 Boundless 定稿方案](history/CANVAS_BOUNDLESS_PLAN.md) · [LaTeX 演进计划](history/FOLIO_LATEX_PLAN.md) · [Pi 启动优化交接](history/PI_STARTUP_HANDOFF.md) · [Pi 工具原生化交接](history/PI_NATIVE_TOOLS_HANDOFF.md)

当前职责以[架构指南](../ARCHITECTURE.md)为准。

## 目录约定

- `guide/`：面向用户的写作与功能说明
- `development/`：活跃开发文档，下分 `workflow/`（构建/验证/Fork 流程）、`guidelines/`（前端与内存经验）、`modules/`（子系统实现与扩展）、`acceptance/`（可复用验收手册）、`roadmap/`（待实施规划）
- `bugs/`：隐蔽故障排查经验库
- `benchmarks/`：可复跑微基准；带日期的专项性能审计归档在 `benchmarks/audits/`
- `fixtures/`：测试与验收样例
- `history/`：已完成或已暂缓的阶段计划与交接记录

模块自己的接口和扩展说明留在模块目录，在这里链接。
