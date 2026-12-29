# Phase 5 · 文档数据库、知识图谱、LaTeX/SyncTeX 与跨模块底座性能对照

分支 `perf/phase5-db-graph-latex-infra` 从本地 `main@c3e2c1c6` 分出。先提交 [基准入口](../../../../benches/phase5_perf_bench.rs) `295569b9` 采集基线，再依次完成 5A `9125c074`（文档数据库施瓦茨排序、选区零克隆与 `anchors` 有界淘汰、单文件增量刷新与后台冷扫）、5B `80aa088f`（图谱视口裁剪、缓存点阵、网格标签避让、边命中 AABB 粗排、Barnes-Hut 四叉树布局与 >160 节点后台预热）、5C `1a8365ce`（`Arc<ProjectIndex>` 共享、按行切片补全、无正则防抖折叠、宏展开与磁盘探测缓存、SyncTeX 带缓冲解析/2-slot LRU 缓存/栈上零堆分配记录/单遍多行跳转与缓存反向检索）以及 5D `4e45b35b`（统一 `.folio/metadata.sqlite3` WAL 连接池与连接期一次 DDL、防抖后台会话落盘与退出同步刷盘、文件树本地增量变更与 `SelfEchoTracker` 自回声消除）。未合并 `main`（等待桌面端到端验收通过后再合入）。

## 复跑与口径

在 Windows 同一台机器、同一仓库根目录执行。基线在 `295569b9` 运行，终版在 `4e45b35b` 单轮重跑完整组。编译为仓库 Release（`opt-level = 2`、`codegen-units = 16`、`--locked`、`-j 4`）。计时为单进程墙钟，未固定 CPU 频率。P50/P95 按排序后下标 `floor(n × p)` 取值。下表耗时格式为 **累计 ／ 均值 ／ P50、P95**，倍数按累计耗时计算（特别注明按 P50 计算的项除外）。

```powershell
$env:GPUI_DISABLE_DIRECT_COMPOSITION = 'true'
cargo build --locked --release -j 4 --example phase5_perf_bench
# 完整 CPU 组（5A + 5B + 5C + 5D）与 GPUI 原生绘制组（5A 10k Ctrl+A + 5B 1000 节点缩放图谱）
& target/release/examples/phase5_perf_bench.exe
& target/release/examples/phase5_perf_bench.exe frames
```

## 5A · 文档数据库（`.base`）

排序样例为 **10,000 条** 文档行；扫描样例为 **1,000 篇** 含 Frontmatter 的 Markdown（每篇含正文，单文件刷新样例模拟编辑 1 篇后刷新）；GPUI 绘制样例为 **960×720** 窗口内 10,000 行全选（`Ctrl+A`）连续滚动 20 帧并记录表头锚点表 `anchors_len`。

| 操作 | 次数 | 基线 (`295569b9`) | 终版 (`4e45b35b`) | 前后比 |
|---|---:|---:|---:|---:|
| `5a_query_default_sort_10k`（默认排序 10k 行） | 5 | 962.22 ms / 192.44 ms / 190.09 ms、206.09 ms | 14.65 ms / 2.93 ms / 2.89 ms、3.44 ms | **65.7×** |
| `5a_query_multi_sort_10k`（多列复合排序 10k 行） | 5 | 394.24 ms / 78.85 ms / 77.87 ms、82.65 ms | 42.99 ms / 8.60 ms / 8.27 ms、9.72 ms | **9.17×** |
| `5a_scan_cold_1000_md`（1,000 篇冷扫） | 3 | 597.80 ms / 199.27 ms / 193.21 ms、245.24 ms | 422.79 ms / 140.93 ms / 135.78 ms、169.23 ms | **1.41×**（且移出 UI 线程） |
| `5a_scan_warm_1000_md`（1,000 篇热扫） | 5 | 224.52 ms / 44.90 ms / 45.48 ms、55.12 ms | 185.56 ms / 37.11 ms / 37.66 ms、39.07 ms | **1.21×**（且移出 UI 线程） |
| `5a_single_file_edit_refresh_1000`（单文件改属性刷新） | 5 | 264.99 ms / 53.00 ms / 55.62 ms、58.05 ms | 186.4 µs / 37.3 µs / 31.9 µs、60.7 µs | **1,422×** |
| `5a_gpui_db_ctrl_a_frames`（10k 行全选滚动 20 帧） | 20 | 2.524 s / 126.18 ms / 125.53 ms、162.42 ms（`anchors_len=1366`） | 262.64 ms / 13.13 ms / 12.70 ms、17.66 ms（`anchors_len=406`） | **9.61×**（锚点 **−70.3%** 且有界） |

