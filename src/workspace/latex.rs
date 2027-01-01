//! Workspace coordination for LaTeX indexing, LSP attachment, inline diagnostics,
//! Find All References, Cross-File Safe Rename, animated Nav Drawer,
//! Hover Math Preview Popover, and Double-Click Formula Editor Modal.

use super::{
    Compile, Dismiss, LatexBold, LatexEmph, LatexFindReferences, LatexInlineMath,
    LatexRenameSymbol, Workspace,
};
use crate::files;
use crate::latex::{
    HoverPreviewContent, ImageThumbSlot, LatexFormulaEditorState, LatexHoverPreview, LatexNavTab,
    RenameDialogState,
    lsp::{LatexLspProvider, attach_latex_lsp, sync_editor_diagnostics},
    math_preview,
    nav_panel::{self, NavDrawerParams, NavPanelCallbacks},
    references,
};
use crate::storage;
use folio_latex_core::navigation::{RenameableKind, SymbolAtCursor};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _,
    IntoElement as _, Modifiers, ParentElement as _, Pixels, Point, Styled as _, Window,
    component::input::{EditorState, InputEvent, InputHitArea, InputState, RopeExt as _},
    div,
};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

impl Workspace {
    pub(super) fn reset_latex_on_project_switch(&mut self) {
        self.latex.reset_project();
    }

