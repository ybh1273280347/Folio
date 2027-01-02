//! Native `gpui-kit` LSP bridge (`CompletionProvider`, `HoverProvider`,
//! `DefinitionProvider`, `ShowDocumentHandler`, and inline `DiagnosticSet` sync)
//! powered by `folio-latex-core` + optional `TexLab`.

use super::CiteScholarMeta;
use folio_latex_core::completion::{self, CompletionKind};
use folio_latex_core::diagnostics::localize_diagnostic_message;
use folio_latex_core::index::ProjectIndex;
use folio_latex_core::navigation::{self, SymbolAtCursor};
use folio_latex_core::texlab::TexlabPool;
use folio_latex_core::{Diagnostic as CoreDiagnostic, DiagnosticLevel, UiLang};
use gpui_kit::{
    App, Context, Task, Window,
    component::{
        highlighter::{Diagnostic as KitDiagnostic, DiagnosticSeverity},
        input::{
            CompletionMenuOptions, CompletionProvider, DefinitionProvider, EditorState,
            HoverProvider, Position, Rope, RopeExt as _,
        },
    },
    px,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, RwLock};

pub(crate) type OpenLocationFn = Rc<dyn Fn(String, u32, &mut Window, &mut App)>;

#[derive(Clone)]
pub(crate) struct LatexLspProvider {
    pub(crate) file_rel_path: String,
    pub(crate) project_root: Arc<RwLock<PathBuf>>,
    pub(crate) index: Arc<RwLock<Arc<ProjectIndex>>>,
    pub(crate) project_files: Arc<RwLock<Arc<Vec<String>>>>,
    pub(crate) cite_scholar_meta: Arc<RwLock<HashMap<String, CiteScholarMeta>>>,
    pub(crate) texlab: Arc<Mutex<TexlabPool>>,
}

fn current_ui_lang() -> UiLang {
    match crate::i18n::locale() {
        crate::i18n::Locale::ZhCn => UiLang::Zh,
        crate::i18n::Locale::En => UiLang::En,
    }
}

/// Attach LaTeX completion, hover, definition, and cross-file jump handlers to an `EditorState`.
pub(crate) fn attach_latex_lsp(
    editor: &mut EditorState,
    provider: LatexLspProvider,
    on_open_location: OpenLocationFn,
) {
    let provider_rc = Rc::new(provider);
    let lsp = editor.lsp_mut();
    lsp.completion_menu = CompletionMenuOptions {
        max_width: px(380.),
    };
    lsp.completion_provider = Some(provider_rc.clone());
    lsp.hover_provider = Some(provider_rc.clone());
    lsp.definition_provider = Some(provider_rc.clone());
    lsp.show_document = Some(Rc::new(move |params, window, cx| {
        let uri_str = params.uri.as_str();
        let line_1based = params
            .selection
            .as_ref()
            .map_or(1, |r| r.start.line + 1);
        if let Some(rel) = uri_str.strip_prefix("folio-latex:///") {
            // show_document runs inside the source editor's update. A jump can update it again.
            let open = on_open_location.clone();
            let path = rel.to_owned();
            window.defer(cx, move |window, cx| {
                open(path, line_1based, window, cx);
            });
            return true;
        }
        false
    }));
}

