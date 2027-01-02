# Folio 隐蔽 Bug 排查经验库

本目录专门沉淀**隐蔽、难复现、强误导性或跨边界**的 Bug 复盘，按模块归档。日常一目了然的普通缺陷不收入这里。

## 模块索引

| 模块文件 | 涵盖范围 |
| --- | --- |
| [ai.md](ai.md) | AI 流式释放（`StreamPacer`）、Markdown 渐进闭合、Pi 宿主通信与中断恢复 |
| [markdown.md](markdown.md) | 可视化编辑改写无关段落、转义与公式定界符冲突、脚注污染代码 |
| [windows-gpui.md](windows-gpui.md) | Windows 平台窗口过程、GUI 子系统崩溃可观测性、DirectWrite / D3D11 与 GPUI Fork 边界 |
| [tags.md](tags.md) | 标签编辑框退场时文件树短暂展开 |
| [documents.md](documents.md) | 文档替换写入、共享正文与磁盘版本同步 |
| [latex.md](latex.md) | 子目录资源定位、修订稿表格标记与 Windows 日志 |
| [canvas.md](canvas.md) | 画布分屏同步、重命名与撤销快照 |
| [scholar.md](scholar.md) | 学术检索并发合流、取消与限流 |

> 后续遇到新模块（如 `markdown.md`、`math.md`、`canvas.md`、`rag.md`、`pdf.md`）的典型隐蔽故障时，按 `src/` 与 [ARCHITECTURE.md](../../ARCHITECTURE.md) 的模块名新增文件并登记到上表。

## 记录模板

每条经验保持高信号、可检索，按以下 4 段组织：

1. **现象与误导点**：用户可见症状，以及排查时最容易把人带偏的假象。
2. **真实根因**：精确到文件、函数与触发条件（说明为什么静态/单测没拦住）。
3. **修复要点**：最小有效改动与回归测试覆盖方式。
4. **通用防线**：下次写同类代码或排查同类现象时的检查清单。
