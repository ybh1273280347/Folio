# Phase 4 · 知识库（RAG）与 AI 流式长对话性能对照

分支 `perf/phase4-rag-ai` 从本地 `main@5fb12376` 分出。先提交 [基准入口](../../../../benches/phase4_perf_bench.rs) `925af3ad` 采集基线，再依次完成 4A `8bed7b0d`（RAG 存储原地无损迁移、部分索引、CJK 短词 FTS5、PDF 摘要与批量同步）、4B `07d51e77`（打包阴影块 `f32` 向量缓存、零小堆去重、草稿轻量分块与 BPE 冗余消除）、4C `9c6afc57`（AI 长对话虚拟化、样式/预览/参数缓存、`StreamingMath` 稳定块检查点与思考流分段裁剪）以及非测试告警清理与前缀等价测试 `0ef61c7b`。未合并 `main`（等待桌面端到端验收通过后再合入）。

## 复跑与口径

在 Windows 同一台机器、同一仓库根目录使用 PowerShell 7。基线在 `925af3ad` 运行，终版在 `0ef61c7b` 单轮重跑完整组。编译为仓库 Release（`opt-level = 2`、`codegen-units = 16`、`--locked`、`-j 4`）。RAG 合成样例为 **250 篇文档 × 20 块 = 5,000 chunk**、1024 维 `f32` 向量（20 MiB 原始向量，含 50 篇 PDF 与 200 篇 Markdown，固定 `XorShift64` 种子）。计时为单进程墙钟，未固定 CPU 频率。P50/P95 按排序后下标 `floor(n × p)` 取值。下表耗时格式为 **累计 ／ 均值 ／ P50、P95**，倍数按累计耗时计算（特别注明按 P50 计算的项除外）。

```powershell
$env:GPUI_DISABLE_DIRECT_COMPOSITION = 'true'
cargo build --locked --release -j 4 --example phase4_perf_bench --example streamed_code_bench
# 完整 CPU 组（4A + 4B + 4C）与 GPUI 120 轮绘制组
& target/release/examples/phase4_perf_bench.exe
& target/release/examples/phase4_perf_bench.exe frames
# 开放代码围栏流式回归校验
& target/release/examples/streamed_code_bench.exe --verify
& target/release/examples/streamed_code_bench.exe --costs
```

## 4A · RAG 存储、部分索引、短词检索与批量同步

5,000 chunk 全量已向量化（0 条待嵌入）。`4a_short_cjk_2char` 查询 `"矩阵"`（故意覆盖 20% 语料即 1,000 个 chunk），`4a_short_cjk_1char` 查询 `"栈"`，`4a_long_fts` 查询 `"互补松弛条件"`，`4a_prune_orphans_10docs` 替换 10 篇文档哈希并清理孤儿向量（首轮删 200 条向量、后两轮各删 10 条），`4a_upsert_200_docs` 为新建库写入 200 篇文档（基线逐篇独立事务，4A 按 64 篇分批事务）。

| 操作 | 次数 | 基线 (`925af3ad`) | 终版 (`0ef61c7b`) | 前后比 |
|---|---:|---:|---:|---:|
| `4a_pending_zero`（0 待嵌入） | 3 | 41.858 s / 13.953 s / 12.783 s、18.500 s | 60.4 µs / 20.1 µs / 17.0 µs、27.2 µs | **693,012×** |
| `4a_stats` | 5 | 100.731 ms / 20.146 ms / 18.404 ms、29.534 ms | 6.149 ms / 1.230 ms / 1.130 ms、2.015 ms | **16.4×** |
| `4a_short_cjk_1char` (`"栈"`) | 10 | 288.006 ms / 28.801 ms / 29.451 ms、32.695 ms | 3.290 ms / 329.0 µs / 264.2 µs、608.4 µs | **87.5×** |
| `4a_short_cjk_2char` (`"矩阵"`, 20% 命中) | 10 | 421.739 ms / 42.174 ms / 42.362 ms、48.912 ms | 110.178 ms / 11.018 ms / 10.588 ms、15.320 ms | **3.83×** |
| `4a_long_fts` (`"互补松弛条件"`) | 20 | 191.682 ms / 9.584 ms / 9.406 ms、15.178 ms | 167.538 ms / 8.377 ms / 7.855 ms、14.012 ms | **1.14×** |
| `4a_prune_orphans_10docs` | 3 | 111.545 ms / 37.182 ms / 46.048 ms、53.935 ms | 84.821 ms / 28.274 ms / 9.478 ms、71.013 ms | 1.32×（P50 **4.86×**） |
| `4a_upsert_200_docs`（64/批） | 3 | 500.477 ms / 166.826 ms / 152.209 ms、221.691 ms | 172.466 ms / 57.489 ms / 59.195 ms、59.227 ms | **2.90×** |
| `fixture_db_bytes` | 1 | 37,347,328 B（35.62 MiB） | 34,267,136 B（32.68 MiB） | **−8.2%** |