/// Push structured build diagnostics (and optional TexLab diagnostics) for `file_rel_path`
/// into the editor's native inline squiggle & hover `DiagnosticSet`.
pub(crate) fn sync_editor_diagnostics(
    editor: &mut EditorState,
    file_rel_path: &str,
    build_diagnostics: &[CoreDiagnostic],
    texlab_diagnostics: &[CoreDiagnostic],
    cx: &mut Context<EditorState>,
) {
    let norm_target = file_rel_path.trim().replace('\\', "/");
    let rope = editor.text().clone();
    let Some(set) = editor.diagnostics_mut() else {
        return;
    };
    set.reset(&rope);

    let lang = current_ui_lang();
    let all = build_diagnostics.iter().chain(texlab_diagnostics.iter());
    for diag in all {
        let matches_file = diag
            .file
            .as_deref()
            .map(|f| f.trim().replace('\\', "/"))
            .is_some_and(|f| f.eq_ignore_ascii_case(&norm_target));
        if !matches_file {
            continue;
        }
        let line_0 = diag.line.unwrap_or(1).saturating_sub(1);
        let line_len = rope
            .slice_line(line_0 as usize)
            .to_string()
            .trim_end_matches(&['\r', '\n'][..])
            .len() as u32;
        let start = Position::new(line_0, 0);
        let end = Position::new(line_0, line_len.max(1));
        let severity = match diag.level {
            DiagnosticLevel::Error => DiagnosticSeverity::Error,
            DiagnosticLevel::Warning => DiagnosticSeverity::Warning,
            DiagnosticLevel::Info => DiagnosticSeverity::Info,
        };
        let msg = localize_diagnostic_message(diag, lang);
        let mut kit_diag = KitDiagnostic::new(start..end, msg);
        kit_diag.severity = severity;
        kit_diag.source = Some("LaTeX".into());
        set.push(kit_diag);
    }
    cx.notify();
}

fn build_native_completion_items(
    line_prefix: &str,
    line_start_offset: usize,
    rope: &Rope,
    idx: &ProjectIndex,
    proj_files: &[String],
    lang: UiLang,
) -> Vec<lsp_types::CompletionItem> {
    let native =
        completion::complete_at_localized(line_prefix, line_prefix.len(), idx, proj_files, lang);
    native
        .into_iter()
        .map(|item| {
            let start = rope.offset_to_position(line_start_offset + item.replace_range.start);
            let end = rope.offset_to_position(line_start_offset + item.replace_range.end);
            let kind = match item.kind {
                CompletionKind::Citation => lsp_types::CompletionItemKind::REFERENCE,
                CompletionKind::Reference => lsp_types::CompletionItemKind::VALUE,
                CompletionKind::File => lsp_types::CompletionItemKind::FILE,
                CompletionKind::Environment => lsp_types::CompletionItemKind::MODULE,
                CompletionKind::Macro => lsp_types::CompletionItemKind::FUNCTION,
                CompletionKind::Command => lsp_types::CompletionItemKind::KEYWORD,
            };
            // Keep `detail: None` because `gpui-kit`'s `CompletionMenuItem` renders `detail`
            // in italic; surface the localized upright description via `documentation` instead.
            let doc_md = item.documentation.or(item.detail);
            lsp_types::CompletionItem {
                label: item.label.clone(),
                kind: Some(kind),
                detail: None,
                documentation: doc_md.map(|md| {
                    lsp_types::Documentation::MarkupContent(lsp_types::MarkupContent {
                        kind: lsp_types::MarkupKind::Markdown,
                        value: md,
                    })
                }),
                sort_text: Some(format!("{}_{}", item.sort_rank, item.label)),
                text_edit: Some(lsp_types::CompletionTextEdit::Edit(lsp_types::TextEdit {
                    range: lsp_types::Range::new(start, end),
                    new_text: item.insert_text,
                })),
                ..Default::default()
            }
        })
        .collect()
}

impl CompletionProvider for LatexLspProvider {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        _trigger: lsp_types::CompletionContext,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<gpui_kit::Result<lsp_types::CompletionResponse>> {
        let offset = offset.min(text.len());
        let pos = text.offset_to_position(offset);
        let line_start = text.line_start_offset(pos.line as usize);
        let line_slice = text.slice(line_start..offset);
        let line_prefix = line_slice
            .as_str()
            .map(std::borrow::Cow::Borrowed)
            .unwrap_or_else(|| std::borrow::Cow::Owned(line_slice.to_string()));
        let lang = current_ui_lang();
        let idx = self
            .index
            .read()
            .map(|g| Arc::clone(&g))
            .unwrap_or_else(|_| Arc::new(ProjectIndex::default()));
        let proj_files = self
            .project_files
            .read()
            .map(|g| Arc::clone(&g))
            .unwrap_or_else(|_| Arc::new(Vec::new()));
        let mut out = build_native_completion_items(
            &line_prefix,
            line_start,
            text,
            &idx,
            &proj_files,
            lang,
        );

