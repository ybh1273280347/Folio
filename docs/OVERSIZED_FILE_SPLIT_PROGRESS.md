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
| **批次 1** | ⏳ 待开始 | `refactor/split-database` | `src/database/{cell_editor.rs, toolbar.rs, table_view.rs, pane.rs}` | - |
| **批次 2** | ⏳ 待开始 | `refactor/split-logic-and-panels` | `src/markdown/frontmatter.rs`、`src/bookmark.rs`、`src/workspace/panels/kb.rs`、`src/workspace/file_tree.rs` | - |
| **批次 3** | ⏳ 待开始 | `refactor/split-ai-and-markdown` | `src/ai/{mod.rs, render.rs}`、`src/markdown/{pane.rs, pane/view.rs}` | - |
| **批次 4** | ⏳ 待开始 | `refactor/split-pdf-and-graph` | `src/pdf/viewer.rs`、`src/graph/pane.rs`（跳过 `canvas`） | - |
| **批次 5** | ⏳ 待开始 | `refactor/split-markdown-editor` | `crates/folio-markdown-editor/src/{state.rs, element.rs, command.rs, tests/view.rs}` | - |
| **批次 6** | ⏳ 待开始 | `refactor/split-workspace-and-ui` | `src/workspace/{documents.rs, tags.rs}`、`src/workspace.rs`、`src/ui/mod.rs` | - |

---

## 变更日志

- **2026-12-25**：建立进度文档，确立 6 个拆分批次，记录跳过 `canvas` 模块的决策。