    pub(super) fn refresh_latex_index(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.projects.directory().cloned() else {
            return;
        };
        let root = project.root_path();
        let all_files: Vec<String> = self
            .tree
            .files()
            .iter()
            .map(|f| f.path.clone())
            .collect();
        self.latex.update_project_files(&root, all_files);

        let main_file = self
            .compile_target()
            .filter(|t| files::is_tex(Path::new(t)))
            .or_else(|| (!project.main_file.is_empty()).then(|| project.main_file.clone()));
        let work_dir = storage::data_directory().ok().map(|d| {
            crate::build::compiler::work_dir_for(
                &d.join("builds"),
                &project.id,
                main_file.as_deref().unwrap_or(""),
            )
        });
        let synctex = self.build.synctex().cloned();
        let requested_version = self.latex.index_version;

        cx.spawn(async move |this, cx| {
            let built_index = cx
                .background_executor()
                .spawn(async move {
                    let mut idx = folio_latex_core::index::scan_project(
                        &root,
                        main_file.as_deref(),
                        work_dir.as_deref(),
                    );
                    if let Some(ctx) = synctex.as_ref()
                        && ctx.has_map()
                        && !idx.headings.is_empty()
                    {
                        let queries: Vec<(String, u32)> = idx
                            .headings
                            .iter()
                            .map(|h| (h.path.clone(), h.line))
                            .collect();
                        let pages = folio_latex_core::synctex::resolve_heading_pages(ctx, &queries);
                        for (heading, page) in idx.headings.iter_mut().zip(pages) {
                            heading.pdf_page = page;
                        }
                    }
                    idx
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.latex.index_version != requested_version {
                    return;
                }
                *app.latex.index.write().expect("LaTeX index lock") = Arc::new(built_index);
                app.latex.index_version = app.latex.index_version.wrapping_add(1);
                app.latex.graphics_probe_cache.clear();
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn attach_latex_editor(
        &self,
        rel_path: &str,
        editor: &Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        let is_tex_or_bib = files::is_tex(Path::new(rel_path))
            || Path::new(rel_path)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("bib"));
        if !is_tex_or_bib {
            return;
        }
        let provider = LatexLspProvider {
            file_rel_path: rel_path.replace('\\', "/"),
            project_root: self.latex.project_root.clone(),
            index: self.latex.index.clone(),
            project_files: self.latex.project_files.clone(),
            texlab: self.latex.texlab.clone(),
        };
        let app = cx.entity();
        let on_open = Rc::new(move |file: String, line: u32, window: &mut Window, cx: &mut gpui_kit::App| {
            app.update(cx, |app, cx| {
                app.open_source_at_line(&file, line, window, cx);
            });
        });
        let build_diags = self.build.diagnostics().to_vec();
        let rel = rel_path.to_owned();
        editor.update(cx, |ed, cx| {
            attach_latex_lsp(ed, provider, on_open);
            if files::is_tex(Path::new(&rel)) {
                crate::latex::sync_editor_folds(ed, cx);
            }
            if !build_diags.is_empty() {
                sync_editor_diagnostics(ed, &rel, &build_diags, &[], cx);
            }
        });
    }

    pub(super) fn sync_latex_diagnostics_to_open_editors(&mut self, cx: &mut Context<Self>) {
        let build_diags = self.build.diagnostics().to_vec();
        let targets: Vec<(String, Entity<EditorState>)> = self
            .documents
            .open_editors()
            .filter(|(path, _)| {
                files::is_tex(Path::new(path))
                    || Path::new(path)
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("bib"))
            })
            .map(|(path, ed)| (path.to_owned(), ed.clone()))
            .collect();
        for (path, editor) in targets {
            editor.update(cx, |ed, cx| {
                sync_editor_diagnostics(ed, &path, &build_diags, &[], cx);
            });
        }
    }

    fn active_tex_editor(&self, cx: &gpui_kit::App) -> Option<(String, Entity<EditorState>)> {
        let active = self.documents.active();
        if active.is_empty() || !files::is_tex(Path::new(active)) {
            return None;
        }
        let editor = self.documents.open_editor(active)?;
        let _ = editor.read(cx);
        Some((active.to_owned(), editor.clone()))
    }

    fn open_buffers_snapshot(&self) -> BTreeMap<String, String> {
        self.documents.open_buffers_snapshot()
    }

    /// Ctrl+hover over a figure reference (`\includegraphics` / `\ref{fig:...}`) or math
    /// expression in `.tex` opens a compact lightweight preview card directly above/below it.
    pub(super) fn latex_handle_editor_mouse_move(
        &mut self,
        path: &str,
        editor: &Entity<EditorState>,
        position: Point<Pixels>,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        self.latex.last_editor_mouse = Some((path.to_owned(), position));
        if !modifiers.control {
            if self.latex.dismiss_hover_preview() {
                cx.notify();
            }
            return;
        }
        self.latex_evaluate_ctrl_hover(path, editor, position, cx);
    }

    pub(super) fn latex_handle_modifiers_changed(
        &mut self,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) {
        if !modifiers.control {
            if self.latex.dismiss_hover_preview() {
                cx.notify();
            }
            return;
        }
        let Some((path, position)) = self.latex.last_editor_mouse.clone() else {
            return;
        };
        if path != self.documents.active() || !files::is_tex(Path::new(&path)) {
            return;
        }
        let Some(editor) = self.documents.open_editor(&path).cloned() else {
            return;
        };
        self.latex_evaluate_ctrl_hover(&path, &editor, position, cx);
    }

    pub(super) fn schedule_latex_fold_sync(
        &mut self,
        editor: Entity<EditorState>,
        cx: &mut Context<Self>,
    ) {
        self.latex.fold_sync_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let _ = editor.update(cx, |ed, cx| {
                crate::latex::sync_editor_folds(ed, cx);
            });
        }));
    }