        // When `texlab` is not installed (cached via `OnceLock`), return synchronously at 0ms
        // so fast typing never loses completion responses to `document_revision` mismatches.
        if !TexlabPool::available() {
            return Task::ready(Ok(lsp_types::CompletionResponse::Array(out)));
        }

        let source = text.to_string();
        let root_lock = self.project_root.clone();
        let texlab = self.texlab.clone();
        let rel_path = self.file_rel_path.clone();

        cx.background_executor().spawn(async move {
            let root = root_lock.read().map(|g| g.clone()).unwrap_or_default();
            if root.is_dir() {
                if let Ok(mut pool) = texlab.lock() {
                    if let Ok(extra) =
                        pool.completion(&root, &rel_path, &source, pos.line, pos.character)
                    {
                        for item in extra.into_iter().take(30) {
                            if out.iter().any(|existing| existing.label == item.label) {
                                continue;
                            }
                            out.push(lsp_types::CompletionItem {
                                label: item.label.clone(),
                                detail: None,
                                documentation: item.detail.map(|d| {
                                    lsp_types::Documentation::MarkupContent(
                                        lsp_types::MarkupContent {
                                            kind: lsp_types::MarkupKind::Markdown,
                                            value: d,
                                        },
                                    )
                                }),
                                insert_text: item.insert_text,
                                sort_text: Some(format!("9_{}", item.label)),
                                kind: Some(lsp_types::CompletionItemKind::TEXT),
                                ..Default::default()
                            });
                        }
                    }
                }
            }

            Ok(lsp_types::CompletionResponse::Array(out))
        })
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _cx: &mut App) -> bool {
        completion::is_trigger_text(new_text)
    }
}

impl HoverProvider for LatexLspProvider {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<gpui_kit::Result<Option<lsp_types::Hover>>> {
        let offset = offset.min(text.len());
        let pos = text.offset_to_position(offset);
        let line_start = text.line_start_offset(pos.line as usize);
        let line_text = text.slice_line(pos.line as usize).to_string();
        let local_offset = offset.saturating_sub(line_start).min(line_text.len());
        let rope_copy = text.clone();
        let root_lock = self.project_root.clone();
        let index = self.index.clone();
        let cite_meta = self.cite_scholar_meta.clone();
        let texlab = self.texlab.clone();
        let rel_path = self.file_rel_path.clone();
        let lang = current_ui_lang();

        cx.background_executor().spawn(async move {
            let root = root_lock.read().map(|g| g.clone()).unwrap_or_default();
            let idx = index
                .read()
                .map(|g| Arc::clone(&g))
                .unwrap_or_else(|_| Arc::new(ProjectIndex::default()));
            if let Some(mut info) =
                navigation::hover_info_localized(&root, &rel_path, &line_text, local_offset, &idx, lang)
            {
                if let Some(SymbolAtCursor::Citation { key, .. }) =
                    navigation::symbol_at_offset(&line_text, local_offset)
                    && let Ok(guard) = cite_meta.read()
                    && let Some(extra) = guard.get(&key)
                {
                    append_cite_scholar_hover_lines(&mut info.markdown, extra);
                }
                let start = rope_copy.offset_to_position(line_start + info.range.start);
                let end = rope_copy.offset_to_position(line_start + info.range.end);
                return Ok(Some(lsp_types::Hover {
                    contents: lsp_types::HoverContents::Markup(lsp_types::MarkupContent {
                        kind: lsp_types::MarkupKind::Markdown,
                        value: info.markdown,
                    }),
                    range: Some(lsp_types::Range::new(start, end)),
                }));
            }

            if TexlabPool::available() && root.is_dir() {
                let source = rope_copy.to_string();
                if let Ok(mut pool) = texlab.lock() {
                    if let Ok(Some(md)) =
                        pool.hover(&root, &rel_path, &source, pos.line, pos.character)
                    {
                        return Ok(Some(lsp_types::Hover {
                            contents: lsp_types::HoverContents::Markup(lsp_types::MarkupContent {
                                kind: lsp_types::MarkupKind::Markdown,
                                value: md,
                            }),
                            range: None,
                        }));
                    }
                }
            }

            Ok(None)
        })
    }
}