要点与取舍：
- **施瓦茨排序与本地日期缓存**：`execute_query` 预计算每行排序键（默认排序直接比较原始 `i64` 时间戳与 `to_lowercase` 缓存键，消除 `O(N log N)` 次 `chrono::Local` 时区转换）；`LocalDateCache` 在单次查询内复用今天日期。
- **零克隆选区拖拽载荷与 `anchors` 帧内清理**：`DatabaseRowDrag` 仅存 `{ anchor_path, use_selection, count }`，消除每可见行 `O(V × S)` 克隆 `selected_paths_in_order()`；每帧渲染仅保留当前可见行对应锚点并按上限清理，根除 `self.anchors` 随滚动只增不减的泄漏。
- **后台冷扫 + 前缀流式读取 + 单文件增量更新**：冷打开改由 `background_executor` 异步扫描并用 `scan_epoch` 丢弃过期结果；冷读 `.md` 仅顺序读取 Frontmatter 头部（到闭合 `---` 为止）而非整篇正文；单元格/Frontmatter 修改改走 `refresh_single_row` 原地增量更新。

## 5B · 知识图谱（Graph）

图谱样例为 **1,000 节点、3,000 条边**、10 个密集簇。GPUI 绘制组在 **960×720** 窗口内缩放至 `zoom >= 1.1`（开启背景点阵且约 85% 节点位于视口外）连续绘制 20 帧。

| 操作 | 次数 | 基线 (`295569b9`) | 终版 (`4e45b35b`) | 前后比 |
|---|---:|---:|---:|---:|
| `5b_layout_init_1000_clustered`（1k 节点打开初始化） | 3 | 258.88 ms / 86.29 ms / 85.41 ms、90.61 ms | 288.3 µs / 96.1 µs / 89.5 µs、111.2 µs | **898×**（>160 节点后台预热） |
| `5b_layout_step_1000_clustered`（单步力导模拟） | 30 | 62.47 ms / 2.08 ms / 1.89 ms、3.18 ms | 33.62 ms / 1.12 ms / 1.12 ms、1.25 ms | **1.86×**（P95 **2.55×**） |
| `5b_edge_hit_test_3000`（3,000 边鼠标命中检测） | 50 | 54.21 ms / 1.084 ms / 950.2 µs、1.692 ms | 5.752 ms / 115.0 µs / 117.7 µs、138.8 µs | **9.42×** |
| `5b_gpui_graph_zoomed_frames`（缩放态 20 帧绘制） | 20 | 769.59 ms / 38.48 ms / 38.48 ms、42.34 ms | 258.90 ms / 12.94 ms / 12.97 ms、15.02 ms | **2.97×**（26 → 77 FPS） |
| `5b_gpui_graph_mouse_move_50`（窗口内 50 次悬停派发） | 50 | 2.414 ms / 48.3 µs / 12.5 µs、61.2 µs | 7.008 ms / 140.2 µs / 117.4 µs、218.5 µs\* | 见下\* |

> \* `5b_gpui_graph_mouse_move_50` 差异源自初始化策略变化：基线在 `set_snapshot` 内同步跑完 48 步预热（节点已大幅散开至视口外），而终版对 >160 节点改为异步后台预热，在基准紧随的几毫秒内节点仍位于初始紧凑圆盘中，使 50 次鼠标扫描连续穿越密集边区并实际命中边检测路径（均值 140.2 µs ≈ `5b_edge_hit_test_3000` 的 115 µs + GPUI 事件派发开销，仅为 60 FPS 帧预算的 0.8%）。同构收敛图上的纯边命中检测 `5b_edge_hit_test_3000` 实测提升 **9.42×**。

要点与取舍：
- **视口裁剪 + 二次贝塞尔原生曲线 + 行合并点阵缓存**：使用 Liang-Barsky 线段矩形相交与世界坐标视口包围盒剔除屏外边/节点/标签；二次贝塞尔改用 `PathBuilder::curve_to` 避免手工 14 段细分；背景点阵按行合批缓存；标签碰撞检测从 `O(N²)` 改为二维屏幕网格避让，并缓存已塑形 `ShapedLine`（按 `(font_size, text, color)` 复用，限额 2,048 项）。
- **边命中 AABB 粗排 + 平方距离**：`hit_test_edge` 先计算控制点包围盒与光标容差盒快速排除，细测阶段全用平方距离避免重复 `hypot`。
- **Barnes-Hut 四叉树 + 缓冲复用 + 分级预热**：`folio-graph` 斥力在 `>64` 节点启用 Barnes-Hut（`theta = 0.75`）并复用四叉树节点与力向量缓冲；`<=160` 节点保持同步预热，`>160` 节点移交后台线程预热（用 `layout_epoch` 防止拖曳或切图时旧结果覆盖）。