    fn latex_evaluate_ctrl_hover(
        &mut self,
        path: &str,
        editor: &Entity<EditorState>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.latex.math_editor.is_some() || self.latex.rename.is_some() {
            if self.latex.dismiss_hover_preview() {
                cx.notify();
            }
            return;
        }
        let hit_info = {
            let ed = editor.read(cx);
            ed.hit_test(position).and_then(|h| match h.area {
                InputHitArea::Text { offset, .. } => {
                    let rope = ed.text();
                    let len = rope.len();
                    Some((offset.min(len), len))
                }
                _ => None,
            })
        };
        let Some((offset, doc_len)) = hit_info else {
            if self.latex.dismiss_hover_preview() {
                cx.notify();
            }
            return;
        };

        // Fast path: cursor is still inside the exact same hovered range & document length.
        if let Some(cur) = self.latex.hover_preview.as_mut()
            && cur.file_path == path
            && cur.doc_len == doc_len
            && offset >= cur.range.start
            && offset <= cur.range.end
        {
            return;
        }

        // Extract only the current line (for graphics/ref symbols) and a ±8 KiB window (for math)
        // instead of flattening the entire `.tex` Rope on every mouse movement.
        let (line_start, line_text, win_start, win_text) = {
            let ed = editor.read(cx);
            let rope = ed.text();
            let pos = rope.offset_to_position(offset);
            let line_start = rope.line_start_offset(pos.line as usize);
            let line_text = rope.slice_line(pos.line as usize).to_string();

            let start_row = rope.offset_to_point(offset.saturating_sub(8 * 1024)).row;
            let win_start = rope.line_start_offset(start_row);
            let end_row = rope
                .offset_to_point(offset.saturating_add(8 * 1024).min(doc_len))
                .row;
            let win_end = if end_row + 1 < rope.lines_len() {
                rope.line_start_offset(end_row + 1)
            } else {
                doc_len
            };
            let win_slice = rope.slice(win_start..win_end);
            let win_text = win_slice
                .as_str()
                .map(Cow::Borrowed)
                .unwrap_or_else(|| Cow::Owned(win_slice.to_string()))
                .into_owned();
            (line_start, line_text, win_start, win_text)
        };
        let local_line_offset = offset.saturating_sub(line_start).min(line_text.len());

        // 1. Check figure thumbnail target (`\includegraphics{...}` or `\ref{fig:...}` with image).
        let index = self.latex.snapshot_index();
        let index_version = self.latex.index_version;
        let project_root = self
            .projects
            .directory()
            .map(|p| p.root_path())
            .or_else(|| Path::new(path).parent().map(Path::to_path_buf));
        if let Some(root) = project_root.as_deref()
            && let Some((local_range, abs_path, rel_label)) = resolve_hovered_image_cached(
                root,
                path,
                &line_text,
                local_line_offset,
                &index,
                index_version,
                &mut self.latex.graphics_probe_cache,
            )
        {
            let range = (line_start + local_range.start)..(line_start + local_range.end);
            self.ensure_latex_image_thumb(&abs_path, cx);
            let content = HoverPreviewContent::Image {
                abs_path,
                rel_label,
            };
            let same = self.latex.hover_preview.as_ref().is_some_and(|cur| {
                cur.file_path == path && cur.range == range && cur.content == content
            });
            if !same {
                self.latex.hover_seq = self.latex.hover_seq.wrapping_add(1);
                self.latex.hover_preview = Some(LatexHoverPreview {
                    file_path: path.to_owned(),
                    range,
                    doc_len,
                    content,
                    anchor: position,
                    seq: self.latex.hover_seq,
                });
                cx.notify();
            }
            return;
        }

        // 2. Check math expression (`$...$`, `$$...$$`, `\[...\]`, `equation`, `align`, ...).
        let local_win_offset = offset.saturating_sub(win_start).min(win_text.len());
        if let Some(math) = folio_latex_core::editing::math_at_cursor(&win_text, local_win_offset) {
            let range = (win_start + math.range.start)..(win_start + math.range.end);
            let same = self.latex.hover_preview.as_ref().is_some_and(|cur| {
                cur.file_path == path
                    && cur.range == range
                    && matches!(
                        &cur.content,
                        HoverPreviewContent::Math { latex, display, index_version: ver, .. }
                            if *latex == math.latex && *display == math.display && *ver == index_version
                    )
            });
            if !same {
                let expanded_latex =
                    folio_latex_core::editing::expand_macros(&math.latex, &index.macros);
                let content = HoverPreviewContent::Math {
                    latex: math.latex,
                    expanded_latex,
                    index_version,
                    display: math.display,
                };
                self.latex.hover_seq = self.latex.hover_seq.wrapping_add(1);
                self.latex.hover_preview = Some(LatexHoverPreview {
                    file_path: path.to_owned(),
                    range,
                    doc_len,
                    content,
                    anchor: position,
                    seq: self.latex.hover_seq,
                });
                cx.notify();
            }
            return;
        }

        if self.latex.dismiss_hover_preview() {
            cx.notify();
        }
    }

