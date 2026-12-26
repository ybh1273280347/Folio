//! Native `gpui-kit` LSP bridge (`CompletionProvider`, `HoverProvider`,
//! `DefinitionProvider`, `ShowDocumentHandler`, and inline `DiagnosticSet` sync)
//! powered by `folio-latex-core` + optional `TexLab`.

use folio_latex_core::completion::{self, CompletionKind};
use folio_latex_core::index::ProjectIndex;
use folio_latex_core::navigation;
use folio_latex_core::texlab::TexlabPool;
use folio_latex_core::{Diagnostic as CoreDiagnostic, DiagnosticLevel};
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
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, RwLock};

pub(crate) type OpenLocationFn = Rc<dyn Fn(String, u32, &mut Window, &mut App)>;

#[derive(Clone)]
pub(crate) struct LatexLspProvider {
    pub(crate) file_rel_path: String,
    pub(crate) project_root: Arc<RwLock<PathBuf>>,
    pub(crate) index: Arc<RwLock<ProjectIndex>>,
    pub(crate) project_files: Arc<RwLock<Vec<String>>>,
    pub(crate) texlab: Arc<Mutex<TexlabPool>>,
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
        max_width: px(420.),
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
            on_open_location(rel.to_string(), line_1based, window, cx);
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
        let mut kit_diag = KitDiagnostic::new(start..end, diag.message.clone());
        kit_diag.severity = severity;
        kit_diag.source = Some("LaTeX".into());
        set.push(kit_diag);
    }
    cx.notify();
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
        let source = text.to_string();
        let rope_copy = text.clone();
        let index = self.index.clone();
        let files = self.project_files.clone();
        let root_lock = self.project_root.clone();
        let texlab = self.texlab.clone();
        let rel_path = self.file_rel_path.clone();
        let pos = text.offset_to_position(offset);

        cx.background_executor().spawn(async move {
            let idx = index.read().map(|g| g.clone()).unwrap_or_default();
            let proj_files = files.read().map(|g| g.clone()).unwrap_or_default();
            let native = completion::complete_at(&source, offset, &idx, &proj_files);

            let mut out: Vec<lsp_types::CompletionItem> = native
                .into_iter()
                .map(|item| {
                    let start = rope_copy.offset_to_position(item.replace_range.start);
                    let end = rope_copy.offset_to_position(item.replace_range.end);
                    let kind = match item.kind {
                        CompletionKind::Citation => lsp_types::CompletionItemKind::REFERENCE,
                        CompletionKind::Reference => lsp_types::CompletionItemKind::VALUE,
                        CompletionKind::File => lsp_types::CompletionItemKind::FILE,
                        CompletionKind::Environment => lsp_types::CompletionItemKind::MODULE,
                        CompletionKind::Macro => lsp_types::CompletionItemKind::FUNCTION,
                        CompletionKind::Command => lsp_types::CompletionItemKind::KEYWORD,
                    };
                    lsp_types::CompletionItem {
                        label: item.label.clone(),
                        kind: Some(kind),
                        detail: item.detail,
                        documentation: item.documentation.map(|md| {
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
                .collect();

            // Merge TexLab completions if `texlab` is installed and available.
            if TexlabPool::available() {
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
                                    detail: item.detail,
                                    insert_text: item.insert_text,
                                    sort_text: Some(format!("9_{}", item.label)),
                                    kind: Some(lsp_types::CompletionItemKind::TEXT),
                                    ..Default::default()
                                });
                            }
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
        let source = text.to_string();
        let rope_copy = text.clone();
        let index = self.index.clone();
        let root_lock = self.project_root.clone();
        let texlab = self.texlab.clone();
        let rel_path = self.file_rel_path.clone();
        let pos = text.offset_to_position(offset);

        cx.background_executor().spawn(async move {
            let root = root_lock.read().map(|g| g.clone()).unwrap_or_default();
            let idx = index.read().map(|g| g.clone()).unwrap_or_default();
            if let Some(info) = navigation::hover_info(&root, &source, offset, &idx) {
                let start = rope_copy.offset_to_position(info.range.start);
                let end = rope_copy.offset_to_position(info.range.end);
                return Ok(Some(lsp_types::Hover {
                    contents: lsp_types::HoverContents::Markup(lsp_types::MarkupContent {
                        kind: lsp_types::MarkupKind::Markdown,
                        value: info.markdown,
                    }),
                    range: Some(lsp_types::Range::new(start, end)),
                }));
            }

            if TexlabPool::available() && root.is_dir() {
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
        let source = text.to_string();
        let rope_copy = text.clone();
        let index = self.index.clone();
        let root_lock = self.project_root.clone();
        let texlab = self.texlab.clone();
        let rel_path = self.file_rel_path.clone();
        let pos = text.offset_to_position(offset);

        cx.background_executor().spawn(async move {
            let root = root_lock.read().map(|g| g.clone()).unwrap_or_default();
            let idx = index.read().map(|g| g.clone()).unwrap_or_default();
            if let Some(def) =
                navigation::resolve_definition(&root, &rel_path, &source, offset, &idx)
            {
                let origin = lsp_types::Range::new(
                    rope_copy.offset_to_position(def.origin_range.start),
                    rope_copy.offset_to_position(def.origin_range.end),
                );
                if let Ok(uri) = format!("folio-latex:///{}", def.path).parse::<lsp_types::Uri>() {
                    let target_line = def.line.saturating_sub(1);
                    let target_range = lsp_types::Range::new(
                        Position::new(target_line, 0),
                        Position::new(target_line, 0),
                    );
                    return Ok(vec![lsp_types::LocationLink {
                        origin_selection_range: Some(origin),
                        target_uri: uri,
                        target_range,
                        target_selection_range: target_range,
                    }]);
                }
            }

            if TexlabPool::available() && root.is_dir() {
                if let Ok(mut pool) = texlab.lock() {
                    if let Ok(Some(loc)) =
                        pool.definition(&root, &rel_path, &source, pos.line, pos.character)
                    {
                        if let Ok(uri) =
                            format!("folio-latex:///{}", loc.path).parse::<lsp_types::Uri>()
                        {
                            let target_line = loc.line.saturating_sub(1);
                            let target_range = lsp_types::Range::new(
                                Position::new(target_line, 0),
                                Position::new(target_line, 0),
                            );
                            return Ok(vec![lsp_types::LocationLink {
                                origin_selection_range: None,
                                target_uri: uri,
                                target_range,
                                target_selection_range: target_range,
                            }]);
                        }
                    }
                }
            }

            Ok(Vec::new())
        })
    }
}