要点与取舍：
- **原地无损迁移（v1 → v2）**：在 `PRAGMA foreign_keys = OFF` 保护的 `IMMEDIATE` 事务内，收窄 `chunks_au` 为 `AFTER UPDATE OF chunk_text, heading_path`、新增 `chunks.has_vector` + 部分索引 `idx_chunks_pending` + 覆盖索引 `idx_chunks_hash(content_hash, has_vector)` 并从 `chunks_vec` 单次顺序回填、重建 `contents` 去掉从未被读取的死列 `raw_text` 并加入 `total_pages`/`missing_pages`、创建并回填无正文 CJK 短词表 `chunks_short_fts`（`content='', contentless_delete=1`），**完整保留已有 `chunks_vec` 向量**。
- **消除搜索期全库 `pages_text.json` 读取**：`ProjectIndex::search` 返回是否执行了首次建索引，`workspace/tools/rag.rs` 仅在首次建索引时发布 `snapshot()`；同时 `pdf_library_items()` 直接读取 `contents` 持久化页数摘要，并在 `ocr::write_pages_cache` 写入轻量 `summary.json` 兜底旧缓存，消除批量 OCR 期间的 `O(N_pdfs²)` 磁盘 JSON 解析。
- **`sync_project` 消除循环内 `O(N²)` `active_documents()`**：改为查询已加载快照或批内点查 `has_active_document_hash`，并按 64 篇分批提交事务。

## 4B · 向量缓存、去重、草稿检索与 Token 分块

| 操作 | 次数 | 基线 (`925af3ad`) | 终版 (`0ef61c7b`) | 前后比 |
|---|---:|---:|---:|---:|
| `4b_vec_search_cold`（首次冷载） | 1 | 48.034 ms | 39.532 ms（Top1 一致：`id=3672`, `0.105007`） | **1.22×** |
| `4b_vec_search_warm`（5k × 1024d） | 10 | 423.866 ms / 42.387 ms / 45.537 ms、51.066 ms | 17.360 ms / 1.736 ms / 1.726 ms、2.013 ms | **24.4×** |
| `4b_near_dup_100x20`（独立 API） | 10 | 1.350 s / 134.993 ms / 136.112 ms、182.846 ms | 350.047 ms / 35.005 ms / 33.359 ms、41.331 ms | **3.86×** |
| `4b_near_dup_precomputed_100x20`（`collapse_and_format` 路径） | 10 | 1.350 s / 134.993 ms / 136.112 ms、182.846 ms | 24.874 ms / 2.487 ms / 2.359 ms、3.238 ms | **54.3×** |
| `4b_dirty_search_5x20kb`（5×20 KB 未保存草稿） | 10 | 1.050 s / 105.018 ms / 43.532 ms、643.151 ms | 9.031 ms / 903.1 µs / 888.6 µs、1.629 ms | **116.3×** |
| `4b_chunk_100kb_md`（100 KB 中英混排） | 5 | 319.298 ms / 63.860 ms / 64.452 ms、76.515 ms | 439.017 ms / 87.803 ms / **18.353 ms**、366.845 ms* | 稳态 P50 **3.51×** |

