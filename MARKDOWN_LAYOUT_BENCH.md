# Folio Markdown Layout Benchmark

本报告记录 Folio 对照 nsh 相关性能 PR 的适配结果。benchmark 只启动 Folio 自己的 `markdown_layout_bench`，不运行 vendor 测试。

## 运行方式

```text
cargo check --locked --bin folio-gpui-prototype --example markdown_layout_bench -j 8
cargo run --release --locked -j 8 --example markdown_layout_bench
git diff --check
```

工作负载包含 2,000 个可换行的列表项，窗口保持隐藏但执行真实 GPUI frame。每个场景取 8 次样本，报告 p95 和 p99。`layout_leaves` 是 Folio 当前 frame 中收集到的可见布局叶子数，不等同于 Taffy 内部节点总数。

## 前后对比

基线提交是 `fa2fafe`，最终提交是 `e9ec8b3`。两次运行使用同一个 benchmark 命令和工作负载。

| 场景 | 指标 | 基线 `fa2fafe` | 最终 `e9ec8b3` | 变化 |
| --- | --- | ---: | ---: | ---: |
| search full rescan | search p95 / p99 | 1.8431 / 1.8431 ms | 0.786 / 0.786 ms | 57.3% lower |
| search full rescan | frame p95 / p99 | 3.2796 / 3.2796 ms | 2.3046 / 2.3046 ms | 29.7% lower |
| local text edit | search p95 / p99 | 1.1861 / 1.1861 ms | 0.0841 / 0.0841 ms | 92.9% lower |
| local text edit | frame p95 / p99 | 1.6002 / 1.6002 ms | 1.066 / 1.066 ms | 33.4% lower |
| local structural insert | search p95 / p99 | 1.7999 / 1.7999 ms | 0.7738 / 0.7738 ms | 57.0% lower |
| local structural insert | frame p95 / p99 | 2.2021 / 2.2021 ms | 1.6688 / 1.6688 ms | 24.2% lower |

两次运行的投影与可见布局计数保持一致，说明收益来自搜索和局部失效路径，而不是减少了 benchmark 输入。各场景的 `projection_nodes` 分别为 94、32、48，`rendered_units=2`，`layout_leaves=64`。8 次样本的 p95 与 p99 相同，结果用于方向性比较，不替代长时间分布式 profiling。

## PR 对照

### #3983 changed-block validation and cached document text

Folio 已有 `revision`、`structure_revision`、每 block 的 `block_revisions` 和 `BlockSourceCache`。普通文本编辑只重新序列化变更的顶层 block，并复用其余 block 的缓存文本。`ProjectionCache` 同样沿变更 block 的祖先路径失效。当前 benchmark 的 `changed_blocks=1`、局部编辑投影数 32，覆盖了这条路径。无需新增实现。

### #4007 delayed position shifts

Folio 的编辑位置使用稳定 `BlockId` 加 block 内 offset，顶层顺序由结构事务结束时重建的 `OrderIndex` 管理。普通文本编辑不会改写后续 block 的全局位置数组，因此不存在该 PR 所针对的后续位置平移热点。没有引入不适用的 shift table。

### #4019 top-level frame revision

已实现 `EditorDocument::frame_revision`。`structure_revision` 仍记录所有结构变化，`frame_revision` 只在根子项或顶层列表项会改变 cull unit 拓扑时递增。表格 cell、段落和其他嵌套结构变化保留现有高度更新，但不重建整篇文档的顶层 cull unit index。`BlockEditor` 和 caret reveal 的 cull 检查均改用该 revision。

### #4272 indexed readonly list source

Folio 的 Markdown 文档树不是 `ReadonlyListSource` 接口，顶层 block 和列表子项仍由文档模型持有。可见列表渲染已使用稳定的 block id、Fenwick `HeightIndex` 和固定大小 chunk，只有可见区间请求 `project_list_chunk`。因此 Folio 的对应问题由 chunk projection 覆盖，但没有伪造一个不适用于文档模型的 indexed source API。

### #4369 grouped key matching

Folio 没有 nsh `Each` 的 keyed-list diff 实现。列表投影直接按稳定 `BlockId` 和可见 range 生成 chunk，避免对屏外行做匹配和渲染。该路径没有独立的全量 key matching 扫描可移植，当前 benchmark 的 `rendered_units=2` 和 `layout_leaves=64` 是可见区间证据。

### #4787 long Each list scans

已在 vendored Markdown editor 中加入 range-keyed list chunk cache。长列表的可见单元只投影请求 range，chunk 随所属顶层 block 失效，cull 使用 `HeightIndex` 定位可见区间。benchmark 使用 2,000 行列表，局部编辑只产生一个变更 block，投影和可见布局计数没有随总行数增长。

### #5017 rope search and line-local rescan

Folio 的 block 文本是独立 `String`，没有 nsh 的 rope 和 regex HIR。已按 Folio 边界实现等价的 block-local search cache，缓存 query、选项、document revision、structure revision、稳定 leaf 顺序和每个 leaf 的 match ranges。普通编辑通过 `edited_leaves_since` 只重扫变更 leaf，结构变化或历史溢出才回退整棵文档扫描。局部文本编辑 search p95 从 1.1861 ms 降至 84.1 µs。

### #5044 relayout boundaries

Folio 已经避免对屏外 block 做 projection，并让 `HeightIndex` 只更新已测量 unit。更底层的 GPUI Taffy dirty propagation 仍会由 `TaffyTree::mark_dirty`、`set_style` 和 `set_children` 沿父链传播。该 API 的父节点缓存是私有实现，GPUI wrapper 无法安全截断到 scroll、clip 或 flex 边界。完整移植需要维护 Taffy fork 及其 boundary relayout pass，本次没有提交无法证明正确的伪优化。benchmark 中的 `layout_leaves` 不能证明 Taffy 内部 dirty ancestor 数量。

## 验证结果

`cargo check --locked --bin folio-gpui-prototype --example markdown_layout_bench -j 8` 通过。仓库已有 `src/workspace.rs` 的 `StyledExt` unused warning。最终 benchmark 通过。按要求没有运行任何 test，也没有运行 vendor 单测。未验证真实桌面窗口中的 Taffy 节点总数和长时间帧分布。