## 5C · LaTeX 编辑与 SyncTeX

编辑样例为 **5,000 行** 多节 LaTeX 文档（300 条 `\label`、200 条 `\cite`、60 条嵌套 `\newcommand` 宏）；SyncTeX 样例为 **2.81 MB** 的 `.synctex.gz`（含 45 页、40,500 条记录与 `Content:` 之后的延迟 `Input:` 节点），测试 20 行多行选区正向跳转（冷/热）、反向定位与 60 节目录页码解析。

| 操作 | 次数 | 基线 (`295569b9`) | 终版 (`4e45b35b`) | 前后比 |
|---|---:|---:|---:|---:|
| `5c_folding_5000_lines`（5k 行折叠区间计算） | 10 | 22.43 ms / 2.24 ms / 2.16 ms、3.71 ms | 7.15 ms / 715.0 µs / 712.7 µs、814.7 µs | **3.14×** |
| `5c_completion_5000_lines`（5k 行补全候选） | 50 | 32.66 ms / 653.3 µs / 579.8 µs、1.188 ms | 6.05 ms / 121.0 µs / 98.0 µs、159.2 µs | **5.40×** |
| `5c_macro_expand_60x60`（60 宏 × 60 公式展开） | 5 | 1.623 ms / 324.6 µs / 273.3 µs、493.5 µs | 267.4 µs / 53.5 µs / **6.1 µs**、243.9 µs | **6.07×**（稳态 P50 **44.8×**） |
| `5c_synctex_gz_forward_20lines_cold`（20 行选区冷跳转） | 3 | 6.631 s / 2.210 s / 2.031 s、2.589 s | 80.18 ms / 26.73 ms / 26.89 ms、26.91 ms | **82.7×** |
| `5c_synctex_gz_forward_20lines_warm`（20 行选区热跳转） | 10 | 19.068 s / 1.907 s / 1.897 s、2.023 s | 53.90 ms / 5.39 ms / 4.89 ms、10.10 ms | **353.8×** |
| `5c_synctex_gz_inverse_warm`（PDF 点击反向跳转） | 10 | 1.068 s / 106.75 ms / 104.44 ms、127.23 ms | 5.35 ms / 534.8 µs / 441.1 µs、1.23 ms | **199.6×** |
| `5c_synctex_gz_heading_pages`（60 节页码解析） | 5 | 136.63 ms / 27.33 ms / 27.59 ms、33.28 ms | 50.43 ms / 10.09 ms / 10.21 ms、10.64 ms | **2.71×** |

要点与取舍：
- **`Arc<ProjectIndex>` 共享与按行切片**：`LatexSession` / `LatexLspProvider` 改用 `Arc<ProjectIndex>` 与 `Arc<Vec<String>>`，消除逐键全库克隆；补全、悬浮与跳转定义通过 Rope 仅取当前行及少量邻行切片，消除 3 次整篇 `Rope -> String`；折叠改用无正则字节扫描并 120 ms 防抖；导航抽屉关闭时彻底短路大纲/结构树重建。
- **Ctrl+Hover 与公式弹窗缓存**：`MacroExpanderCache` 与图片磁盘探测缓存按 `(index_version, formula/path)` 复用结果，切项目时清空。
- **SyncTeX 内存解析、2-slot LRU 与栈上记录**：`.synctex.gz` 用 `BufReader::with_capacity(64 KiB)` 单遍解析为 `Arc<ParsedSyncTex>`，每条记录使用固定字段 `Node` 消除每行 `Vec<f64>` 堆分配；按 `(path, mtime, size)` 缓存在 2-slot LRU（总字节预算 ≤ 64 MiB，切项目时清空）；同时保留正文后延迟 `Input:` 节点以避免跨 `\input` 子文件失配；多行选区正向跳转改为单遍内存区间扫描（彻底消除循环拉起最多 41 次 `synctex.exe`），反向定位优先走内存缓存并在未命中时回退 `synctex.exe edit`。

## 5D · 跨模块元数据库、会话落盘与监听自回声底座（§1.3 收尾）

元数据库样例混合执行 200 次 `markdown::links`、`canvas::index`、`tags` 与 `database::store` 读写；会话样例模拟 30 次连续切标签/折叠文件夹；自回声样例模拟 10,000 路径项目下保存 64 KiB Markdown 后 200 ms `notify` 回声处理。