> \* `4b_chunk_100kb_md` 终版第 1 次采样（366.8 ms）包含了全局 Qwen3 分词器 `OnceLock` 的一次性冷初始化：基线中该初始化已在前一项 `4b_dirty_search_5x20kb`（P95 643 ms）中被触发，而优化后 `4b_dirty_search` 完全不再调用 BPE，将首次加载延迟到了真正做索引分块时。去除一次性冷初始化后的稳态 P50 为 **64.45 ms → 18.35 ms（3.51×）**。

要点与取舍：
- **单项目 `f32` 扁平向量缓存（[vec_cache.rs](../../../../crates/folio-rag/src/vec_cache.rs)）**：直接顺序读取 `sqlite-vec` 打包阴影表 `chunks_vec_chunks` + `chunks_vec_vector_chunks00`（绕开 `vec0_get_vector_data` 逐行 `sqlite3_blob_open` 爬 4 MiB 溢出链导致的 6.5 s 冷载陷阱），按 `meta.vec_revision` 同步，支持 `std::thread::scope` 多核 8 路展开点积与过滤检索；硬上限 **256 MiB**（超限自动回退 `sqlite-vec`），并在切换项目、`disable_kb`、重建索引或 5 分钟空闲后释放。同时 `candidate_vectors`（MMR 重排）在缓存命中时直接零 SQL 读取。
- **去重零小堆分配**：`TrigramFingerprint` 将 3 个 Unicode 标量值（各 ≤ 21 位）打包进单个 63 位 `u64` 有序去重 `Vec`，按长度上界剪枝并双指针归并求 Jaccard，`collapse_and_format` 为已选结果缓存指纹不再重复构建。
- **草稿轻量检索与分块**：`search_dirty_buffers` 先做整文词项预检，再走零 BPE 的 `chunk_text_document_lexical`（保留标题面包屑与精确行号）；`split_token_chunks` 在距 `HARD_MAX_TOKENS` 有 24 token 安全余量时跳过冗余 BPE 重编码，接近上限时改用 UTF-8 字符边界二分缩容。

## 4C · AI 流式长对话、公式检查点与思考流

CPU 组输入为 14,751 字节含 28 节中英文推导、行内代码、`\(...\)` / `\[...\]` 公式、GFM 表格与尾段 `**...**` 加粗的 Markdown；解码组为 50 KB 工具输出；预览组为 120 轮 × 12 KB 历史消息。GPUI 绘制组在 **900×720 可见窗口** 内向第 120 轮连续追加 20 次 token，计每次 `window.refresh() + window.draw(cx)` CPU 耗时。

| 操作 | 次数 | 基线 (`925af3ad`) | 终版 (`0ef61c7b`) | 前后比 |
|---|---:|---:|---:|---:|
| `4c_streaming_math_append`（非开放围栏） | 120 | 470.299 ms / 3.919 ms / 3.799 ms、5.048 ms | 1.671 ms / 13.9 µs / 1.7 µs、73.2 µs | **281×** |
| `4c_pacer_bold_tail`（加粗尾段逐字流式） | 60 | 352.516 ms / 5.875 ms / 5.820 ms、7.448 ms | 254.9 µs / 4.2 µs / 3.7 µs、4.9 µs | **1,383×** |
| `4c_decode_tail_50kb`（工具解码 50 KB） | 200 | 15.507 ms / 77.5 µs / 76.8 µs、81.5 µs | 1.340 ms / 6.7 µs / 6.2 µs、7.3 µs | **11.6×** |
| `4c_preview_120x12kb`（单次全量构建对照） | 20 | 28.372 ms / 1.419 ms / 1.288 ms、2.244 ms | 3.665 ms / 183.2 µs / 135.1 µs、310.5 µs | **7.74×**（面板内再按轮次 O(1) 缓存） |
| `4c_gpui_120turns`（GPUI 原生绘制） | 20 | 227.898 ms / 11.395 ms / 11.564 ms、13.626 ms（首次采样 20.27 ms） | 24.651 ms / 1.233 ms / 1.081 ms、2.962 ms | **9.24×** |