    fn ensure_latex_image_thumb(&mut self, abs_path: &Path, cx: &mut Context<Self>) {
        if self.latex.image_thumbs.contains_key(abs_path) {
            return;
        }
        let key = abs_path.to_path_buf();
        self.latex
            .image_thumbs
            .insert(key.clone(), ImageThumbSlot::Loading);
        cx.spawn(async move |this, cx| {
            let decode_path = key.clone();
            let decoded = cx
                .background_executor()
                .spawn(async move { math_preview::decode_thumbnail_blocking(&decode_path) })
                .await;
            let slot = match decoded {
                Some((image, width, height)) => ImageThumbSlot::Ready {
                    image,
                    width,
                    height,
                },
                None => ImageThumbSlot::Failed,
            };
            let _ = this.update(cx, |app, cx| {
                app.latex.image_thumbs.insert(key, slot);
                cx.notify();
            });
        })
        .detach();
    }

    /// Double-clicking inside a `.tex` math expression opens the Markdown-style Formula Editor Modal.
    pub(super) fn latex_try_open_formula_modal_at(
        &mut self,
        path: &str,
        editor: &Entity<EditorState>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let found = {
            let ed = editor.read(cx);
            let Some(hit) = ed.hit_test(position) else {
                return false;
            };
            let InputHitArea::Text { offset, .. } = hit.area else {
                return false;
            };
            let text = ed.value().to_string();
            folio_latex_core::editing::math_at_cursor(&text, offset)
        };
        let Some(math) = found else {
            return false;
        };

        self.latex.hover_preview = None;
        let modal_editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("latex")
                .line_number(false)
                .default_value(math.raw_content)
        });
        modal_editor.update(cx, |ed, cx| ed.focus(window, cx));
        self.latex.math_editor = Some(LatexFormulaEditorState {
            file_path: path.to_owned(),
            content_range: math.content_range,
            display: math.display,
            editor: modal_editor,
            last_good: Rc::new(RefCell::new(None)),
            expanded_cache: Rc::new(RefCell::new(None)),
        });
        cx.notify();
        true
    }

    pub(super) fn latex_apply_formula_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.latex.math_editor.take() else {
            return;
        };
        let new_inner = session.editor.read(cx).value().to_string();
        if let Some(editor) = self.documents.open_editor(&session.file_path).cloned() {
            let current = editor.read(cx).value().to_string();
            if session.content_range.end <= current.len()
                && current.is_char_boundary(session.content_range.start)
                && current.is_char_boundary(session.content_range.end)
            {
                // Preserve leading/trailing newlines inside display math environments cleanly.
                let original_slice = &current[session.content_range.clone()];
                let replacement = if original_slice.starts_with('\n') && original_slice.ends_with('\n')
                {
                    let trimmed = new_inner.trim();
                    format!("\n{trimmed}\n")
                } else {
                    new_inner
                };
                let mut updated = String::with_capacity(current.len() + replacement.len());
                updated.push_str(&current[..session.content_range.start]);
                updated.push_str(&replacement);
                updated.push_str(&current[session.content_range.end..]);

                editor.update(cx, |ed, cx| {
                    ed.set_value(&updated, window, cx);
                    crate::latex::sync_editor_folds(ed, cx);
                    ed.focus(window, cx);
                });
                self.edit_document(&session.file_path, updated.clone(), cx);
                if let Some(reading_ed) = self.documents.reading_editor(&session.file_path).cloned()
                {
                    reading_ed.update(cx, |ed, cx| ed.set_value(&updated, window, cx));
                }
            } else {
                editor.update(cx, |ed, cx| ed.focus(window, cx));
            }
        }
        cx.notify();
    }

    pub(super) fn latex_cancel_formula_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(session) = self.latex.math_editor.take() {
            if let Some(editor) = self.documents.open_editor(&session.file_path).cloned() {
                editor.update(cx, |ed, cx| ed.focus(window, cx));
            }
            cx.notify();
        }
    }

    pub(super) fn latex_find_references(
        &mut self,
        _: &LatexFindReferences,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.projects.directory() else {
            return;
        };
        let Some((_path, editor)) = self.active_tex_editor(cx) else {
            return;
        };
        let (text, offset) = {
            let ed = editor.read(cx);
            (ed.value().to_string(), ed.selected_range().start)
        };
        let files: Vec<String> = self.tree.files().iter().map(|f| f.path.clone()).collect();
        let buffers = self.open_buffers_snapshot();
        match folio_latex_core::navigation::find_references(
            &project.root_path(),
            &text,
            offset,
            &files,
            &buffers,
        ) {
            Some(result) if !result.occurrences.is_empty() => {
                self.latex.references = Some(result);
                cx.notify();
            }
            _ => {
                self.report(crate::i18n::media::LATEX_FIND_REFS_NONE.get(), cx);
            }
        }
    }

    pub(super) fn latex_start_rename(
        &mut self,
        _: &LatexRenameSymbol,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((path, editor)) = self.active_tex_editor(cx) else {
            return;
        };
        if !editor.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        let (text, offset) = {
            let ed = editor.read(cx);
            (ed.value().to_string(), ed.selected_range().start)
        };
        let (original, kind_label) = match folio_latex_core::navigation::symbol_at_offset(&text, offset) {
            Some(SymbolAtCursor::LabelDef { label, .. } | SymbolAtCursor::LabelRef { label, .. }) => {
                (label, crate::i18n::media::LATEX_KIND_LABEL.get())
            }
            Some(SymbolAtCursor::Citation { key, .. }) => {
                (key, crate::i18n::media::LATEX_KIND_CITATION.get())
            }
            _ => {
                self.report(crate::i18n::media::LATEX_FIND_REFS_NONE.get(), cx);
                return;
            }
        };

        self.latex.hover_preview = None;
        let input = cx.new(|cx| InputState::new(window, cx).default_value(original.clone()));
        cx.subscribe_in(&input, window, |app, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                app.latex_confirm_rename(window, cx);
            }
        })
        .detach();
        input.update(cx, |inp, cx| inp.focus(window, cx));
        self.latex.rename = Some(RenameDialogState {
            original,
            kind_label,
            source_path: path,
            source_offset: offset,
            input,
            error: None,
        });
        cx.notify();
    }

    pub(super) fn latex_confirm_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.projects.directory().cloned() else {
            return;
        };
        let Some(rename) = self.latex.rename.as_ref() else {
            return;
        };
        let new_name = rename.input.read(cx).value().trim().to_string();
        let source_path = rename.source_path.clone();
        let source_offset = rename.source_offset;
        let source_text = self
            .documents
            .open_buffer_text(&source_path)
            .unwrap_or_default()
            .to_owned();

        let files: Vec<String> = self.tree.files().iter().map(|f| f.path.clone()).collect();
        let buffers = self.open_buffers_snapshot();
        let plans = match folio_latex_core::navigation::plan_rename(
            &project.root_path(),
            &source_text,
            source_offset,
            &new_name,
            &files,
            &buffers,
        ) {
            Ok(plans) => plans,
            Err(err) => {
                if let Some(state) = self.latex.rename.as_mut() {
                    state.error = Some(err);
                }
                cx.notify();
                return;
            }
        };

        let mut total_replacements = 0usize;
        let mut touched_files = 0usize;
        for plan in plans {
            total_replacements += plan.replacements;
            touched_files += 1;
            if let Some(editor) = self.documents.open_editor(&plan.path).cloned() {
                editor.update(cx, |ed, cx| ed.set_value(&plan.updated_content, window, cx));
                self.edit_document(&plan.path, plan.updated_content.clone(), cx);
                if let Some(reading_ed) = self.documents.reading_editor(&plan.path).cloned() {
                    reading_ed.update(cx, |ed, cx| ed.set_value(&plan.updated_content, window, cx));
                }
            } else {
                let abs = project.root_path().join(&plan.path);
                if let Err(err) = fs::write(&abs, &plan.updated_content) {
                    self.report(err, cx);
                    return;
                }
            }
        }

        self.latex.rename = None;
        self.latex.references = None;
        self.refresh_latex_index(cx);
        if total_replacements > 0 {
            self.report(
                crate::i18n::media::latex_rename_done(total_replacements, touched_files),
                cx,
            );
        }
        cx.notify();
    }

    pub(super) fn latex_toggle_bold(
        &mut self,
        _: &LatexBold,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.latex_toggle_format("textbf", window, cx);
    }

    pub(super) fn latex_toggle_emph(
        &mut self,
        _: &LatexEmph,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.latex_toggle_format("emph", window, cx);
    }

    pub(super) fn latex_toggle_inline_math(
        &mut self,
        _: &LatexInlineMath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.latex_toggle_format("$", window, cx);
    }

    fn latex_toggle_format(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_path, editor)) = self.active_tex_editor(cx) else {
            return;
        };
        if !editor.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        editor.update(cx, |ed, cx| {
            let text = ed.value().to_string();
            let sel = ed.selected_range();
            let edit = folio_latex_core::editing::toggle_inline_format(&text, sel, command);
            crate::latex::apply_smart_edit(ed, edit, window, cx);
        });
    }

    pub(super) fn latex_insert_ref(
        &mut self,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((_path, editor)) = self.active_tex_editor(cx) else {
            return;
        };
        let snippet = format!("\\ref{{{label}}}");
        editor.update(cx, |ed, cx| {
            ed.insert(snippet, window, cx);
            ed.focus(window, cx);
        });
    }

    pub(super) fn latex_try_smart_enter(
        &mut self,
        path: &str,
        editor: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !files::is_tex(Path::new(path)) {
            return false;
        }
        let edit = {
            let ed = editor.read(cx);
            let sel = ed.selected_range();
            if !sel.is_empty() {
                return false;
            }
            let text = ed.value().to_string();
            folio_latex_core::editing::smart_enter_after_newline(&text, sel.start)
        };
        let Some(edit) = edit else {
            return false;
        };
        editor.update(cx, |ed, cx| {
            crate::latex::apply_smart_edit(ed, edit, window, cx);
        });
        true
    }

    pub(super) fn render_latex_nav_drawer(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Option<AnyElement>) {
        // Short-circuit when drawer is closed and settled: skip index snapshot, cursor lookup, and closures.
        let progress = nav_panel::drawer_progress(self.latex.nav_open, window, cx);
        if !self.latex.nav_open && progress <= 0.001 {
            return (None, None);
        }

        let index = self.latex.snapshot_index();
        let active_file = self.documents.active().to_owned();
        let active_line = self
            .active_text_cursor(cx)
            .map(|(_, line, _)| line)
            .unwrap_or(1);

        let app_tab = cx.entity();
        let app_fold = cx.entity();
        let app_jump = cx.entity();
        let app_ref = cx.entity();
        let app_drag = cx.entity();

        nav_panel::render_drawer(
            NavDrawerParams {
                open: self.latex.nav_open,
                width: self.latex.nav_width,
                index: &index,
                active_file: &active_file,
                active_line,
                tab: self.latex.nav_tab,
                tab_selection: self.latex.nav_tab_selection.clone(),
                collapsed: &self.latex.collapsed_outline,
            },
            NavPanelCallbacks {
                on_select_tab: Rc::new(move |tab: LatexNavTab, _, cx| {
                    app_tab.update(cx, |app, cx| {
                        if app.latex.nav_tab != tab {
                            app.latex.nav_tab = tab;
                            cx.notify();
                        }
                    });
                }),
                on_toggle_fold: Rc::new(move |idx: usize, _, cx| {
                    app_fold.update(cx, |app, cx| {
                        if !app.latex.collapsed_outline.remove(&idx) {
                            app.latex.collapsed_outline.insert(idx);
                        }
                        cx.notify();
                    });
                }),
                on_jump: Rc::new(move |file, line, window, cx| {
                    app_jump.update(cx, |app, cx| {
                        app.open_source_at_line(&file, line, window, cx);
                    });
                }),
                on_insert_ref: Rc::new(move |label, window, cx| {
                    app_ref.update(cx, |app, cx| {
                        app.latex_insert_ref(&label, window, cx);
                    });
                }),
                on_start_drag: Rc::new(move |start_x: f32, _, cx| {
                    app_drag.update(cx, |app, _| {
                        app.latex.nav_drag = Some((start_x, app.latex.nav_width));
                    });
                }),
            },
            progress,
            window,
            cx,
        )
    }

    pub(super) fn render_latex_hover_preview(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let hover = self.latex.hover_preview.as_ref()?;
        if hover.file_path != self.documents.active() || self.latex.math_editor.is_some() {
            return None;
        }
        let index = self.latex.snapshot_index();
        math_preview::render_hover_preview(
            hover,
            &self.math,
            &index.macros,
            self.latex.index_version,
            &self.latex.math_last_good,
            &self.latex.image_thumbs,
            window,
            cx,
        )
    }

    pub(super) fn render_latex_formula_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let session = self.latex.math_editor.as_ref()?;
        let index = self.latex.snapshot_index();
        let app_apply = cx.entity();
        let app_cancel = cx.entity();
        let editor_font_family =
            crate::model::monospace_family(&self.settings.editor_font).to_owned();
        let editor_font_size = self.settings.editor_font_size as f32;
        let modal = math_preview::render_formula_editor_modal(
            session,
            &self.math,
            &index.macros,
            self.latex.index_version,
            editor_font_family,
            editor_font_size,
            Rc::new(move |window, cx| {
                app_apply.update(cx, |app, cx| app.latex_apply_formula_editor(window, cx));
            }),
            Rc::new(move |window, cx| {
                app_cancel.update(cx, |app, cx| app.latex_cancel_formula_editor(window, cx));
            }),
            cx,
        );
        // Must be `.absolute().inset_0()` so the modal's translucent backdrop overlays
        // the live workspace rather than displacing it in the root flex column.
        Some(
            div()
                .absolute()
                .inset_0()
                .capture_action(cx.listener(|app, _: &Compile, window, cx| {
                    app.latex_apply_formula_editor(window, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(|app, _: &Dismiss, window, cx| {
                    app.latex_cancel_formula_editor(window, cx);
                    cx.stop_propagation();
                }))
                .child(modal)
                .into_any_element(),
        )
    }

    pub(super) fn render_latex_references_drawer(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let result = self.latex.references.as_ref()?;
        let app_jump = cx.entity();
        let app_close = cx.entity();
        Some(references::render_references_drawer(
            result,
            Rc::new(move |file, line, window, cx| {
                app_jump.update(cx, |app, cx| {
                    app.open_source_at_line(&file, line, window, cx);
                });
            }),
            Rc::new(move |_, cx| {
                app_close.update(cx, |app, cx| {
                    app.latex.references = None;
                    cx.notify();
                });
            }),
            window,
            cx,
        ))
    }

    pub(super) fn render_latex_rename_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.latex.rename.as_ref()?;
        let app_ok = cx.entity();
        let app_cancel = cx.entity();
        Some(references::render_rename_bar(
            state,
            Rc::new(move |window, cx| {
                app_ok.update(cx, |app, cx| app.latex_confirm_rename(window, cx));
            }),
            Rc::new(move |_, cx| {
                app_cancel.update(cx, |app, cx| {
                    app.latex.rename = None;
                    cx.notify();
                });
            }),
        ))
    }

    #[allow(dead_code)]
    fn _kind_guard(_k: RenameableKind) {}
}