impl DefinitionProvider for LatexLspProvider {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _window: &mut Window,
        cx: &mut App,
    ) -> Task<gpui_kit::Result<Vec<lsp_types::LocationLink>>> {
        let offset = offset.min(text.len());
        let pos = text.offset_to_position(offset);
        let line_start = text.line_start_offset(pos.line as usize);
        let line_text = text.slice_line(pos.line as usize).to_string();
        let local_offset = offset.saturating_sub(line_start).min(line_text.len());
        let rope_copy = text.clone();
        let root_lock = self.project_root.clone();
        let index = self.index.clone();
        let texlab = self.texlab.clone();
        let rel_path = self.file_rel_path.clone();

        cx.background_executor().spawn(async move {
            let root = root_lock.read().map(|g| g.clone()).unwrap_or_default();
            let idx = index
                .read()
                .map(|g| Arc::clone(&g))
                .unwrap_or_else(|_| Arc::new(ProjectIndex::default()));

            if let Some(target) =
                navigation::resolve_definition(&root, &rel_path, &line_text, local_offset, &idx)
            {
                let origin = lsp_types::Range::new(
                    rope_copy.offset_to_position(line_start + target.origin_range.start),
                    rope_copy.offset_to_position(line_start + target.origin_range.end),
                );
                if let Some(link) = make_location_link(&target.path, target.line, Some(origin)) {
                    return Ok(vec![link]);
                }
            }

            if TexlabPool::available() && root.is_dir() {
                let source = rope_copy.to_string();
                if let Ok(mut pool) = texlab.lock() {
                    if let Ok(Some(loc)) =
                        pool.definition(&root, &rel_path, &source, pos.line, pos.character)
                    {
                        if let Some(link) = make_location_link(&loc.path, loc.line, None) {
                            return Ok(vec![link]);
                        }
                    }
                }
            }

            Ok(Vec::new())
        })
    }
}

fn make_location_link(
    rel_path: &str,
    line_1based: u32,
    origin: Option<lsp_types::Range>,
) -> Option<lsp_types::LocationLink> {
    let clean = rel_path.replace('\\', "/");
    let uri: lsp_types::Uri = format!("folio-latex:///{clean}").parse().ok()?;
    let line_0 = line_1based.saturating_sub(1);
    let target_range = lsp_types::Range::new(Position::new(line_0, 0), Position::new(line_0, 0));
    Some(lsp_types::LocationLink {
        origin_selection_range: origin,
        target_uri: uri,
        target_range,
        target_selection_range: target_range,
    })
}

fn append_cite_scholar_hover_lines(md: &mut String, meta: &CiteScholarMeta) {
    let mut parts = Vec::new();
    if let Some(count) = meta.citation_count {
        parts.push(crate::i18n::media::latex_hover_citations(
            &format_citation_count(count),
        ));
    }
    if let Some(venue) = meta.published_venue.as_deref() {
        parts.push(crate::i18n::media::latex_hover_published_venue(
            venue,
            meta.published_year,
        ));
    }
    if !parts.is_empty() {
        md.push_str("\n\n");
        md.push_str(&parts.join(" · "));
    }
    if let Some(pdf) = meta.imported_pdf_rel.as_deref() {
        md.push_str("\n\n");
        md.push_str(&crate::i18n::media::latex_hover_local_pdf(pdf));
    }
}

fn format_citation_count(n: i64) -> String {
    if n >= 1000 {
        let s = n.to_string();
        let mut out = String::with_capacity(s.len() + s.len() / 3);
        for (i, ch) in s.chars().rev().enumerate() {
            if i > 0 && i % 3 == 0 {
                out.push(',');
            }
            out.push(ch);
        }
        out.chars().rev().collect()
    } else {
        n.to_string()
    }
}