同步复跑既有 [流式代码基准](../../STREAMED_CODE_BENCH.md) 验证无回归：
- `streamed_code_bench --verify` 通过（前置/后置引用定义、UTF-8 源码映射、拆分结束围栏）。
- `streamed_code_bench --costs`：`math_full` 2,343.28 ms（P95 23.00 ms）vs `math_stream` 16.12 ms（P95 0.302 ms），开放代码块快路径完好。

要点与取舍：
- **`StreamingMath` 稳定块检查点 + `StreamPacer` 增量更新**：在顶层闭合非延续块后的 `\n\n` 处冻结 `(stable_raw, stable_norm)`；`StreamingMath::update` 检测到稳定前缀未变时仅重规范化活跃尾段，使 `close_streaming_markdown` 变动尾部 `**` / `` ` `` 时不再整篇击穿缓存。`truncate_incomplete_table` 改为从末尾反向扫描连续 `|` 行。
- **消息流虚拟化与每帧缓存**：新增 [transcript_layout.rs](../../../../src/ai/transcript_layout.rs)（`TranscriptHeightIndex`），按 `±1.5` 视口（≥ 900 px）缓冲挂载条目、上下以 Spacer 占位，自动钉住流式活跃尾项、内联编辑项、选区/提问浮层项与平滑跳转目标项；向上滚动加载未测条目时按测量差值自动锚定滚动偏移防跳动；Minimap 与 `locate_question` 复用高度索引。缓存 `TextViewStyle`（`MdStyleKey` 命中时保持同一 `Arc` 标题闭包指针）、`ToolBlock::args_pretty()` 与轮次预览，并将复制/导出全答 `full_answer` 延迟到点击时拼接。
- **思考流分段塑形与视口裁剪**：[thinking.rs](../../../../src/ai/thinking.rs) 超过 8 KiB 后按 ~2 KiB 换行对齐分段在后台塑形，流式追加复用已完成前缀段；绘制期按 `window.content_mask().bounds` 二分裁剪，仅绘制可见行。

## 验证命令与当前边界

```powershell
cargo test --locked --test architecture_boundaries -j 4
cargo test --manifest-path crates/folio-rag/Cargo.toml --target-dir target --offline -j 4
cargo test --locked --bin folio-gpui-prototype -j 4 -- ai:: rag:: trash:: markdown::kernel_tests::
pwsh -NoProfile -File .\scripts\fast-release.ps1
pwsh -NoProfile -File .\docs\benchmarks\phase4\package.ps1
```

- **已验证**：模块边界测试 2/2、`folio-rag` 29/29（含 v1→v2 原地无损迁移、向量缓存与 `sqlite-vec` 数值一致性、草稿轻量分块、回收站软删与恢复）、主程序 `ai::` + `rag::` + `trash::` + `markdown::kernel_tests::` 60/60（含 `StreamingMath` / `StreamPacer` 全 UTF-8 前缀逐字等价校验、`ThinkingText` 分段与裁剪、`TranscriptHeightIndex` 高度和与钉住逻辑）、`streamed_code_bench --verify/--costs` 以及上述 Release 基准；已构建快速发布版并生成隔离验收包 `target/phase4-acceptance/` 与 `target/phase4-acceptance.zip`（验收步骤见 [phase4/README.md](phase4/README.md)）。
- **未在本次自动执行中验证**：需真人/真实环境操作的桌面 GUI 交互（如 60+ 轮真实会话连续滚轮上翻锚定手感、真实本地 CUDA/HTTP `llama-server` 端到端嵌入与重排测试 `live_llama_server_end_to_end`、PaddleOCR 云端精修 `live_accurate_pdf_upgrade_and_search`、以及超过 256 MiB 向量缓存上限后的 `sqlite-vec` 降级回退实测）。
