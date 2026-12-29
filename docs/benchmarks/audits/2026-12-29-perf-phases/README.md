# 2026-12-29 五阶段性能优化归档

[返回性能基准](../../README.md) · [返回文档导航](../../README.md)

本目录整合 2026-12-29 的高频工作流性能摸排报告与 Phase 1～Phase 5 五阶段优化实测对照、复跑入口及集中验收材料。

| 阶段 | 文档 | 范围 | 验收材料 |
| --- | --- | --- | --- |
| 总览 | [高频工作流全链路性能热点摸排](WORKFLOW_PERF_AUDIT.md) | 六大高频工作流热点与五阶段治理路线图 | — |
| Phase 1 | [工作区主链路、文件树、Markdown 内核](PHASE1_PERF_BENCH.md) | 工作区重绘、文件树虚拟化、Markdown 内核算法 | — |
| Phase 2 | [PDF 阅读性能对照](PHASE2_PERF_BENCH.md) | PDF 打开、搜索、页面与侧栏、拖选与光栅化 | — |
| Phase 3 | [原生知识画布性能对照](PHASE3_PERF_BENCH.md) | 命中与擦除、场景渲染、拖拽与序列化 | [phase3/README.md](phase3/README.md) |
| Phase 4 | [知识库（RAG）与 AI 流式长对话](PHASE4_PERF_BENCH.md) | 向量存储与检索、草稿同步、长对话虚拟化与流式公式 | [phase4/README.md](phase4/README.md) |
| Phase 5 | [文档数据库、知识图谱、LaTeX/SyncTeX 与跨模块底座](PHASE5_PERF_BENCH.md) | `.base` 排序与扫描、图谱裁剪与布局、SyncTeX 缓存、元数据库与文件监听 | [phase5/README.md](phase5/README.md) |

## 相关基准

- [五阶段复测与画布后续优化](FOLLOWUP.md)（固定输入、分离冷启动、可见行排版和路径准备）
- [画布历史记录](../../CANVAS_HISTORY_BENCH.md)
- [流式代码](../../STREAMED_CODE_BENCH.md)
- [Markdown 布局与滚动](../../MARKDOWN_LAYOUT_BENCH.md)

复测时记录提交、构建配置、输入规模和缓存状态。正式版性能使用 Release；历史数据只说明对应环境和样例下的结果。