fn resolve_hovered_image_cached(
    project_root: &Path,
    current_rel: &str,
    line_text: &str,
    local_offset: usize,
    index: &folio_latex_core::index::ProjectIndex,
    index_version: u64,
    cache: &mut std::collections::HashMap<(String, String, u64), Option<(PathBuf, String)>>,
) -> Option<(std::ops::Range<usize>, PathBuf, String)> {
    let (source, target, range) = match folio_latex_core::navigation::symbol_at_offset(line_text, local_offset)? {
        SymbolAtCursor::GraphicsFile { target, range } => (current_rel, target, range),
        SymbolAtCursor::LabelRef { label, range } | SymbolAtCursor::LabelDef { label, range } => {
            let def = index.labels.iter().find(|l| l.label == label)?;
            let img = def.image_path.as_deref()?;
            (def.path.as_str(), img.to_owned(), range)
        }
        _ => return None,
    };
    let key = (source.to_owned(), target.clone(), index_version);
    if let Some(cached) = cache.get(&key) {
        return cached
            .as_ref()
            .map(|(abs, rel)| (range, abs.clone(), rel.clone()));
    }
    let resolved = folio_latex_core::navigation::resolve_graphics_target(
        project_root,
        source,
        &target,
        &index.graphics_paths,
    )
    .and_then(|rel| {
        let abs = project_root.join(&rel);
        abs.is_file().then_some((abs, rel))
    });
    if cache.len() > 256 {
        cache.clear();
    }
    cache.insert(key, resolved.clone());
    resolved.map(|(abs, rel)| (range, abs, rel))
}
