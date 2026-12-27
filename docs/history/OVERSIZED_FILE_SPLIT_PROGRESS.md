# 超大文件拆分重构进度文档

> 依据全仓 ≥ 1,500 行文件巡检结果推进，按可独立编译与验证的业务批次拆分，严格遵循 `ARCHITECTURE.md` 依赖方向与 `tests/architecture_boundaries.rs` 边界检查（禁止 `#[path]`，独立功能模块不得反向依赖 `workspace`）。

## 范围与关键决策

- **跳过 `canvas` 模块（暂不改动）**：
  - 涉及文件：`src/canvas/pane.rs`（4,027 行）、`src/canvas/model.rs`（1,950 行）。
  - **决策原因**：`canvas` 模块后续可能进行整体重构，为避免重复投入与产生无谓合并冲突，本次大文件拆分明确跳过 `canvas`，保持现状。
- **暂不拆分的健康/高内聚文件（Keep）**：
  - `src/pdf/layout.rs`（1,910 行，单一排版算法管线）
  - `src/pdf/text.rs`（1,558 行，生产仅 1,192 行）
  - `src/pdf/pane.rs`（1,667 行，批注抽屉与事件桥接，体量可控）
  - `src/workspace/projects.rs`（1,545 行，生产 1,461 行，体量可控）
- **拆分原则**：
  - 优先使用 Rust 标准同模块目录 + 多文件 `impl` 组织，保持外部公开 API、持久化格式、错误语义和运行时可见行为零变化。
  - 重点消除 1,000–2,000 行巨型单函数，并将纯业务/协议逻辑与 GPUI 视图分离。
  - 每批次从最新 `main` 建分支，完成定向编译、边界检查和模块单测后以 `--no-ff` 合并回 `main`，并同步更新本文档。

---

## 批次总进度

| 批次 | 状态 | 分支 | 目标模块与文件 | 验证结果 |
| :-: | :-: | --- | --- | --- |
| **批次 1** | ✅ 已完成 | `refactor/split-database`（已合入 `main`） | `src/database/{cell_editor, toolbar, table_view, pane}/`（4 文件 → 15 子文件） | `cargo check` 零警告、`architecture_boundaries` 2/2、`database::` 12/12 |
| **批次 2** | ✅ 已完成 | `refactor/split-logic-and-panels`（已合入 `main`） | `src/markdown/frontmatter/`、`src/bookmark/`、`src/workspace/panels/kb{.rs,/}`、`src/workspace/file_tree/`（4 文件 → 14 子文件） | `cargo check` 零警告、`architecture_boundaries` 2/2、`frontmatter::` 11/11、`bookmark::` 5/5 |
| **批次 3** | ✅ 已完成 | `refactor/split-ai-and-markdown`（已合入 `main`） | `src/ai/{mod, types, scroll_glide, chat_pane, process_view, media_tools, render/*}`、`src/markdown/{pane.rs, pane/*}`（4 文件 → 20 子文件） | `cargo check` 零警告、`architecture_boundaries` 2/2、`ai::` 25/25、`markdown::pane::` 39/39 |
| **批次 4** | ✅ 已完成 | `refactor/split-pdf-and-graph`（已合入 `main`） | `src/pdf/viewer/{mod, raster, search_selection, sidebar, render}.rs`、`src/graph/pane/{mod, geometry, render, controls}.rs`（跳过 `canvas`） | `cargo check` 零警告、`architecture_boundaries` 2/2、`pdf::` 35/35、`graph::` 5/5 |
| **批次 5** | ✅ 已完成 | `refactor/split-markdown-editor`（已合入 `main`） | `crates/folio-markdown-editor/src/{state, element, command, tests/view}/`（4 文件 → 25 子文件） | `folio-markdown-editor --lib` 与桌面端零警告编译、`architecture_boundaries` 2/2、`verify-markdown-editor.ps1` 55/55 |
| **批次 6** | ✅ 已完成 | `refactor/split-workspace-and-ui`（已合入 `main`） | `src/workspace/{documents{.rs,/}, chrome, layout, tags/}`、`src/ui/{mod, assets, controls, overlay, approval}.rs`（4 文件 → 16 子文件） | `cargo check` 零警告、`architecture_boundaries` 2/2、`workspace::documents::` 20/20、`ui::` 18/18 |

---

## 变更日志

