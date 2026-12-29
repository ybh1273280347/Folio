# Folio 高频用户工作流全链路性能热点摸排报告

[返回性能基准](../../README.md) · [返回文档导航](../../README.md)

> **审计基线**：分支 `main`，提交 `92624f0e`（2026-12-29）。  
> **审计范围**：以日常重度用户视角沿六大高频工作流从交互事件 / GPUI 渲染入口追踪至 Workspace、编辑/解析引擎、图形渲染与持久化存储。已排除既有基准中已完成优化的路径（`HeightIndex` 视口裁剪、`FormulaCache` 哈希、`SourceSnapshot` Rope CoW、画布 `History` 元素级写时复制、流式开放代码围栏增量高亮等）。

---

## 高频工作流热点总览

```mermaid
flowchart TD
    User["日常高频操作"] --> W1["1. 敲键盘 / 切标签 / 文件树"]
    User --> W2["2. Markdown 编辑 / 全部替换"]
    User --> W3["3. PDF 打开 / 滚动 / Ctrl+F / 划词"]
    User --> W4["4. 原生知识画布 拖拽 / 擦除 / 落笔"]
    User --> W5["5. AI 流式长对话 / 知识库 RAG"]
    User --> W6["6. 数据库 .base / 图谱 / LaTeX"]

    W1 --> H1["每键触发 Workspace::render + 同步读盘 .tex + 全量树排序与 shape_line"]
    W2 --> H2["Replace All O(M²) 撤销 + 数学规则拼全文 + 脚注 O(F×N) 遍历"]
    W3 --> H3["Ctrl+F 每匹配建 ObstacleGrid + 目录忽略 /Limits + 零虚拟化每帧重算轮廓"]
    W4 --> H4["hit_test 无 AABB 逐笔迹堆分配 + Scene::get O(N²) + 拖拽 100% 缓存失效"]
    W5 --> H5["RAG 每次同步读 200MB 向量 + 搜索解析全库 JSON + AI 对话零虚拟化与 O(L²) 解析"]
    W6 --> H6["DB 排序 O(N log N) 时区格式化 + 图谱无裁剪全量塑形 + SyncTeX 无缓存全扫描"]
```

---

## 一、全局最高频：敲键盘、切标签、文件树与工作区每帧渲染

