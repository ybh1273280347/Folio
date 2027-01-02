//! Folio LaTeX editing intelligence, navigation drawer, native `latex-rust`
//! Ctrl+hover math/image preview & modal formula editor, and cross-file references/rename UI.
//!
//! Pure-Rust logic lives in `folio-latex-core`. This module owns GPUI state and
//! views and never depends on `crate::workspace`.

pub(crate) mod bib_add;
pub(crate) mod lsp;
pub(crate) mod math_preview;
pub(crate) mod nav_panel;
pub(crate) mod references;

use crate::math::layout::MathLayout;
use crate::ui::SharedSelectionIndicator;
use folio_latex_core::editing::SmartEdit;
use folio_latex_core::index::ProjectIndex;
use folio_latex_core::navigation::ReferenceSearchResult;
use folio_latex_core::texlab::TexlabPool;
use gpui_kit::{
    Context, Entity, Pixels, Point, RenderImage, Task, Window,
    component::input::{EditorState, FoldRange, InputState, RopeExt as _},
};
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, RwLock};

pub(crate) use bib_add::{BibAddDialogState, FetchedBibCandidate};

/// Local-only academic metadata resolved from `scholar.sqlite3` + project PDF imports
/// for a `.bib` citation key (zero network requests on hover).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CiteScholarMeta {
    pub(crate) citation_count: Option<i64>,
    /// Populated only when the `.bib` entry looks like a preprint/arXiv record while the
    /// local scholar database already holds a formal publication venue.
    pub(crate) published_venue: Option<String>,
    pub(crate) published_year: Option<i32>,
    /// Project-relative path to an imported PDF matching this citation, if present on disk.
    pub(crate) imported_pdf_rel: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LatexNavTab {
    #[default]
    Outline,
    Floats,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HoverPreviewContent {
    Math {
        latex: String,
        expanded_latex: String,
        index_version: u64,
        display: bool,
    },
    Image {
        abs_path: PathBuf,
        rel_label: String,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct LatexHoverPreview {
    pub(crate) file_path: String,
    pub(crate) range: Range<usize>,
    pub(crate) doc_len: usize,
    pub(crate) content: HoverPreviewContent,
    /// Anchor position in window coordinates.
    pub(crate) anchor: Point<Pixels>,
    /// Monotonic counter so `popover_enter` plays once per distinct hovered target.
    pub(crate) seq: usize,
}

#[derive(Clone)]
pub(crate) enum ImageThumbSlot {
    Loading,
    Ready {
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
    },
    Failed,
}

pub(crate) struct LatexFormulaEditorState {
    pub(crate) file_path: String,
    pub(crate) content_range: Range<usize>,
    pub(crate) display: bool,
    pub(crate) editor: Entity<EditorState>,
    pub(crate) last_good: Rc<RefCell<Option<Arc<MathLayout>>>>,
    /// Cached `(raw_input, index_version, expanded_latex)` to avoid re-running macro expansion every frame.
    pub(crate) expanded_cache: Rc<RefCell<Option<(String, u64, String)>>>,
}

/// Shared per-project LaTeX intelligence state held by `Workspace` and shared
/// read-only with `gpui-kit` LSP providers on open `.tex` editors.
pub(crate) struct LatexSession {
    pub(crate) project_root: Arc<RwLock<PathBuf>>,
    pub(crate) index: Arc<RwLock<Arc<ProjectIndex>>>,
    pub(crate) project_files: Arc<RwLock<Arc<Vec<String>>>>,
    pub(crate) index_version: u64,
    pub(crate) texlab: Arc<Mutex<TexlabPool>>,
    /// Whether the left navigation drawer (Outline / Floats) is open for `.tex` tabs.
    pub(crate) nav_open: bool,
    pub(crate) nav_tab: LatexNavTab,
    pub(crate) nav_width: f32,
    pub(crate) nav_drag: Option<(f32, f32)>,
    pub(crate) nav_tab_selection: SharedSelectionIndicator<LatexNavTab>,
    pub(crate) collapsed_outline: BTreeSet<usize>,
    /// Active Ctrl+hover math or figure thumbnail preview (never triggers without Ctrl).
    pub(crate) hover_preview: Option<LatexHoverPreview>,
    pub(crate) hover_seq: usize,
    /// Last pointer position over the active `.tex` editor (for instant Ctrl press/release).
    pub(crate) last_editor_mouse: Option<(String, Point<Pixels>)>,
    /// Cached graphics target resolution `(target, index_version) -> Option<(abs_path, rel_label)>`
    /// so Ctrl+hover never probes disk with `is_file()` on every mouse pixel.
    pub(crate) graphics_probe_cache: HashMap<(String, String, u64), Option<(PathBuf, String)>>,
    /// Cached decoded image/PDF thumbnails for Ctrl+hover preview.
    pub(crate) image_thumbs: HashMap<PathBuf, ImageThumbSlot>,
    /// Last-good `MathLayout` cache for flicker-free hover math preview.
    pub(crate) math_last_good: Rc<RefCell<Option<Arc<MathLayout>>>>,
    /// Active Markdown-style modal formula editor opened by double-clicking a formula.
    pub(crate) math_editor: Option<LatexFormulaEditorState>,
    /// Active Find All References (Shift+F12) drawer payload.
    pub(crate) references: Option<ReferenceSearchResult>,
    /// Active Cross-File Rename (F2) inline dialog state.
    pub(crate) rename: Option<RenameDialogState>,
    /// Active DOI / arXiv BibTeX quick-append dialog state.
    pub(crate) bib_add: Option<BibAddDialogState>,
    /// Last `.bib` file written to in the current project.
    pub(crate) last_bib_target: Option<String>,
    /// Local scholar cache + imported PDF projection keyed by `.bib` cite key.
    pub(crate) cite_scholar_meta: Arc<RwLock<HashMap<String, CiteScholarMeta>>>,
    /// Debounced fold recomputation task for `.tex` typing.
    pub(crate) fold_sync_task: Option<Task<()>>,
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
            index: Arc::new(RwLock::new(Arc::new(ProjectIndex::default()))),
            project_files: Arc::new(RwLock::new(Arc::new(Vec::new()))),
            index_version: 0,
            texlab: Arc::new(Mutex::new(TexlabPool::default())),
            nav_open: false,
            nav_tab: LatexNavTab::Outline,
            nav_width: nav_panel::NAV_PANEL_DEFAULT_WIDTH,
            nav_drag: None,
            nav_tab_selection: SharedSelectionIndicator::default(),
            collapsed_outline: BTreeSet::new(),
            hover_preview: None,
            hover_seq: 0,
            last_editor_mouse: None,
            graphics_probe_cache: HashMap::new(),
            image_thumbs: HashMap::new(),
            math_last_good: Rc::new(RefCell::new(None)),
            math_editor: None,
            references: None,
            rename: None,
            bib_add: None,
            last_bib_target: None,
            cite_scholar_meta: Arc::new(RwLock::new(HashMap::new())),
            fold_sync_task: None,
        }
    }
}

impl LatexSession {
    pub(crate) fn reset_project(&mut self) {
        if let Ok(mut root) = self.project_root.write() {
            root.clear();
        }
        if let Ok(mut idx) = self.index.write() {
            *idx = Arc::new(ProjectIndex::default());
        }
        if let Ok(mut files) = self.project_files.write() {
            *files = Arc::new(Vec::new());
        }
        if let Ok(mut meta) = self.cite_scholar_meta.write() {
            meta.clear();
        }
        if let Ok(mut pool) = self.texlab.lock() {
            pool.shutdown();
        }
        folio_latex_core::synctex::clear_synctex_cache();
        self.index_version = self.index_version.wrapping_add(1);
        self.collapsed_outline.clear();
        self.hover_preview = None;
        self.last_editor_mouse = None;
        self.graphics_probe_cache.clear();
        self.image_thumbs.clear();
        self.math_editor = None;
        self.references = None;
        self.rename = None;
        self.bib_add = None;
        self.last_bib_target = None;
        self.fold_sync_task = None;
    }

    pub(crate) fn update_project_files(&mut self, root: &Path, files: Vec<String>) {
        if let Ok(mut r) = self.project_root.write() {
            *r = root.to_path_buf();
        }
        if let Ok(mut f) = self.project_files.write() {
            *f = Arc::new(files);
        }
        self.index_version = self.index_version.wrapping_add(1);
        self.graphics_probe_cache.clear();
    }

    pub(crate) fn snapshot_index(&self) -> Arc<ProjectIndex> {
        self.index
            .read()
            .map(|g| Arc::clone(&g))
            .unwrap_or_else(|_| Arc::new(ProjectIndex::default()))
    }

    pub(crate) fn toggle_nav(&mut self) {
        self.nav_open = !self.nav_open;
    }

    pub(crate) fn dismiss_hover_preview(&mut self) -> bool {
        self.hover_preview.take().is_some()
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