- **2026-12-25**：建立进度文档，确立 6 个拆分批次，记录跳过 `canvas` 模块的决策。
- **2026-12-25（批次 1 完成）**：完成 `src/database/` 4 个超大文件拆分（`cell_editor.rs` 3,858 行 → `cell_editor/{mod, select_tags, date_folder, menus}.rs` + 将 843 行快捷筛选归位至 `toolbar/quick_filter.rs`；`toolbar.rs` 2,108 行 → `toolbar/{mod, filter, quick_filter, sort_group, columns_note}.rs`；`table_view.rs` 2,024 行 → `table_view/{mod, render}.rs`；`pane.rs` 3,227 行 → `pane/{mod, types, actions, render}.rs`）。通过零警告编译、架构边界检查（2/2）和数据库单测（12/12），合入 `main`。
- **2026-12-25（批次 2 完成）**：完成 4 个逻辑与面板混写超大文件拆分（`markdown/frontmatter.rs` 3,259 行 → `frontmatter/{mod, yaml, sync, ui}.rs` 实现纯 YAML 解析/同步与 GPUI UI 解耦；`bookmark.rs` 1,831 行 → `bookmark/{mod, fetch, cdp, renderer}.rs`；`workspace/panels/kb.rs` 3,111 行 → `kb.rs` + `kb/{search_view, pdf_manager}.rs` 独立出 PDF 管理器面板；`workspace/file_tree.rs` 3,122 行 → `file_tree/{mod, operations, render}.rs`）。通过零警告编译、架构边界检查（2/2）、`frontmatter::`（11/11）和 `bookmark::`（5/5）单测，合入 `main`。
- **2026-12-25（批次 3 完成）**：完成 AI 面板与 Markdown 窗格 4 个超大文件拆分（`ai/mod.rs` 3,704 行 + `ai/render.rs` 3,393 行 → `ai/{mod, types, scroll_glide, chat_pane, process_view, media_tools}.rs` + `ai/render/{mod, minimap, message, popovers, composer}.rs`；`markdown/pane.rs` 7,559 行 + `markdown/pane/view.rs` 2,069 行 → `pane.rs` 精简至 ~1,879 行、`view.rs` 精简至 ~1,192 行，拆出 `slash`、`toolbar`、`block_handle`、`annotation_ui`、`embeds`、`navigation`、`tests` 并把搜索条归入 `search.rs`）。通过零警告编译、架构边界检查（2/2）、`ai::`（25/25）和 `markdown::pane::`（39/39）单测，合入 `main`。
- **2026-12-25（批次 4 完成）**：完成 PDF 查看器与知识图谱 2 个超大文件拆分（`pdf/viewer.rs` 4,733 行 → `pdf/viewer/{mod, raster, search_selection, sidebar, render}.rs`；`graph/pane.rs` 2,823 行 → `graph/pane/{mod, geometry, render, controls}.rs`；严格按决策跳过 `canvas` 模块）。通过零警告编译、架构边界检查（2/2）、`pdf::`（35/35）和 `graph::`（5/5）单测，合入 `main`。
- **2026-12-25（批次 5 完成）**：完成 `crates/folio-markdown-editor` 4 个超大核心文件拆分（`state.rs` 9,662 行 → `state/{mod, actions, columns_handles, drag_marquee, fold_scroll, ime, link_image, navigation, search_quote}.rs`；`element.rs` 5,240 行 → `element/{mod, render, root, shift, surfaces}.rs`；`command.rs` 4,266 行 → `command/{mod, blocks, columns_move, delete_split, text_marks}.rs`；`tests/view.rs` 5,298 行 → `tests/view/{mod, editing_ime, formatting_paste, blocks_selection, tables_delete, drag_fold}.rs`）。通过 `folio-markdown-editor --lib` 与桌面端零警告编译、架构边界检查（2/2）以及 `verify-markdown-editor.ps1`（55/55），合入 `main`（注：`crates/folio-markdown-editor` 内部 `tests/view` 依赖 crate 独立 `gpui-kit/test-support` 特性，未在根二进制单测中直接运行）。
- **2026-12-25（批次 6 完成 / 全量收官）**：完成 Workspace 与共享 UI 4 个超大文件拆分（`workspace/documents.rs` 3,238 行 → 精简至 ~1,530 行并拆出 `documents/{mount, lifecycle, reading_pane}.rs`；`workspace.rs` 2,355 行 → 精简至 ~830 行并拆出 `workspace/{chrome, layout}.rs`；`workspace/tags.rs` 2,048 行 → `tags/{mod, actions, view}.rs`；`ui/mod.rs` 1,877 行 → 精简至 ~70 行并拆出 `ui/{assets, controls, overlay, approval}.rs`）。通过零警告编译、架构边界检查（2/2）、`workspace::documents::`（20/20）和 `ui::`（18/18）单测，合入 `main`。至此全部 6 个计划批次（22 个超大文件）全部完成，`canvas` 模块全程未做任何修改。