### 1.1 每次键入无条件触发 `Workspace::render()` → 万级文件树每帧重建排序与全行 `shape_line`（100×～1000×）
- **调用链**：
  - Markdown 键入：[pane.rs](../../../../src/markdown/pane.rs#L1067) (`MarkdownEvent::ChangeSnapshot`) → [mount.rs](../../../../src/workspace/documents/mount.rs#L1439-L1537)（无条件 `cx.notify()`）→ [layout.rs](../../../../src/workspace/layout.rs#L6) → [render.rs](../../../../src/workspace/file_tree/render.rs#L37-L165)
  - 代码 / LaTeX 键入：[mount.rs](../../../../src/workspace/documents/mount.rs#L638-L660)（无条件 `cx.notify()`）
  - 文件树搜索 / 文件夹展开动画：[file_tree/mod.rs](../../../../src/workspace/file_tree/mod.rs#L135-L140)、[file_tree/render.rs](../../../../src/workspace/file_tree/render.rs#L63-L65)
- **根因**：
  1. 文档已是 dirty 状态后，后续每次按键仍触发根 `Workspace` 的 `cx.notify()`，导致全工作区每键重绘。
  2. `render_sidebar` 每帧新建 `BTreeMap` 与 `HashMap`，对全部文件路径执行 `.to_lowercase()`、按 `'/'` 拆段拼祖先路径，并用新分配的 `Vec<(u8, String, String, String)>` key 对全库执行 `sort_by_cached_key`。
  3. 文件树未虚拟化（直接 `.overflow_y_scroll()`），输入 1 个搜索字符即自动展开全库命中文件；每行挂载的 `measure_text_truncation`（[tooltip.rs](../../../../crates/folio-ui/src/tooltip.rs#L111-L141)）在 prepaint 回调中对**包括屏外行在内的每一行**再次调用 `window.text_system().shape_line(...)`。
  4. 渲染文件标签时对每行每个标签线性扫描 `self.tags.snapshot.tags.iter().find(...)`（[tags/view.rs](../../../../src/workspace/tags/view.rs#L107-L116)）。
- **规模影响**：5,000～10,000 文件仓库中，即便所有目录折叠，每次敲键仍全量小写/拆段/排序 10,000 条路径；展开目录或单字搜索时单次按键构造 7.5 万～20 万个 GPUI 元素与 1 万～2 万次 `shape_line`。
- **优化方向**：
  - 仅在 dirty / conflict / frontmatter 状态发生真实跃迁时通知 `Workspace`，将代码编辑器字数角标下沉为独立轻量观察组件。
  - 按 `(listing_revision, tag_rev, filter, query, collapsed_rev)` 缓存扁平排序行，并改用 `uniform_list` 虚拟滚动。
  - `measure_text_truncation` 改为 hover 懒测或仅对可见虚拟行做带缓存测量；在 `tags::Snapshot` 上增加 `HashMap<String, usize>` 标签索引。

### 1.2 `Workspace::render()` 每帧同步磁盘 `fs::read_to_string()` 扫描 `.tex` + 双重全库遍历（50×～500×）
- **调用链**：[layout.rs](../../../../src/workspace/layout.rs#L60-L81) (`compile_target()` + `main_files`) → [build.rs](../../../../src/workspace/build.rs#L865-L890) → [root.rs](../../../../crates/folio-latex-core/src/root.rs#L74-L126)
- **根因**：
  - 每帧遍历全库收集 `.tex` 路径两次（`compile_target` 与关闭态下拉菜单闭包捕获的 `main_files`）。
  - `resolve_compile_root` 在 UI 线程同步 `fs::read_to_string(&full)` 读活动 `.tex`；若未配置主文件、无顶层 `main.tex`/`paper.tex`/`thesis.tex`/`root.tex` 且当前活动页签为 `.pdf`/`.canvas`/`.base`/子章节 `.tex`，会**循环对项目里所有 `.tex` 文件逐个 `fs::read_to_string`**。
- **优化方向**：在 `Workspace` 缓存 `resolved_compile_target`（仅在活动标签、目录版本、主文件设置或活动 `.tex` 前导指令变更时失效），打开文件优先读内存 `DocumentBuffer`；`main_files` 延迟到下拉菜单点击时构建。

### 1.3 关闭态浮层每帧全量构造丢弃、隐藏窗格反复清缓存、同步盘 I/O 与无连接池 SQLite（10×～500×）
- **三个关闭态浮层缺顶部 `should_render` 短路**：
  - [trash.rs](../../../../src/workspace/trash.rs#L735-L765)（每帧运行两遍 `filter_trash_items` 含 `project_root.is_dir()` 磁盘 stat 与排序）、[projects.rs](../../../../src/workspace/projects.rs#L1330-L1696)、[documents/view.rs](../../../../src/workspace/documents/view.rs#L1624-L1730) 每帧完整构建元素树后在 `popover_panel` 内丢弃。
- **隐藏 Markdown 窗格每帧被清空缓存**：[layout.rs](../../../../src/workspace/layout.rs#L56-L58) → `sync_pane_visibility` → [markdown/pane.rs](../../../../src/markdown/pane.rs#L468-L477)（`MarkdownPane::set_visible` 缺少 `if self.visible == visible { return; }`，每帧反复对所有隐藏 Markdown 页签调用 `clear_projection_cache`）。
- **每次点击同步文件锁重写会话 JSON**：切标签、开关文件夹均在 UI 线程调用 `remember_session`（[projects.rs](../../../../src/workspace/projects.rs#L490-L514) → [storage.rs](../../../../src/storage.rs#L82-L109)），加锁读盘、pretty-print 整份 `collapsed_folders`、写临时文件并 rename。
- **同步全库目录遍历与自保存回声循环**：本地增删改名/文件监听事件在 UI 线程同步全量 `files::list_project`（[file_tree/operations.rs](../../../../src/workspace/file_tree/operations.rs#L423)、[lifecycle.rs](../../../../src/workspace/documents/lifecycle.rs#L186)）；800ms 自动保存 200ms 后被 `notify` 自回声触发 `refresh_files`（[documents.rs](../../../../src/workspace/documents.rs#L1572-L1740)），无条件克隆 10k 路径 `BTreeSet`、第 3 次读盘算 SHA-256，带标签文件还会触发全库已打标文件的 NTFS Handle 扫描与 UI 线程 `store.apply_scan`。
- **无连接池非 WAL SQLite + 每次调用重复 DDL**：[canvas/index.rs](../../../../src/canvas/index.rs#L17-L89)、[markdown/links.rs](../../../../src/markdown/links.rs#L760-L784)、[tags/mod.rs](../../../../src/tags/mod.rs#L138-L188) 每次切页、打开文件或自动保存都在 UI 线程新建连接并重复执行 `CREATE TABLE/INDEX IF NOT EXISTS`。

---

## 二、Markdown 编辑器内核与阅读/编辑交互

### 2.1 Visual `Replace All`：`O(M²)` 撤销合并 + `M` 次独立事务与逐匹配 AST 重解析（100×～1000×）
- **调用链**：[pane/search.rs](../../../../src/markdown/pane/search.rs#L334-L365) → [search_quote.rs](../../../../crates/folio-markdown-editor/src/state/search_quote.rs#L722-L787) → [editor.rs](../../../../crates/folio-markdown-editor/src/editor.rs#L762-L805) → [undo.rs](../../../../crates/folio-markdown-editor/src/undo.rs#L47-L56)
- **根因**：
  1. `replace_all_search_occurrences_with_options` 对 `M` 个匹配循环执行 `M` 次独立 `set_selection` + `insert_text` 事务。
  2. `UndoEntry::absorb`（[undo.rs](../../../../crates/folio-markdown-editor/src/undo.rs#L51-L54)）每次合并用 `let mut inverse = tx.inverse; inverse.append(&mut self.inverse);` 头插搬移全部历史 `Step`，导致批量替换和长连打退化为 **`O(M²)`**（3,000 次匹配 ≈ 450 万次 `Step` 搬移）。
  3. 非空选区替换无法走 `continuation` 快路径，在格式化块/列表/引用内逐匹配扁平化整块 Rope 并调用 `markdown::to_mdast`（[source_edit.rs](../../../../crates/folio-markdown-editor/src/source_edit.rs#L443)）；同时 `doc.revision` 递增 `M` 次击穿 `RECENT_LEAF_EDITS_CAP = 256`，导致替换后的刷新搜索回退全篇重扫。
- **优化方向**：在单次 `model.transact(...)` 内按叶节点逆序批量应用全部替换；`UndoEntry::inverse` 改为尾插 `extend`、撤销时逆序重放（均摊 `O(1)`）。

### 2.2 `apply_multiline_math_rule` 在敲 `(`/`)`/`[`/`]`/`$`/`\` 时拼接并扫描整篇连续正文（100×+）
- **调用链**：[ime.rs](../../../../crates/folio-markdown-editor/src/state/ime.rs#L171-L184) → [text_marks.rs](../../../../crates/folio-markdown-editor/src/command/text_marks.rs#L325-L445)
- **根因**：输入普通括号 `(` / `)` 或在含 `$`/`\` 的段落敲任意字符时，`apply_multiline_math_rule` 向前向后收集全部连续纯文本段落并拼接为一个大 `String`（长文可达 200KB～1MB），再从字节 0 执行 `math_range_at`，尽管它只匹配跨段块级公式（`$$` / `\[`）。
- **优化方向**：仅当当前段落或受限窗口内含块级公式定界符（`$$`/`\[`/`\]`）时才运行，并限制前后扫描段数与字节上限。

### 2.3 `FootnoteSection` 渲染每帧 `O(F × N)` 全树遍历（100×+）
- **调用链**：[element/render.rs](../../../../crates/folio-markdown-editor/src/element/render.rs#L1383-L1391) → [editor.rs](../../../../crates/folio-markdown-editor/src/editor.rs#L463-L488)
- **根因**：渲染每个脚注项时调用 `model.footnote_number(id)` → `self.doc.walk_leaves()` + 新建 `HashMap` 遍历全篇叶节点。50 个脚注 × 5,000 块 = 每帧（含光标闪烁）25 万次块访问。
- **优化方向**：在 `EditorDocument` 缓存 `footnote_numbers: HashMap<String, usize>`，随脚注变更增量更新，渲染期 `O(1)` 查表。

### 2.4 其他已核实 Markdown 热点
- **`MarkdownPane::render()` 逐键全量 `quote_selection`（50×～500×）**：批注抽屉打开（[annotation_ui.rs](../../../../src/markdown/pane/annotation_ui.rs#L640-L656)）与 AI 问题（[pane/view.rs](../../../../src/markdown/pane/view.rs#L206-L218)）仅按 `revision` 缓存、未用 `edited_leaves_since`；`canvas_highlight_ends` 因 `ends.len() == self.canvas_backlinks.len()` 失效条件 Bug（[pane/view.rs](../../../../src/markdown/pane/view.rs#L237-L265)），只要存在一条非引用型反链就会永久击穿缓存、每键全篇重扫。
- **源码模式逐键全量 `comrak::parse_document` + Rope 扁平化 + 未防抖分屏同步（50×～100×+）**：[markdown/pane.rs](../../../../src/markdown/pane.rs#L1981-L2003)。
- **`SourceDocument::commit` 在加粗/斜体/标点/长列表/代码块内频繁绕过 `continuation`（20×～200×）**：[source.rs](../../../../crates/folio-markdown-editor/src/source.rs#L265-L396) → [source_edit.rs](../../../../crates/folio-markdown-editor/src/source_edit.rs#L195-L595)。
- **大纲未虚拟化 + 每帧双倍 `shape_line`**（[outline.rs](../../../../src/markdown/pane/outline.rs#L607-L771)）及普通回车触发 `structure_revision` 导致全篇大纲与 Mermaid 扫描（[pane.rs](../../../../src/markdown/pane.rs#L1054-L1059)）。
- **打开大文档执行 4～5 遍 `markdown::to_mdast`**（[import.rs](../../../../crates/folio-markdown-editor/src/import.rs#L134-L196)、[math.rs](../../../../crates/folio-markdown-editor/src/math.rs#L247)）；全选/大选区每帧两遍全叶节点遍历（[element/render.rs](../../../../crates/folio-markdown-editor/src/element/render.rs#L116)、[element/root.rs](../../../../crates/folio-markdown-editor/src/element/root.rs#L542)）；800ms 自动保存同步阻塞 UI 线程执行 2× SHA-256 + `parse_mdast` + SQLite 写入（[lifecycle.rs](../../../../src/workspace/documents/lifecycle.rs#L85-L106)）。

---

## 三、PDF 阅读、打开、滚动、划词与 Ctrl+F 全文搜索

### 3.1 Ctrl+F 每条匹配同步建 `ObstacleGrid` 扫整页 + 500 页无缓存轮廓解码与 500 次 `cx.notify()` 风暴（100×～1000×）
- **调用链**：[search_selection.rs](../../../../crates/folio-pdf-viewer/src/search_selection.rs#L390-L451) → [text.rs](../../../../crates/folio-pdf/src/text.rs#L926-L950) (`find_matches`) → `compute_geometry_for_ids` → [silhouette.rs](../../../../crates/folio-pdf/src/silhouette.rs#L24-L278)
- **根因**：
  1. 无输入防抖；输入首字母即在 UI 线程对**每条匹配**调用 `compute_geometry_for_ids`，扫遍整页 ~5,000 个 run 收集障碍物、新建 `ObstacleGrid` `HashMap` 并跑两遍 `merge_regions`——而搜索命中最终只绘制普通矩形（[pdf-viewer/render.rs](../../../../crates/folio-pdf-viewer/src/render.rs#L774-L788)）。随后 `match_from_viewport` 与渲染循环呈 `O(P × M)`。
  2. 搜索触发的全量文本提取（[text.rs](../../../../crates/folio-pdf/src/text.rs#L163-L214)）每页新建 `InterpreterCache` 且对每个字形实例无缓存调用 `o.outline().bounding_box()`（500 页 × 5,000 字形 = 250 万次字体矢量轮廓解码），并对全部未命中页面也运行完整 XY-Cut 布局，每页完成触发一次 `cx.notify()`。
- **优化方向**：`find_matches` 改为 `O(match_len)` 按行合并包围盒 + 懒生成可见页矩形；增加输入防抖与按页索引；搜索采用复用 `InterpreterCache` 的轻量纯文本索引，仅对命中可见页跑完整布局；字形轮廓按 `cache_key()` 缓存；批量节流通知。

### 3.2 LaTeX/hyperref PDF 打开：`outline.rs` 忽略 `/Limits` 导致 `O(Outline × NamedDests)` 穷举 DFS（100×～500×）
- **调用链**：[pdf/raster.rs](../../../../crates/folio-pdf/src/raster.rs#L53-L64) → [outline.rs](../../../../crates/folio-pdf/src/outline.rs#L131-L152) (`name_tree_destination`)
- **根因**：每个书签解析命名目标时忽略 PDF Name Tree B 树节点的 `/Limits`，对整棵 `/Names/Dests` 树做穷举 DFS 并解码所有叶子键字符串。500 页 LaTeX 论文（1,000 目录项 × 5,000 命名目标）打开即做 250 万～500 万次对象解析。
- **优化方向**：一次遍历 `/Names/Dests` 构建 `HashMap<String, usize>`（或利用 `/Limits` 二分），复杂度从 `O(O × D)` 降至 `O(D + O)`；同时复用单份 `page_index` 并延迟提取非可见页 `/Annots` 链接。

### 3.3 `PdfView::render()` 与侧栏零虚拟化、每滚动帧全量重算高亮轮廓、划词拖拽与光栅化开销（20×～200×）
- **零元素虚拟化与每帧全量轮廓重算**：连续模式下 `visible = 0..total`（[pdf-viewer/render.rs](../../../../crates/folio-pdf-viewer/src/render.rs#L77-L213)），每帧挂载全部 500～1,000 页容器与全文档 `/Link` 元素，并对全文档所有高亮执行 `O(P × H)` 过滤 + `obstacles_around` + 完整 `build_highlight_silhouette`。
- **缩略图 / 目录大纲 / 批注抽屉零虚拟化**：[sidebar.rs](../../../../crates/folio-pdf-viewer/src/sidebar.rs#L244-L490) 每帧重建目录树并对全部节点跑 `measure_text_truncation` (`shape_line`)；[pdf/pane.rs](../../../../src/pdf/pane.rs#L1333-L1660) 批注抽屉每滚动帧全量布局全部 Markdown `TextView` 批注。
- **划词拖拽每像素全管线重跑**：[pdf-viewer/render.rs](../../../../crates/folio-pdf-viewer/src/render.rs#L1174-L1220) 无条件 `cx.notify()`，且每帧调用未使用的 `runs_quote()`/`occurrence_at()`、建 3 次 `ObstacleGrid`、对 `vector_ink` 执行 `O(R × V)` 扫描（[silhouette.rs](../../../../crates/folio-pdf/src/silhouette.rs#L345-L396)）。
- **光栅化丢弃缓存与冗余大缓冲拷贝**：[pdf/raster.rs](../../../../crates/folio-pdf/src/raster.rs#L73-L99) 调用测试辅助接口 `hayro::render_pdf` 每页重建并丢弃 `RenderCache`、前端严格单页串行、且在已白底预乘的像素上再分配 15～31MB 缓冲重做白底混合；快速滚动时无节流向后台洪泛 `ensure_page_text`（[pdf-viewer/lib.rs](../../../../crates/folio-pdf-viewer/src/lib.rs#L1645-L1663)）。

---

## 四、原生知识画布（Canvas）

### 4.1 `Element::hit_test` 无 AABB 预检且逐笔迹堆分配 `Vec<WPoint>`（橡皮擦最高 24× 全场扫描，100×～5000×）
- **调用链**：[board/input.rs](../../../../src/canvas/board/input.rs#L789-L825) → [scene/mod.rs](../../../../crates/folio-canvas/src/scene/mod.rs#L61-L67) → [scene/element.rs](../../../../crates/folio-canvas/src/scene/element.rs#L911-L948)
- **根因**：`hit_test` 对 `Freedraw`/`Line`/`Arrow`/`Polygon`/`Diamond`/`Ellipse` 未做 `bounds` 粗排，对全场每条远端笔迹分配 `absolute_points()` 并对每段算 `sqrt` 距离。500 条 200 点笔迹下，一次快速橡皮擦移动可达 **240 万次 `sqrt` + 1.2 万次 `Vec` 堆分配**。
- **优化方向**：`hit_test` 顶部增加 AABB 粗排、改局部坐标零分配与距离平方比较；在 `Scene` 中建立轻量空间网格索引；`start_binding` 仅在 `mouse_down` 计算一次。

### 4.2 `Scene::get` 线性扫描致选区每帧 `O(S × N)` = `O(N²)` + 拖拽 100% 击穿 `RenderCache`（50×～1000×）
- **调用链**：
  - [board/paint.rs](../../../../src/canvas/board/paint.rs#L351-L365) → [scene/mod.rs](../../../../crates/folio-canvas/src/scene/mod.rs#L38-L40)（选区 2,000 元素 = 每帧 400 万次 UUID 比较；拖拽 1 个元素也在 `translate_selection` + `sync_bindings` 中两遍全扫 5,000 元素）
  - [render/cache.rs](../../../../crates/folio-canvas/src/render/cache.rs#L75-L80)（`WorldGeom` 指纹包含绝对坐标 `bounds.x/y`，平移 1px 即全量重建 `roughr`/丝带轮廓）
- **优化方向**：`Scene` 维护 `index_by_id` 与反向绑定表；`WorldGeom` 改为元素局部坐标 `(0, 0)` 缓存（拖拽 100% 命中）；进一步缓存已构建的 `gpui::Path`、合并 `DryBrush` 路径并消除暗色模式 `(**el).clone()`。

### 4.3 `wrap_segment` 逐字符前缀塑形 `O(L²)` + 每次抬笔多 MB Pretty JSON 与 3 次 SQLite DDL（50×～200×）
- **调用链**：
  - 文本换行：[canvas/render/mod.rs](../../../../crates/folio-canvas/src/render/mod.rs#L258-L296)（每增 1 字符调用 1 次 OS `shape_line`，缩放时 `zoom.to_bits()` 100% 击穿 `TextCache`）。
  - 每次抬笔/提交：[board/mod.rs](../../../../src/canvas/board/mod.rs#L428-L440) / [L1178-L1185](../../../../src/canvas/board/mod.rs#L1178-L1185) → [canvas_links.rs](../../../../src/workspace/documents/canvas_links.rs#L15-L36) → [canvas/index.rs](../../../../src/canvas/index.rs#L17-L95)（同步 pretty-print 8～15MB JSON、克隆 3 次、保存时经 `3× #[serde(flatten)]` 全量反序列化并开关 3 次 SQLite 连接执行 DDL+fsync）。
  - 自由手绘 `DragState::Freedraw` 每采样点克隆整条笔迹并重建全段轮廓（`O(M²)`，[board/input.rs](../../../../src/canvas/board/input.rs#L1206-L1223)）；`dot_grid` 每帧提交 5,000～18,600 个独立 `PaintQuad`（[canvas/render/mod.rs](../../../../crates/folio-canvas/src/render/mod.rs#L87-L123)）。

---

## 五、知识库（RAG）与 AI 流式长对话

### 5.1 RAG `pending_vector_chunks` 每次增量同步读 200 MB 向量（即使 0 条待嵌入）（100×～1000×）
- **调用链**：[rag/pipeline.rs](../../../../src/rag/pipeline.rs#L304-L326) → [rag/store.rs](../../../../crates/folio-rag/src/store.rs#L714-L734) → `sqlite-vec` `vec0Filter_point`
- **根因**：`NOT EXISTS (SELECT 1 FROM chunks_vec v WHERE v.chunk_id = c.id)` 在 `sqlite-vec 0.1.9` 下即使只查 `SELECT 1` 也会无条件读取并 malloc 完整 4KB 浮点向量。5 万 chunk 库每次保存 1 个文件就扫描并读取 200MB 向量；同理 `prune_orphans` 与 `upgrade_pdf_content` 中的 `DELETE FROM chunks_vec WHERE chunk_id IN (...)` 触发 `VEC0_QUERY_PLAN_FULLSCAN`。
- **优化方向**：为 `chunks` 增加 `has_vector INTEGER NOT NULL DEFAULT 0` 与部分索引 `WHERE has_vector = 0`（查询变 `O(64)`、零向量 I/O）；孤儿删除改为预编译点删。

### 5.2 RAG 中文短词全表 `LIKE` + 死列 `contents.raw_text` 溢出页链 + 搜索全库读取 `pages_text.json`（50×～500×）
- **调用链**：
  - [rag/store.rs](../../../../crates/folio-rag/src/store.rs#L276-L282) / [L945-L996](../../../../crates/folio-rag/src/store.rs#L945-L996)：1～2 字中文词（如 `矩阵`/`定理`/`算法`）绕过 trigram FTS5 走无索引无 `LIMIT` 的全表 `LIKE '%term%'`；全库从未 `SELECT` 过的 `contents.raw_text` 大字段排在 `parse_tier` 之前，迫使所有 join 沿 4KB 溢出页链爬完整篇正文才能读出 `parse_tier`。
  - [tools/rag.rs](../../../../src/workspace/tools/rag.rs#L198-L206) → [rag/ocr.rs](../../../../src/rag/ocr.rs#L270-L303)：每次 `folio_kb_search` 返回前都调 `index.snapshot()` 读取并 JSON 反序列化**全项目所有 PDF 的 `pages_text.json`**（500 PDF ≈ 150MB JSON）；批量 OCR 期间呈 `O(N_pdfs²)`。
  - [rag/search.rs](../../../../crates/folio-rag/src/search.rs#L601-L663) & [rag/store.rs](../../../../crates/folio-rag/src/store.rs#L1399-L1425)：每次搜索对未保存草稿跑 2× Qwen3 BPE 分词；`is_near_duplicate` 每次比较重建 `HashSet<Vec<char>>` 造成百万级堆分配。
  - [rag/store.rs](../../../../crates/folio-rag/src/store.rs#L1022-L1060) & [rag/pipeline.rs](../../../../src/rag/pipeline.rs#L120-L124) & [chunker.rs](../../../../crates/folio-rag/src/chunker.rs#L268-L375)：`sqlite-vec` 冷连接单线程标量暴力扫 200MB 向量；索引阶段逐文件独立 SQLite 事务、循环内 `O(N²)` 调用 `active_documents()`、以及 `split_token_chunks` 2.15× BPE 重复编码与逐字符回退缩容。

### 5.3 AI 长对话：零虚拟化全历史每帧重排 + `StreamingMath` 开放代码块外 `O(L²)` MDAST 重解析（20×～100×+）
- **调用链**：
  - [ai/render/mod.rs](../../../../src/ai/render/mod.rs#L344-L760)、[ai/render/message.rs](../../../../src/ai/render/message.rs#L607-L618) / [L1066-L1075](../../../../src/ai/render/message.rs#L1066-L1075)：60–120fps 流式输出期间全历史无虚拟化，每帧对全部历史轮次执行 `split_whitespace().collect().join(" ")`、`full_answer` 拼接克隆、`serde_json::to_string_pretty(&block.args)`，且每帧重建 `md_style` 闭包击穿 `TextViewStyle::PartialEq`。
  - [ai/stream.rs](../../../../src/ai/stream.rs#L190-L206) / [L298-L875](../../../../src/ai/stream.rs#L298-L875) → [math.rs](../../../../crates/folio-markdown-editor/src/math.rs#L193-L267)：非开放代码围栏的含公式正文每帧做整篇 `markdown::to_mdast`（`O(L²)`），且未闭合行内样式的临时补全尾部每词击穿 `math_cache`。
  - [ai/thinking.rs](../../../../src/ai/thinking.rs#L184-L315) & [ai/stream.rs](../../../../src/ai/stream.rs#L1040-L1084)：长思考流单块重复全量塑形与无裁剪绘制；工具详情流式解码逐字符重建整段 50KB 文本。

---

## 六、文档数据库（`.base`）、知识图谱与 LaTeX

### 6.1 文档数据库 `.base`：默认排序 `O(N log N)` 次时区格式化 + 单元格编辑 UI 线程全库重扫 + 选区 `O(V × S)` 克隆（20×～100×+）
- **调用链**：
  - 排序：[database/query.rs](../../../../src/database/query.rs#L256-L258) / [L687-L748](../../../../src/database/query.rs#L687-L748) → [database/model.rs](../../../../src/database/model.rs#L657-L697) / [L782-L790](../../../../src/database/model.rs#L782-L790)（默认 `$modified` 降序每次比较调 2 次 `chrono::Local` 时区转换+`%Y-%m-%d` 格式化 + 同日再分配 2 次 `title.to_lowercase()`；1 万篇文档 ≈ 26.6 万次 OS 时区查询 + 50 万次堆分配）。
  - 选区渲染：[table_view/render.rs](../../../../src/database/table_view/render.rs#L828-L832)（每个可见行内调 `selected_paths_in_order()` 克隆全部选中路径，Ctrl+A 1 万行 ≈ 每帧 31 万次 `String` 克隆）+ `self.anchors` 只插不删内存泄漏。
  - 编辑刷新：[workspace/database.rs](../../../../src/workspace/database.rs#L206-L279) → [database/store.rs](../../../../src/database/store.rs#L136-L294)（改 1 个单元格或敲 frontmatter 键即在 UI 线程同步 stat 全库所有文件并反序列化全部 JSON，冷打开时对所有 `.md` 整篇 `read_to_string`）。

### 6.2 知识图谱：零视口裁剪全量标签塑形与贝塞尔细分 + 鼠标移动暴力采样全部边（50×～100×+）
- **调用链**：
  - 绘制：[graph/pane/render.rs](../../../../src/graph/pane/render.rs#L190-L550)（无视口裁剪，每帧克隆全部节点标题、全量 `shape_line` 全部 N 个标签、`O(N²)` 线性碰撞检测、全量 E 条边三次贝塞尔细分、7,000 个点阵 Quad）。
  - 命中：[graph/pane/mod.rs](../../../../src/graph/pane/mod.rs#L684-L718)（每次 `MouseMoveEvent` 无 AABB 粗排，对所有 E 条边各采样 14 段 `hypot`）。
  - 布局：[folio-graph/src/layout.rs](../../../../crates/folio-graph/src/layout.rs#L210-L397)（打开时 UI 线程同步跑 48 步预热；密集簇内 5×5 网格退化至 `O(N²)` 且每 tick 大量分配 `HashMap`/`Vec`）。

### 6.3 LaTeX 编辑与 SyncTeX：逐键深拷贝全库索引 + SyncTeX 无缓存扫描百万行与 41 次进程拉起（20×～100×+）
- **调用链**：
  - 键入与渲染：[latex/lsp.rs](../../../../src/latex/lsp.rs#L173-L190) + [mount.rs](../../../../src/workspace/documents/mount.rs#L638-L647) + [workspace/latex.rs](../../../../src/workspace/latex.rs#L668-L673)（每次按字母键执行 3× 全文件 Rope→`String`、2～3× 深拷贝整个 `ProjectIndex` 与 `project_files`、全文件 3 正则折叠重解析；导航抽屉关闭时每帧仍深拷贝 `ProjectIndex`；Ctrl+Hover 与公式弹窗每帧重复宏展开与磁盘 `is_file()` 探测）。
  - SyncTeX：[synctex.rs](../../../../crates/folio-latex-core/src/synctex.rs#L152-L196) / [L522-L534](../../../../crates/folio-latex-core/src/synctex.rs#L522-L534) + [synctex_records.rs](../../../../crates/folio-latex-core/src/synctex_records.rs#L16-L26) / [L565-L601](../../../../crates/folio-latex-core/src/synctex_records.rs#L565-L601)（每次正/反向跳转在 UI 线程无缓冲解压 `.synctex.gz`；`input_names` 不在 `"Content:"` 停止而扫描全部 70 万～120 万行；多行选区正向跳转循环拉起最多 41 次 `synctex.exe`；每条记录堆分配 `Vec<f64>`）。

---

## 五阶段长期全链路治理路线图

按模块边界独立、先夯实全局公共主链路再逐模块打穿的原则，拆分为 5 个可独立分支验证并合入 `main` 的阶段：

| 阶段 | 负责模块与主线目标 | 边界与阶段依赖 | 验收方式 |
| --- | --- | --- | --- |
| **Phase 1** | **工作区公共外框 + 文件树 + Markdown 内核**：切断键入无条件触发 `Workspace::render()`、缓存 `compile_target()` 与懒构建 `main_files`（去同步读盘 `.tex`）、关闭态浮层顶部短路、修复 `MarkdownPane::set_visible` 反复清缓存、文件树排序缓存与虚拟化、Markdown 大纲虚拟化、`folio-ui::measure_text_truncation` 消除屏外全量 `shape_line`；Markdown 内核修复 Visual `Replace All` `O(M²)` 撤销与单事务批处理、`apply_multiline_math_rule` 定界符门控与窗口上限、`FootnoteSection` `O(F×N)` 缓存、逐键全篇 `quote_selection`（含 `canvas_highlight_ends` Bug）与源码模式逐键 `comrak` 解析 | **地基阶段**：先消除所有工作流共享的 `Workspace::render()` 公共开销，并改造 `folio-ui::measure_text_truncation`（直接惠及 Phase 2 PDF 目录大纲） | 独立分支 `perf/phase1-workspace-markdown`，按 1A（工作区止血）→ 1B（Markdown 内核算法）→ 1C（虚拟化与截断优化）推进，附前后对照基准、定向单测与快速构建桌面验收包 |
| **Phase 2** | **PDF 全链路**：`outline.rs` `/Limits` 建表消除打开时 `O(O×D)` 穷举、Ctrl+F 去除每匹配 `ObstacleGrid` + 轻量纯文本搜索通道 + 字形轮廓 `cache_key()` 缓存 + 批量通知节流、`PdfView` 连续滚动与缩略图/目录/批注抽屉虚拟化、高亮轮廓缓存、划词拖拽节流与 `vector_ink` 空间索引、`hayro::RenderCache` 复用与原地 BGRA 转换 | 复用 Phase 1 的 `measure_text_truncation` 改进，其余独立于 `crates/folio-pdf*` 与 `src/pdf/` | 独立分支，PDF 打开/搜索/滚动基准 + 快速构建桌面验收包 |
| **Phase 3** | **原生知识画布 (Canvas)**：`Element::hit_test` AABB 预检与局部零分配、`Scene` `ElementId` 与反向绑定索引、`WorldGeom` 局部坐标缓存 + `gpui::Path` 缓存 + 合并 `DryBrush` 路径 + 去暗色克隆、`wrap_segment` 单次塑形与量化缩放缓存、自由手绘增量笔迹、落笔懒序列化与后台反链同步 | 独立于 `crates/folio-canvas/` 与 `src/canvas/`，与 Phase 1/2 零冲突 | 独立分支，画布命中/选区/拖拽/序列化基准 + 快速构建桌面验收包 |
| **Phase 4** | **知识库 (RAG) + AI 流式长对话**：`chunks.has_vector` 部分索引（消除每次保存 200MB 误读）、孤儿点删、移除死列 `contents.raw_text` 与搜索期全库读取 `pages_text.json`、1–2 字中文索引、`is_near_duplicate` 零小堆分配与草稿轻量分块、批量事务与向量缓存；AI 消息流虚拟化 + 缓存预览/参数格式化 + `StreamingMath` 稳定块检查点 + 思考流分段塑形与裁剪 | 独立于 `crates/folio-rag/`、`src/rag/`、`src/ai/` | 独立分支，RAG 检索/增量同步基准与 AI 长对话流式帧耗时对照 + 快速构建桌面验收包 |
| **Phase 5** | **文档数据库 (`.base`) + 知识图谱 + LaTeX / SyncTeX + 元数据库基础设施**：DB 排序去 `chrono::Local` 时区格式化与施瓦茨变换、选区 `O(V×S)` 克隆修复与 `anchors` 清理、单元格增量更新与后台扫描；图谱视口裁剪 + 标签网格避让 + `hit_test_edge` AABB + 后台 Barnes-Hut 布局；LaTeX `Arc<ProjectIndex>` + Completion 按行切片 + SyncTeX 解析缓存与 `Content:` 截断；统一元数据库 SQLite 持久连接 + WAL + 一次 DDL、本地树增量更新与自保存回声消除 | 收尾打通剩余高频工作流及跨模块存储与文件监听层 | 独立分支，各子模块定向基准 + 定向单测 + 快速构建桌面验收包 |
