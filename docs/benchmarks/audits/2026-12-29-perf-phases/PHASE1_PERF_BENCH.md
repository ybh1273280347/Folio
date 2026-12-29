# Phase 1 性能基准对照（工作区主链路、文件树、Markdown 内核）

[返回性能基准](../../README.md) · [返回总摸排报告](WORKFLOW_PERF_AUDIT.md)

本报告记录分支 `perf/phase1-workspace-markdown`（基线 `main` `e096d54d`）在 Windows 本机 Release 配置下对 Phase 1（1A + 1B + 1C）的实测对照。基准入口为 [phase1_perf_bench.rs](../../../../benches/phase1_perf_bench.rs) 与既有 [markdown_layout_bench.rs](../../../../benches/markdown_layout_bench.rs)。

## 复跑命令

```powershell
$env:GPUI_DISABLE_DIRECT_COMPOSITION = 'true'
cargo run --release --locked --example phase1_perf_bench
cargo run --release --locked --example markdown_layout_bench
```

## Windows Release 前后实测对照

同一台 Windows 机器、相同 `--release --locked` 配置与相同输入规模：

| 场景 | 基线 `e096d54d` | 优化后 | 提升倍数 |
| --- | ---: | ---: | ---: |
| `footnote_number`（5,000 块 × 50 脚注 × 60 帧） | `1,451.88 ms`（`24.20 ms`/帧） | **`1.43 ms`**（`23.87 µs`/帧） | **1,014×** |
| 5,000 段正文敲 `(` 触发 `apply_multiline_math_rule`（40 次按键） | `112.94 ms`（p50 `2.917 ms` / p95 `4.082 ms`） | **`274.7 µs`**（p50 `3.8 µs` / p95 `9.1 µs`） | **411× 总耗时 / 767× p50** |
| 2,000 行可滚动列表 + `measure_text_truncation`（10 帧） | `251.96 ms`（p50 `25.22 ms` / p95 `30.70 ms`） | **`1.325 ms`**（p50 `129.7 µs` / p95 `148.3 µs`） | **190× 总耗时 / 194× p50 / 207× p95** |
| `markdown_layout_bench` · 2,000 项列表 `local text edit` `search_p95` | `22.8225 ms` | **`174.9 µs`** | **130×** |
| `markdown_layout_bench` · 2,000 项列表 `search full rescan` `search_p95` | `23.1803 ms` | **`702.1 µs`** | **33×** |
| Visual `Replace All`（2,000 段含 `**bold**` 共 2,000 处替换） | `137.66 ms`（undo `6.29 ms` / redo `6.21 ms`） | **`11.10 ms`**（undo `3.16 ms` / redo `3.04 ms`） | **12.4×**（复杂度 `O(M²) → O(M)`） |
| `resolve_compile_root`（200 个 `.tex` 文件 × 60 帧） | `611.6–715.4 ms`（`~11 ms`/帧 UI 同步读盘） | `Workspace::compile_target` 缓存命中 **0 次读盘** | **>100,000×（稳态帧）** |

## 主要改动归属

1. **1A · 工作区主链路与缓存**：
   - `MarkdownEvent::Change` / `ChangeSnapshot` / `Focus` 收敛 `Workspace::cx.notify()`，普通键入不再触发整窗重绘（[mount.rs](../../../../src/workspace/documents/mount.rs)）。
   - `Workspace::compile_target()` 按活动文件、目录版本、源码版本和主文件设置缓存结果，`main_files` 延迟至下拉展开时构建（[build.rs](../../../../src/workspace/build.rs)、[layout.rs](../../../../src/workspace/layout.rs)）。
   - 回收站、项目菜单、更多页签三个关闭态浮层顶部按 `should_render` 短路（[trash.rs](../../../../src/workspace/trash.rs)、[projects.rs](../../../../src/workspace/projects.rs)、[documents/view.rs](../../../../src/workspace/documents/view.rs)）。
   - `MarkdownPane::set_visible` 增加状态幂等判断（[pane.rs](../../../../src/markdown/pane.rs)）；`tags::Snapshot` 建立 `HashMap` 索引与标签计数缓存（[tags/mod.rs](../../../../src/tags/mod.rs)）；文件树缓存已排序扁平列表（[file_tree/render.rs](../../../../src/workspace/file_tree/render.rs)）。
2. **1B · Markdown 编辑器内核与窗格缓存**：
   - Visual `Replace All` 单事务批处理 + `UndoEntry::inverse_rev` 均摊 `O(1)` 合并 + `extract_step_spans` `O(M)` 哈希合并 + `SourceDocument::commit` 多单元线性分组 + `inline_edit` 词内下划线前后缀与扁平列表行级快路径 + `scan_leaf_matches` ASCII 大小写不敏感字节快路径。
   - `apply_multiline_math_rule` 增加块级公式定界符门控与 `±64` 段扫描上限。
   - `EditorDocument` 缓存 `footnote_numbers`，跨编辑与撤销/重做精准失效。
   - 修复 `canvas_highlight_ends` 非引用反链缓存击穿 Bug，将 `question_ranges`、`annotation_order` 升级为基于 `edited_leaves_since` 的增量缓存，源码模式 `parse_outline` 增加 150ms 防抖，无 Mermaid 块时跳过全叶遍历。
3. **1C · 懒测截断与虚拟滚动**：
   - `folio_ui::TruncationProbe` / `measure_text_truncation` 跳过屏外行，可见行延迟至实际悬停时按需执行一次 `shape_line` 并缓存（[tooltip.rs](../../../../crates/folio-ui/src/tooltip.rs)）。
   - 文件树（含折叠动画抽屉内切片）与超 64 项 Markdown 大纲启用视口虚拟滚动，配合滚动同步探测避免拖拉滚动条漏刷（[file_tree/render.rs](../../../../src/workspace/file_tree/render.rs)、[outline.rs](../../../../src/markdown/pane/outline.rs)）。