| 操作 | 次数 | 基线 (`295569b9`) | 终版 (`4e45b35b`) | 前后比 |
|---|---:|---:|---:|---:|
| `5d_metadata_mixed_ops_200`（跨 4 模块 200 次操作） | 3 | 1.872 s / 623.91 ms / 621.73 ms、666.55 ms | 95.33 ms / 31.78 ms / 32.33 ms、33.34 ms | **19.6×** |
| `5d_session_save_30`（30 次切标签会话持久化） | 3 | 457.38 ms / 152.46 ms / 90.09 ms、279.54 ms | 8.46 ms / 2.82 ms / 2.88 ms、3.11 ms | **54.0×** |
| `5d_self_echo_10k_paths`（10k 文件自保存 200ms 回声） | 20 | 58.60 ms / 2.93 ms / 1.75 ms、25.94 ms | 826.8 µs / 41.3 µs / 36.3 µs、80.3 µs | **70.9×** |

要点与取舍：
- **统一 WAL 元数据库连接池（[storage.rs](../../../../src/storage.rs)）**：`canvas::index`、`markdown::links`、`tags`（含 `tags::agent`）、`database::store`、`rag::project_index` 与 `graph::project` 全部收敛至 `with_metadata_db`；4-slot LRU、WAL + `synchronous=NORMAL` + `busy_timeout=5000ms` + 连接期按位掩码运行一次 DDL；长磁盘遍历（`tags::scan`、`database::scan_workspace`、`markdown::links::sync_project_markdown_stamps`）提前释放连接锁；切换/移除项目、60 s 空闲回收、关窗及 `on_app_quit` 自动执行 `PRAGMA wal_checkpoint(TRUNCATE)` 并释放 Windows 文件句柄。
- **防抖合并会话落盘**：`remember_session` 仅将最新会话压入内存队列（零 UI 线程文件锁/JSON 写入），由 `poll()` 在 250 ms 无新变更后投递后台线程合并落盘；开新窗口、关窗与 `on_app_quit` 同步 `flush_pending_workspace_sessions()` 保证状态零丢失。
- **文件树增量更新与 `SelfEchoTracker`（[self_echo.rs](../../../../src/workspace/documents/self_echo.rs)）**：本地新建/重命名/移动文件与文件夹直接增量维护有序 `FileTree` 列表，消除同步全库 `list_project`；本地写盘与树变更记录 `(mtime_ns, size)` / 存在性快照，200 ms `notify` 批到达时逐项核对精确元数据戳后短路自回声，且并发外部改动因戳失配绝不误吞；`refresh_files` 将 `previous: BTreeSet` 移入 `if refresh_tree` 并对外部单文件改动改调 `mark_database_file_dirty`。

## 验证命令与当前边界

```powershell
cargo check --locked --bin folio-gpui-prototype -j 4
cargo test --locked --test architecture_boundaries -j 4
cargo test --manifest-path crates/folio-graph/Cargo.toml --target-dir target --offline -j 4
cargo test --manifest-path crates/folio-latex-core/Cargo.toml --target-dir target --offline -j 4
cargo test --locked --bin folio-gpui-prototype -j 4 -- storage:: tags:: canvas::index:: markdown::links:: database:: graph:: trash:: self_echo:: incremental_tree_tests:: latex:: rag::
pwsh -NoProfile -File .\scripts\fast-release.ps1
pwsh -NoProfile -File .\docs\benchmarks\phase5\package.ps1
```

- **已验证**：主程序无告警编译检查、架构边界测试 2/2、`folio-graph` 4/4、`folio-latex-core` 28/28、主程序定向单测 73/73（涵盖数据库施瓦茨排序/单行刷新、图谱过滤与 Barnes-Hut 布局、SyncTeX 后置 `Input:` 与缓存正反向跳转、元数据库连接池 WAL/DDL-once/LRU 淘汰/句柄释放、会话队列合并、文件树增量排序与 `SelfEchoTracker` 并发外部编辑防误吞）以及上述完整 Release 基准对照；已构建快速测试版并生成隔离验收包 `target/phase5-acceptance/` 与 `target/phase5-acceptance.zip`（验收步骤见 [phase5/README.md](phase5/README.md)）。
- **未在本次自动执行中验证**：需真人操作的桌面 GUI 交互手感（如 600+ 行数据库连续滚轮/列宽拖拽、600+ 节点图谱拖拽/滚轮缩放/局部图谱联动、真实 TeX Live / MiKTeX 编译产出 `.synctex.gz` 后的跨 `\input` 正反向跳转高亮、以及多窗口同时打开同一项目下的会话并发落盘与外部工具同时修改同一文件时的冲突提示）。
