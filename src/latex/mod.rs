//! Folio LaTeX editing intelligence, navigation drawer, native `latex-rust`
//! hover math preview & modal formula editor, and cross-file references/rename UI.
//!
//! Pure-Rust logic lives in `folio-latex-core`. This module owns GPUI state and
//! views and never depends on `crate::workspace`.

pub(crate) mod lsp;
pub(crate) mod math_preview;
pub(crate) mod nav_panel;
pub(crate) mod references;

use crate::math_layout::MathLayout;
use crate::ui::SharedSelectionIndicator;
use folio_latex_core::editing::SmartEdit;
use folio_latex_core::index::ProjectIndex;
use folio_latex_core::navigation::ReferenceSearchResult;
use folio_latex_core::texlab::TexlabPool;
use gpui_kit::{
    Context, Entity, Pixels, Point, Window,
    component::input::{EditorState, FoldRange, InputState, RopeExt as _},
};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, RwLock};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LatexNavTab {
    #[default]
    Outline,
    Floats,
}

#[derive(Clone, Debug)]
pub(crate) struct MathHoverState {
    pub(crate) file_path: String,
    pub(crate) range: Range<usize>,
    pub(crate) latex: String,
    pub(crate) display: bool,
    /// Anchor position in window coordinates.
    pub(crate) anchor: Point<Pixels>,
    /// Monotonic counter so `popover_enter` plays once per distinct hovered formula.
    pub(crate) seq: usize,
}

pub(crate) struct LatexFormulaEditorState {
    pub(crate) file_path: String,
    pub(crate) content_range: Range<usize>,
    pub(crate) display: bool,
    pub(crate) editor: Entity<EditorState>,
    pub(crate) last_good: Rc<RefCell<Option<Arc<MathLayout>>>>,
}

/// Shared per-project LaTeX intelligence state held by `Workspace` and shared
/// read-only with `gpui-kit` LSP providers on open `.tex` editors.
pub(crate) struct LatexSession {
    pub(crate) project_root: Arc<RwLock<PathBuf>>,
    pub(crate) index: Arc<RwLock<ProjectIndex>>,
    pub(crate) project_files: Arc<RwLock<Vec<String>>>,
    pub(crate) texlab: Arc<Mutex<TexlabPool>>,
    /// Whether the left navigation drawer (Outline / Floats) is open for `.tex` tabs.
    pub(crate) nav_open: bool,
    pub(crate) nav_tab: LatexNavTab,
    pub(crate) nav_width: f32,
    pub(crate) nav_drag: Option<(f32, f32)>,
    pub(crate) nav_tab_selection: SharedSelectionIndicator<LatexNavTab>,
    pub(crate) collapsed_outline: BTreeSet<usize>,
    /// Active mouse-hover math preview popover (does not trigger on keyboard cursor motion).
    pub(crate) math_hover: Option<MathHoverState>,
    pub(crate) math_hover_seq: usize,
    /// Last-good `MathLayout` cache for flicker-free hover math preview.
    pub(crate) math_last_good: Rc<RefCell<Option<Arc<MathLayout>>>>,
    /// Active Markdown-style modal formula editor opened by double-clicking a formula.
    pub(crate) math_editor: Option<LatexFormulaEditorState>,
    /// Active Find All References (Shift+F12) drawer payload.
    pub(crate) references: Option<ReferenceSearchResult>,
    /// Active Cross-File Rename (F2) inline dialog state.
    pub(crate) rename: Option<RenameDialogState>,
}

pub(crate) struct RenameDialogState {
    pub(crate) original: String,
    pub(crate) kind_label: &'static str,
    pub(crate) source_path: String,
    pub(crate) source_offset: usize,
    pub(crate) input: Entity<InputState>,
    pub(crate) error: Option<String>,
}

impl Default for LatexSession {
    fn default() -> Self {
        Self {
            project_root: Arc::new(RwLock::new(PathBuf::new())),
            index: Arc::new(RwLock::new(ProjectIndex::default())),
            project_files: Arc::new(RwLock::new(Vec::new())),
            texlab: Arc::new(Mutex::new(TexlabPool::default())),
            nav_open: false,
            nav_tab: LatexNavTab::Outline,
            nav_width: nav_panel::NAV_PANEL_DEFAULT_WIDTH,
            nav_drag: None,
            nav_tab_selection: SharedSelectionIndicator::default(),
            collapsed_outline: BTreeSet::new(),
            math_hover: None,
            math_hover_seq: 0,
            math_last_good: Rc::new(RefCell::new(None)),
            math_editor: None,
            references: None,
            rename: None,
        }
    }
}

impl LatexSession {
    pub(crate) fn reset_project(&mut self) {
        if let Ok(mut root) = self.project_root.write() {
            root.clear();
        }
        if let Ok(mut idx) = self.index.write() {
            *idx = ProjectIndex::default();
        }
        if let Ok(mut files) = self.project_files.write() {
            files.clear();
        }
        if let Ok(mut pool) = self.texlab.lock() {
            pool.shutdown();
        }
        self.collapsed_outline.clear();
        self.math_hover = None;
        self.math_editor = None;
        self.references = None;
        self.rename = None;
    }

    pub(crate) fn update_project_files(&self, root: &Path, files: Vec<String>) {
        if let Ok(mut r) = self.project_root.write() {
            *r = root.to_path_buf();
        }
        if let Ok(mut f) = self.project_files.write() {
            *f = files;
        }
    }

    pub(crate) fn snapshot_index(&self) -> ProjectIndex {
        self.index
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub(crate) fn toggle_nav(&mut self) {
        self.nav_open = !self.nav_open;
    }

    pub(crate) fn dismiss_math_hover(&mut self) -> bool {
        self.math_hover.take().is_some()
    }
}

/// Apply a `SmartEdit` (smart Enter, inline format toggle, etc.) cleanly to an `EditorState`.
pub(crate) fn apply_smart_edit(
    editor: &mut EditorState,
    edit: SmartEdit,
    window: &mut Window,
    cx: &mut Context<EditorState>,
) {
    let new_caret = edit.replace_range.start + edit.cursor_offset_in_replacement;
    editor.set_selections(vec![(edit.replace_range, false)], cx);
    editor.replace(edit.replacement, window, cx);
    let pos = editor.text().offset_to_position(new_caret.min(editor.text().len()));
    editor.set_cursor_position(pos, window, cx);
}

/// Recompute LaTeX fold ranges and push them into `editor`.
pub(crate) fn sync_editor_folds(editor: &mut EditorState, cx: &mut Context<EditorState>) {
    let text = editor.value().to_string();
    let folds: Vec<FoldRange> = folio_latex_core::editing::folding_ranges(&text)
        .into_iter()
        .map(|f| FoldRange::new(f.start_line, f.end_line))
        .collect();
    editor.apply_highlighter_fold_candidates(folds, cx);
}
