//! Modal toolbox for non-destructive PDF operations (metadata, merge, split/extract,
//! page rotate/delete/reorder, and AES-256 encrypt/decrypt).
//!
//! Uses Folio's shared modal shell (`modal_presence_shell`), `TextField`, `button_primary`,
//! `button_secondary`, `SharedSelectionIndicator`, `SPACING`, and `RADIUS` tokens.

use super::Workspace;
use crate::{
    i18n::media as m,
    theme::color as rgb,
    ui::{RADIUS, SPACING, TextField},
};
use folio_pdf::ops::{self, OpsFailure, PdfDocumentInfo, PdfMetadata};
use folio_ui::SharedSelectionIndicator;
use gpui_kit::{
    assets::IconName,
    base::StyledExt,
    component::{input::InputState, scroll::ScrollableElement},
    prelude::FluentBuilder,
    *,
};
use crate::ui::{FolioMenu, FolioMenuItem};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PdfToolKind {
    Metadata,
    Merge,
    Split,
    EditPages,
    Security,
    ExportAnnotations,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum SplitMode {
    Extract,
    Every,
    Ranges,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EditPageMode {
    Rotate,
    Delete,
    Reorder,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum SecurityMode {
    Encrypt,
    Decrypt,
}

#[derive(Default)]
pub(super) struct PdfToolsState {
    open: bool,
    presence: crate::ui::MotionPresence,
    session: Option<PdfToolSession>,
}

impl PdfToolsState {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn dismiss(&mut self) {
        self.open = false;
    }
}

struct PdfToolSession {
    kind: PdfToolKind,
    /// Primary PDF path (used for Metadata/Split/EditPages/Security and output directory).
    source: PathBuf,
    /// Ordered list of PDFs for Merge mode.
    merge_files: Vec<PathBuf>,
    /// Loaded document summary (None while locked or failed to inspect).
    info: Option<PdfDocumentInfo>,
    /// Loaded annotation counts `(total, with_notes)` for `ExportAnnotations`.
    annot_summary: (usize, usize),
    locked: bool,
    busy: bool,
    error: Option<String>,
    // Sub-mode selection + shared sliding pill indicators
    split_mode: SplitMode,
    split_indicator: SharedSelectionIndicator<SplitMode>,
    edit_mode: EditPageMode,
    edit_indicator: SharedSelectionIndicator<EditPageMode>,
    rotate_angle: i32,
    angle_indicator: SharedSelectionIndicator<i32>,
    security_mode: SecurityMode,
    security_indicator: SharedSelectionIndicator<SecurityMode>,
    // Inputs
    open_password_input: Entity<InputState>,
    output_name_input: Entity<InputState>,
    title_input: Entity<InputState>,
    author_input: Entity<InputState>,
    subject_input: Entity<InputState>,
    keywords_input: Entity<InputState>,
    range_input: Entity<InputState>,
    chunk_size_input: Entity<InputState>,
    multi_ranges_input: Entity<InputState>,
    user_password_input: Entity<InputState>,
    owner_password_input: Entity<InputState>,
}

fn format_bytes(bytes: usize) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn default_output_name(source: &Path, suffix: &str) -> String {
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("document");
    format!("{stem}-{suffix}.pdf")
}

/// Build a non-destructive output path inside `dir`, rejecting path separators and auto-suffixing collisions.
pub(super) fn unique_pdf_output_path(dir: &Path, raw_name: &str, fallback_stem: &str) -> Result<PathBuf, String> {
    let trimmed = raw_name.trim();
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains("..") {
        return Err("输出文件名不能包含路径分隔符".to_owned());
    }
    let base = if trimmed.is_empty() {
        format!("{fallback_stem}.pdf")
    } else if trimmed.to_ascii_lowercase().ends_with(".pdf") {
        trimmed.to_owned()
    } else {
        format!("{trimmed}.pdf")
    };
    let candidate = dir.join(&base);
    if !candidate.exists() {
        return Ok(candidate);
    }
    let stem = Path::new(&base)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(fallback_stem);
    for n in 2..=9999 {
        let next = dir.join(format!("{stem}-{n}.pdf"));
        if !next.exists() {
            return Ok(next);
        }
    }
    Err("无法生成唯一输出文件名".to_owned())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| io::Error::other("无效输出目录"))?;
    fs::create_dir_all(parent)?;
    let mut staged = tempfile::NamedTempFile::new_in(parent)?;
    io::Write::write_all(&mut staged, bytes)?;
    staged.persist(path).map_err(|err| err.error)?;
    Ok(())
}

fn color_name_to_rgb(name: &str) -> [f32; 3] {
    let hex = crate::annotations::HIGHLIGHT_COLORS
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|(_, _, rgb)| *rgb)
        .unwrap_or(0xfacc15);
    [
        ((hex >> 16) & 0xff) as f32 / 255.0,
        ((hex >> 8) & 0xff) as f32 / 255.0,
        (hex & 0xff) as f32 / 255.0,
    ]
}

/// Load Folio's sidecar PDF marks for `source` and convert them into windowless
/// `ExportAnnotation` items, resolving text-only AI annotations via `folio_pdf::extract_page_text`
/// when stored rectangles are absent.
pub(super) fn annotations_to_export(
    source: &Path,
    pdf_bytes: &[u8],
    password: Option<&str>,
) -> Vec<ops::ExportAnnotation> {
    let items = crate::annotations::load_annotations(source);
    if items.is_empty() {
        return Vec::new();
    }
    let mut parsed_doc: Option<std::sync::Arc<folio_pdf::Document>> = None;
    let mut page_text_cache: std::collections::HashMap<usize, Option<folio_pdf::PageText>> =
        std::collections::HashMap::new();
    let mut out = Vec::with_capacity(items.len());

    for item in items {
        let mut rects: Vec<ops::ExportRect> = item
            .rects
            .iter()
            .map(|r| ops::ExportRect {
                x: r.x,
                y: r.y,
                w: r.w,
                h: r.h,
            })
            .collect();
        let region = item.region.map(|r| ops::ExportRect {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        });

        if rects.is_empty() && region.is_none() && !item.quote.trim().is_empty() {
            if parsed_doc.is_none() {
                let raw = std::sync::Arc::new(pdf_bytes.to_vec());
                parsed_doc = match password {
                    Some(pw) if !pw.is_empty() => folio_pdf::parse_with_password(raw, pw).ok(),
                    _ => folio_pdf::parse(raw).ok(),
                };
            }
            if let Some(doc) = parsed_doc.as_ref() {
                let pt = page_text_cache
                    .entry(item.page)
                    .or_insert_with(|| folio_pdf::extract_page_text(doc, item.page));
                if let Some(page_text) = pt.as_ref() {
                    rects = page_text
                        .locate(&item.quote, item.occurrence)
                        .into_iter()
                        .map(|r| ops::ExportRect {
                            x: r.x,
                            y: r.y,
                            w: r.w,
                            h: r.h,
                        })
                        .collect();
                }
            }
        }

        out.push(ops::ExportAnnotation {
            page: item.page,
            color_rgb: color_name_to_rgb(&item.color),
            has_highlight: !item.color.is_empty(),
            rects,
            region,
            comment: item.comment,
            quote: item.quote,
        });
    }
    out
}

impl Workspace {
    pub(super) fn open_pdf_tool(
        &mut self,
        kind: PdfToolKind,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(primary) = paths.first().cloned() else {
            return;
        };

        let (info, locked, initial_error) = match fs::read(&primary) {
            Ok(bytes) => match ops::inspect_info(&bytes, None) {
                Ok(info) => (Some(info), false, None),
                Err(OpsFailure::Locked) => (None, true, None),
                Err(err) => (None, false, Some(err.to_string())),
            },
            Err(err) => (None, false, Some(format!("读取 PDF 失败：{err}"))),
        };

        let default_suffix = match kind {
            PdfToolKind::Metadata => "meta",
            PdfToolKind::Merge => "merged",
            PdfToolKind::Split => "extracted",
            PdfToolKind::EditPages => "rotated",
            PdfToolKind::Security => {
                if locked || info.as_ref().is_some_and(|i| i.encrypted) {
                    "decrypted"
                } else {
                    "encrypted"
                }
            }
            PdfToolKind::ExportAnnotations => "annotated",
        };
        let annot_summary = if kind == PdfToolKind::ExportAnnotations {
            let items = crate::annotations::load_annotations(&primary);
            let with_notes = items.iter().filter(|i| i.has_note()).count();
            (items.len(), with_notes)
        } else {
            (0, 0)
        };
        let security_mode = if locked || info.as_ref().is_some_and(|i| i.encrypted) {
            SecurityMode::Decrypt
        } else {
            SecurityMode::Encrypt
        };
        let meta = info.as_ref().map(|i| i.metadata.clone()).unwrap_or_default();
        let default_out = default_output_name(&primary, default_suffix);

        let make_input = |value: String, placeholder: &str, masked: bool, window: &mut Window, cx: &mut Context<Self>| {
            let placeholder = placeholder.to_owned();
            cx.new(|cx| {
                let mut state = InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value);
                if masked {
                    state = state.masked(true);
                }
                state
            })
        };

        let open_password_input = make_input(String::new(), m::PDF_PASSWORD_OPEN.get(), true, window, cx);
        let output_name_input = make_input(default_out, "output.pdf", false, window, cx);
        let title_input = make_input(meta.title, m::PDF_META_TITLE_FIELD.get(), false, window, cx);
        let author_input = make_input(meta.author, m::PDF_META_AUTHOR_FIELD.get(), false, window, cx);
        let subject_input = make_input(meta.subject, m::PDF_META_SUBJECT_FIELD.get(), false, window, cx);
        let keywords_input = make_input(meta.keywords, m::PDF_META_KEYWORDS_FIELD.get(), false, window, cx);
        let range_input = make_input(String::new(), m::PDF_PAGE_RANGE_PH.get(), false, window, cx);
        let chunk_size_input = make_input("1".to_owned(), "1", false, window, cx);
        let multi_ranges_input = make_input(String::new(), m::PDF_SPLIT_RANGES_PH.get(), false, window, cx);
        let user_password_input = make_input(String::new(), m::PDF_PASSWORD_USER.get(), true, window, cx);
        let owner_password_input = make_input(String::new(), m::PDF_PASSWORD_OWNER.get(), true, window, cx);

        self.pdf_tools.session = Some(PdfToolSession {
            kind,
            source: primary,
            merge_files: paths,
            info,
            annot_summary,
            locked,
            busy: false,
            error: initial_error,
            split_mode: SplitMode::Extract,
            split_indicator: SharedSelectionIndicator::default(),
            edit_mode: EditPageMode::Rotate,
            edit_indicator: SharedSelectionIndicator::default(),
            rotate_angle: 90,
            angle_indicator: SharedSelectionIndicator::default(),
            security_mode,
            security_indicator: SharedSelectionIndicator::default(),
            open_password_input,
            output_name_input,
            title_input,
            author_input,
            subject_input,
            keywords_input,
            range_input,
            chunk_size_input,
            multi_ranges_input,
            user_password_input,
            owner_password_input,
        });
        self.pdf_tools.open = true;
        cx.notify();
    }

    fn unlock_pdf_tool_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.pdf_tools.session.as_mut() else {
            return;
        };
        let pw = session.open_password_input.read(cx).value().to_string();
        match fs::read(&session.source)
            .map_err(|err| err.to_string())
            .and_then(|bytes| ops::inspect_info(&bytes, Some(&pw)).map_err(|e| e.to_string()))
        {
            Ok(info) => {
                let meta = info.metadata.clone();
                session.title_input.update(cx, |s, cx| s.set_value(meta.title, window, cx));
                session.author_input.update(cx, |s, cx| s.set_value(meta.author, window, cx));
                session.subject_input.update(cx, |s, cx| s.set_value(meta.subject, window, cx));
                session.keywords_input.update(cx, |s, cx| s.set_value(meta.keywords, window, cx));
                session.info = Some(info);
                session.locked = false;
                session.error = None;
            }
            Err(err) => {
                session.error = Some(err);
            }
        }
        cx.notify();
    }

    fn pick_more_merge_pdfs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let start_dir = self
            .pdf_tools
            .session
            .as_ref()
            .and_then(|s| s.source.parent().map(Path::to_path_buf));
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_title(m::PDF_ADD_FILES.get())
            .add_filter("PDF", &["pdf"]);
        if let Some(dir) = start_dir {
            dialog = dialog.set_directory(dir);
        }
        self.dialogs.set_native_open(true);
        let app_entity = cx.entity();
        window
            .spawn(cx, async move |cx| {
                let picked = dialog.pick_files().await;
                let _ = app_entity.update(cx, |app, cx| {
                    app.dialogs.set_native_open(false);
                    if let (Some(files), Some(session)) = (picked, app.pdf_tools.session.as_mut()) {
                        for file in files {
                            let path = file.path().to_path_buf();
                            if !session.merge_files.contains(&path) {
                                session.merge_files.push(path);
                            }
                        }
                        session.error = None;
                        cx.notify();
                    }
                });
            })
            .detach();
    }

    fn execute_pdf_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.pdf_tools.session.as_mut() else {
            return;
        };
        if session.busy {
            return;
        }
        session.error = None;

        let kind = session.kind;
        let source = session.source.clone();
        let output_dir = source.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
        let open_pw = {
            let v = session.open_password_input.read(cx).value().to_string();
            (!v.is_empty()).then_some(v)
        };
        let out_name = session.output_name_input.read(cx).value().to_string();

        enum Job {
            Metadata {
                source: PathBuf,
                dest: PathBuf,
                pw: Option<String>,
                patch: PdfMetadata,
            },
            Merge {
                files: Vec<PathBuf>,
                dest: PathBuf,
            },
            Extract {
                source: PathBuf,
                dest: PathBuf,
                pw: Option<String>,
                range: String,
            },
            SplitEvery {
                source: PathBuf,
                dir: PathBuf,
                stem: String,
                pw: Option<String>,
                every: usize,
            },
            SplitRanges {
                source: PathBuf,
                dir: PathBuf,
                stem: String,
                pw: Option<String>,
                ranges: Vec<String>,
            },
            Rotate {
                source: PathBuf,
                dest: PathBuf,
                pw: Option<String>,
                range: Option<String>,
                angle: i32,
            },
            Delete {
                source: PathBuf,
                dest: PathBuf,
                pw: Option<String>,
                range: String,
            },
            Reorder {
                source: PathBuf,
                dest: PathBuf,
                pw: Option<String>,
                range: String,
            },
            Encrypt {
                source: PathBuf,
                dest: PathBuf,
                open_pw: Option<String>,
                user_pw: String,
                owner_pw: Option<String>,
            },
            Decrypt {
                source: PathBuf,
                dest: PathBuf,
                pw: String,
            },
            ExportAnnotations {
                source: PathBuf,
                dest: PathBuf,
                pw: Option<String>,
            },
        }

        let source_stem = source
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document")
            .to_owned();

        let job = match kind {
            PdfToolKind::Metadata => {
                let dest = match unique_pdf_output_path(&output_dir, &out_name, &format!("{source_stem}-meta")) {
                    Ok(p) => p,
                    Err(e) => {
                        session.error = Some(e);
                        cx.notify();
                        return;
                    }
                };
                Job::Metadata {
                    source,
                    dest,
                    pw: open_pw,
                    patch: PdfMetadata {
                        title: session.title_input.read(cx).value().to_string(),
                        author: session.author_input.read(cx).value().to_string(),
                        subject: session.subject_input.read(cx).value().to_string(),
                        keywords: session.keywords_input.read(cx).value().to_string(),
                        ..Default::default()
                    },
                }
            }
            PdfToolKind::Merge => {
                if session.merge_files.len() < 2 {
                    session.error = Some("请至少选择 2 个 PDF 文件进行合并".to_owned());
                    cx.notify();
                    return;
                }
                let dest = match unique_pdf_output_path(&output_dir, &out_name, &format!("{source_stem}-merged")) {
                    Ok(p) => p,
                    Err(e) => {
                        session.error = Some(e);
                        cx.notify();
                        return;
                    }
                };
                Job::Merge {
                    files: session.merge_files.clone(),
                    dest,
                }
            }
            PdfToolKind::Split => match session.split_mode {
                SplitMode::Extract => {
                    let range = session.range_input.read(cx).value().trim().to_owned();
                    if range.is_empty() {
                        session.error = Some("请输入要抽取的页码范围（例如 1-3, 5）".to_owned());
                        cx.notify();
                        return;
                    }
                    let dest = match unique_pdf_output_path(&output_dir, &out_name, &format!("{source_stem}-extracted")) {
                        Ok(p) => p,
                        Err(e) => {
                            session.error = Some(e);
                            cx.notify();
                            return;
                        }
                    };
                    Job::Extract {
                        source,
                        dest,
                        pw: open_pw,
                        range,
                    }
                }
                SplitMode::Every => {
                    let every: usize = match session.chunk_size_input.read(cx).value().trim().parse() {
                        Ok(n) if n > 0 => n,
                        _ => {
                            session.error = Some("每份页数必须是大于 0 的整数".to_owned());
                            cx.notify();
                            return;
                        }
                    };
                    Job::SplitEvery {
                        source,
                        dir: output_dir,
                        stem: source_stem,
                        pw: open_pw,
                        every,
                    }
                }
                SplitMode::Ranges => {
                    let raw = session.multi_ranges_input.read(cx).value().to_string();
                    let ranges: Vec<String> = raw
                        .split([';', '；'])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect();
                    if ranges.is_empty() {
                        session.error = Some("请输入用分号分隔的多段页码范围（例如 1-3; 4-6）".to_owned());
                        cx.notify();
                        return;
                    }
                    Job::SplitRanges {
                        source,
                        dir: output_dir,
                        stem: source_stem,
                        pw: open_pw,
                        ranges,
                    }
                }
            },
            PdfToolKind::EditPages => {
                let range = session.range_input.read(cx).value().trim().to_owned();
                let suffix = match session.edit_mode {
                    EditPageMode::Rotate => "rotated",
                    EditPageMode::Delete | EditPageMode::Reorder => "edited",
                };
                let dest = match unique_pdf_output_path(&output_dir, &out_name, &format!("{source_stem}-{suffix}")) {
                    Ok(p) => p,
                    Err(e) => {
                        session.error = Some(e);
                        cx.notify();
                        return;
                    }
                };
                match session.edit_mode {
                    EditPageMode::Rotate => Job::Rotate {
                        source,
                        dest,
                        pw: open_pw,
                        range: (!range.is_empty()).then_some(range),
                        angle: session.rotate_angle,
                    },
                    EditPageMode::Delete => {
                        if range.is_empty() {
                            session.error = Some("请输入要删除的页码范围".to_owned());
                            cx.notify();
                            return;
                        }
                        Job::Delete {
                            source,
                            dest,
                            pw: open_pw,
                            range,
                        }
                    }
                    EditPageMode::Reorder => {
                        if range.is_empty() {
                            session.error = Some("请输入新的页面顺序（例如 3, 1, 2, 4-end）".to_owned());
                            cx.notify();
                            return;
                        }
                        Job::Reorder {
                            source,
                            dest,
                            pw: open_pw,
                            range,
                        }
                    }
                }
            }
            PdfToolKind::Security => match session.security_mode {
                SecurityMode::Encrypt => {
                    let user_pw = session.user_password_input.read(cx).value().to_string();
                    let owner_pw = {
                        let v = session.owner_password_input.read(cx).value().to_string();
                        (!v.is_empty()).then_some(v)
                    };
                    if user_pw.is_empty() && owner_pw.is_none() {
                        session.error = Some("请至少输入打开密码或权限密码".to_owned());
                        cx.notify();
                        return;
                    }
                    let dest = match unique_pdf_output_path(&output_dir, &out_name, &format!("{source_stem}-encrypted")) {
                        Ok(p) => p,
                        Err(e) => {
                            session.error = Some(e);
                            cx.notify();
                            return;
                        }
                    };
                    Job::Encrypt {
                        source,
                        dest,
                        open_pw,
                        user_pw,
                        owner_pw,
                    }
                }
                SecurityMode::Decrypt => {
                    let Some(pw) = open_pw else {
                        session.error = Some("请输入原文件密码以解除加密".to_owned());
                        cx.notify();
                        return;
                    };
                    let dest = match unique_pdf_output_path(&output_dir, &out_name, &format!("{source_stem}-decrypted")) {
                        Ok(p) => p,
                        Err(e) => {
                            session.error = Some(e);
                            cx.notify();
                            return;
                        }
                    };
                    Job::Decrypt { source, dest, pw }
                }
            },
            PdfToolKind::ExportAnnotations => {
                if session.annot_summary.0 == 0 {
                    session.error = Some(m::PDF_EXPORT_ANNOTS_EMPTY.get().to_owned());
                    cx.notify();
                    return;
                }
                let dest = match unique_pdf_output_path(&output_dir, &out_name, &format!("{source_stem}-annotated")) {
                    Ok(p) => p,
                    Err(e) => {
                        session.error = Some(e);
                        cx.notify();
                        return;
                    }
                };
                Job::ExportAnnotations {
                    source,
                    dest,
                    pw: open_pw,
                }
            }
        };

        session.busy = true;
        cx.notify();

        let task: Task<Result<Vec<PathBuf>, String>> =
            cx.background_executor().spawn(async move {
            match job {
                Job::Metadata { source, dest, pw, patch } => {
                    let bytes = fs::read(&source).map_err(|e| format!("读取文件失败：{e}"))?;
                    let out = ops::update_metadata(&bytes, pw.as_deref(), &patch)
                        .map_err(|e| e.to_string())?;
                    write_atomic(&dest, &out).map_err(|e| format!("保存失败：{e}"))?;
                    Ok(vec![dest])
                }
                Job::Merge { files, dest } => {
                    let mut raw_docs = Vec::with_capacity(files.len());
                    for path in &files {
                        let data = fs::read(path)
                            .map_err(|e| format!("读取 {} 失败：{e}", path.display()))?;
                        raw_docs.push(data);
                    }
                    let inputs: Vec<(&[u8], Option<&str>)> =
                        raw_docs.iter().map(|b| (b.as_slice(), None)).collect();
                    let out = ops::merge_pdfs(&inputs).map_err(|e| e.to_string())?;
                    write_atomic(&dest, &out).map_err(|e| format!("保存失败：{e}"))?;
                    Ok(vec![dest])
                }
                Job::Extract { source, dest, pw, range } => {
                    let bytes = fs::read(&source).map_err(|e| format!("读取文件失败：{e}"))?;
                    let out = ops::extract_pages(&bytes, pw.as_deref(), &range)
                        .map_err(|e| e.to_string())?;
                    write_atomic(&dest, &out).map_err(|e| format!("保存失败：{e}"))?;
                    Ok(vec![dest])
                }
                Job::SplitEvery { source, dir, stem, pw, every } => {
                    let bytes = fs::read(&source).map_err(|e| format!("读取文件失败：{e}"))?;
                    let parts = ops::split_every(&bytes, pw.as_deref(), every)
                        .map_err(|e| e.to_string())?;
                    let mut written = Vec::with_capacity(parts.len());
                    for (label, data) in parts {
                        let dest = unique_pdf_output_path(&dir, &format!("{stem}-{label}.pdf"), &stem)?;
                        write_atomic(&dest, &data).map_err(|e| format!("保存失败：{e}"))?;
                        written.push(dest);
                    }
                    Ok(written)
                }
                Job::SplitRanges { source, dir, stem, pw, ranges } => {
                    let bytes = fs::read(&source).map_err(|e| format!("读取文件失败：{e}"))?;
                    let refs: Vec<&str> = ranges.iter().map(String::as_str).collect();
                    let parts = ops::split_ranges(&bytes, pw.as_deref(), &refs)
                        .map_err(|e| e.to_string())?;
                    let mut written = Vec::with_capacity(parts.len());
                    for (label, data) in parts {
                        let dest = unique_pdf_output_path(&dir, &format!("{stem}-{label}.pdf"), &stem)?;
                        write_atomic(&dest, &data).map_err(|e| format!("保存失败：{e}"))?;
                        written.push(dest);
                    }
                    Ok(written)
                }
                Job::Rotate { source, dest, pw, range, angle } => {
                    let bytes = fs::read(&source).map_err(|e| format!("读取文件失败：{e}"))?;
                    let out = ops::rotate_pages(&bytes, pw.as_deref(), range.as_deref(), angle)
                        .map_err(|e| e.to_string())?;
                    write_atomic(&dest, &out).map_err(|e| format!("保存失败：{e}"))?;
                    Ok(vec![dest])
                }
                Job::Delete { source, dest, pw, range } => {
                    let bytes = fs::read(&source).map_err(|e| format!("读取文件失败：{e}"))?;
                    let out = ops::delete_pages(&bytes, pw.as_deref(), &range)
                        .map_err(|e| e.to_string())?;
                    write_atomic(&dest, &out).map_err(|e| format!("保存失败：{e}"))?;
                    Ok(vec![dest])
                }
                Job::Reorder { source, dest, pw, range } => {
                    let bytes = fs::read(&source).map_err(|e| format!("读取文件失败：{e}"))?;
                    let out = ops::reorder_pages(&bytes, pw.as_deref(), &range)
                        .map_err(|e| e.to_string())?;
                    write_atomic(&dest, &out).map_err(|e| format!("保存失败：{e}"))?;
                    Ok(vec![dest])
                }
                Job::Encrypt { source, dest, open_pw, user_pw, owner_pw } => {
                    let bytes = fs::read(&source).map_err(|e| format!("读取文件失败：{e}"))?;
                    let out = ops::encrypt_pdf(
                        &bytes,
                        open_pw.as_deref(),
                        &user_pw,
                        owner_pw.as_deref(),
                    )
                    .map_err(|e| e.to_string())?;
                    write_atomic(&dest, &out).map_err(|e| format!("保存失败：{e}"))?;
                    Ok(vec![dest])
                }
                Job::Decrypt { source, dest, pw } => {
                    let bytes = fs::read(&source).map_err(|e| format!("读取文件失败：{e}"))?;
                    let out = ops::decrypt_pdf(&bytes, &pw).map_err(|e| e.to_string())?;
                    write_atomic(&dest, &out).map_err(|e| format!("保存失败：{e}"))?;
                    Ok(vec![dest])
                }
                Job::ExportAnnotations { source, dest, pw } => {
                    let bytes = fs::read(&source).map_err(|e| format!("读取文件失败：{e}"))?;
                    let export_items = annotations_to_export(&source, &bytes, pw.as_deref());
                    if export_items.is_empty() {
                        return Err(m::PDF_EXPORT_ANNOTS_EMPTY.get().to_owned());
                    }
                    let out = ops::bake_annotations(&bytes, pw.as_deref(), &export_items)
                        .map_err(|e| e.to_string())?;
                    write_atomic(&dest, &out).map_err(|e| format!("保存失败：{e}"))?;
                    Ok(vec![dest])
                }
            }
        });

        cx.spawn_in(window, async move |this, cx| {
            let outcome = task.await;
            let _ = this.update_in(cx, |app, window, cx| {
                match outcome {
                    Ok(paths) => {
                        app.pdf_tools.open = false;
                        let _ = app.refresh_files(window, cx);
                        if paths.len() == 1 {
                            let dest = &paths[0];
                            let file_name = dest
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("output.pdf");
                            app.report(m::pdf_saved_single(file_name), cx);
                            app.open_paths(vec![dest.clone()], true, window, cx);
                        } else {
                            app.report(m::pdf_saved_multiple(paths.len()), cx);
                        }
                    }
                    Err(err) => {
                        if let Some(session) = app.pdf_tools.session.as_mut() {
                            session.busy = false;
                            session.error = Some(err);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn render_pdf_tools_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = self.pdf_tools.open;
        if self.pdf_tools.session.is_none() {
            return None;
        }
        if !self.pdf_tools.presence.should_render(open) {
            self.pdf_tools.session = None;
            return None;
        }
        if cx.reduce_motion() {
            self.pdf_tools.presence.snap(open);
        }
        let sample = crate::ui::sample_presence(
            &mut self.pdf_tools.presence,
            open,
            crate::ui::motion::MODAL,
            window,
        );
        if !open && !sample.active && sample.raw <= 0.0 {
            self.pdf_tools.session = None;
            return None;
        }

        let palette = crate::theme::palette();
        let session = self.pdf_tools.session.as_ref()?;
        let kind = session.kind;
        let busy = session.busy;
        let locked = session.locked;
        let source_name = session
            .source
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("PDF")
            .to_owned();

        let title = match kind {
            PdfToolKind::Metadata => m::PDF_TOOL_METADATA.get().trim_end_matches('…'),
            PdfToolKind::Merge => m::PDF_TOOL_MERGE.get().trim_end_matches('…'),
            PdfToolKind::Split => m::PDF_TOOL_SPLIT.get().trim_end_matches('…'),
            PdfToolKind::EditPages => m::PDF_TOOL_EDIT_PAGES.get().trim_end_matches('…'),
            PdfToolKind::Security => m::PDF_TOOL_SECURITY.get().trim_end_matches('…'),
            PdfToolKind::ExportAnnotations => m::PDF_TOOL_EXPORT_ANNOTS.get().trim_end_matches('…'),
        };

        let field_label = |text: &'static str| {
            div()
                .text_size(px(11.5))
                .font_medium()
                .text_color(rgb(palette.muted))
                .child(text)
        };

        let mut body = div().flex().flex_col().gap(SPACING.stack);

        // Compact read-only document header strip (for single-PDF modes)
        if kind != PdfToolKind::Merge {
            let summary = if let Some(info) = &session.info {
                let mut line = m::pdf_info_summary(
                    info.page_count,
                    &format_bytes(info.byte_len),
                    &info.version,
                );
                if let Some((w, h)) = info.first_page_size {
                    let w_mm = (w * 25.4 / 72.0).round() as i32;
                    let h_mm = (h * 25.4 / 72.0).round() as i32;
                    line.push_str(&format!(" · {w_mm}×{h_mm} mm"));
                }
                Some((line, info.encrypted))
            } else {
                None
            };

            body = body.child(
                div()
                    .px(SPACING.inset)
                    .py(SPACING.inset_compact)
                    .rounded(RADIUS.control)
                    .bg(rgb(palette.surface))
                    .border_1()
                    .border_color(palette.card_border())
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline_tight)
                                    .min_w_0()
                                    .child(crate::ui::icon(IconName::FileText).size(px(13.5)).text_color(rgb(palette.muted)))
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_medium()
                                            .text_color(rgb(palette.text))
                                            .truncate()
                                            .child(source_name),
                                    ),
                            )
                            .when_some(summary.as_ref().map(|(_, enc)| *enc), |row, encrypted| {
                                row.child(
                                    div()
                                        .px(SPACING.inline_tight)
                                        .py(px(1.))
                                        .rounded(RADIUS.chip)
                                        .bg(if encrypted {
                                            palette.accent_alpha(0.14)
                                        } else {
                                            rgb(palette.hover).into()
                                        })
                                        .text_size(px(10.5))
                                        .text_color(if encrypted {
                                            rgb(palette.accent)
                                        } else {
                                            rgb(palette.muted)
                                        })
                                        .child(if encrypted {
                                            m::PDF_ENCRYPTED_BADGE.get()
                                        } else {
                                            m::PDF_UNENCRYPTED_BADGE.get()
                                        }),
                                )
                            }),
                    )
                    .when_some(summary.map(|(line, _)| line), |box_el, line| {
                        box_el.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(palette.muted))
                                .child(line),
                        )
                    }),
            );
        }

        // Inline unlock row if the source PDF is locked
        if locked && kind != PdfToolKind::Merge && kind != PdfToolKind::Security {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .child(div().text_size(px(11.5)).text_color(rgb(palette.muted)).child(m::PDF_LOCKED_HINT.get()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(div().flex_1().child(TextField::new(&session.open_password_input).mask_toggle()))
                            .child(
                                crate::ui::button_secondary("pdf-tool-unlock", m::PDF_UNLOCK_READ.get())
                                    .on_click(cx.listener(|app, _, window, cx| {
                                        app.unlock_pdf_tool_source(window, cx);
                                    })),
                            ),
                    ),
            );
        }

        match kind {
            PdfToolKind::Metadata => {
                body = body
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(field_label(m::PDF_META_TITLE_FIELD.get()))
                            .child(TextField::new(&session.title_input)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(field_label(m::PDF_META_AUTHOR_FIELD.get()))
                            .child(TextField::new(&session.author_input)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(field_label(m::PDF_META_SUBJECT_FIELD.get()))
                            .child(TextField::new(&session.subject_input)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(field_label(m::PDF_META_KEYWORDS_FIELD.get()))
                            .child(TextField::new(&session.keywords_input)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(field_label(m::PDF_OUTPUT_FILENAME.get()))
                            .child(TextField::new(&session.output_name_input)),
                    );
            }
            PdfToolKind::Merge => {
                let count = session.merge_files.len();
                let mut list = div()
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .max_h(px(220.))
                    .overflow_y_scrollbar();
                for (ix, path) in session.merge_files.iter().enumerate() {
                    let name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("PDF")
                        .to_owned();
                    let can_up = ix > 0;
                    let can_down = ix + 1 < count;
                    list = list.child(
                        div()
                            .px(SPACING.inset_compact)
                            .py(SPACING.inline_tight)
                            .rounded(RADIUS.control)
                            .bg(rgb(palette.surface))
                            .border_1()
                            .border_color(palette.card_border())
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(
                                div()
                                    .w(px(20.))
                                    .text_size(px(11.))
                                    .text_color(rgb(palette.muted))
                                    .child(format!("{}.", ix + 1)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(12.))
                                    .text_color(rgb(palette.text))
                                    .truncate()
                                    .child(name),
                            )
                            .child(
                                crate::ui::control_sized(("pdf-merge-up", ix), IconName::ArrowUp, 22., 12.)
                                    .when(!can_up, |c| c.opacity(0.35))
                                    .when(can_up && open && !busy, |c| {
                                        c.on_click(cx.listener(move |app, _, _, cx| {
                                            if let Some(s) = app.pdf_tools.session.as_mut()
                                                && ix > 0
                                                && ix < s.merge_files.len()
                                            {
                                                s.merge_files.swap(ix - 1, ix);
                                                cx.notify();
                                            }
                                        }))
                                    }),
                            )
                            .child(
                                crate::ui::control_sized(("pdf-merge-down", ix), IconName::ArrowDown, 22., 12.)
                                    .when(!can_down, |c| c.opacity(0.35))
                                    .when(can_down && open && !busy, |c| {
                                        c.on_click(cx.listener(move |app, _, _, cx| {
                                            if let Some(s) = app.pdf_tools.session.as_mut()
                                                && ix + 1 < s.merge_files.len()
                                            {
                                                s.merge_files.swap(ix, ix + 1);
                                                cx.notify();
                                            }
                                        }))
                                    }),
                            )
                            .child(
                                crate::ui::control_sized(("pdf-merge-remove", ix), IconName::Close, 22., 12.)
                                    .when(count <= 1, |c| c.opacity(0.35))
                                    .when(count > 1 && open && !busy, |c| {
                                        c.on_click(cx.listener(move |app, _, _, cx| {
                                            if let Some(s) = app.pdf_tools.session.as_mut()
                                                && ix < s.merge_files.len()
                                            {
                                                s.merge_files.remove(ix);
                                                cx.notify();
                                            }
                                        }))
                                    }),
                            ),
                    );
                }

                body = body
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .child(div().text_size(px(11.5)).text_color(rgb(palette.muted)).child(m::PDF_MERGE_HINT.get()))
                            .child(
                                crate::ui::button_secondary("pdf-merge-add", m::PDF_ADD_FILES.get())
                                    .when(open && !busy, |b| {
                                        b.on_click(cx.listener(|app, _, window, cx| {
                                            app.pick_more_merge_pdfs(window, cx);
                                        }))
                                    }),
                            ),
                    )
                    .child(list)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(field_label(m::PDF_OUTPUT_FILENAME.get()))
                            .child(TextField::new(&session.output_name_input)),
                    );
            }
            PdfToolKind::Split => {
                let split_mode = session.split_mode;
                let indicator = session.split_indicator.clone();
                let tabs = [
                    (SplitMode::Extract, m::PDF_SPLIT_TAB_EXTRACT.get()),
                    (SplitMode::Every, m::PDF_SPLIT_TAB_EVERY.get()),
                    (SplitMode::Ranges, m::PDF_SPLIT_TAB_RANGES.get()),
                ];
                let segment = Self::render_segmented_tabs(
                    "pdf-split-mode",
                    split_mode,
                    &tabs,
                    &indicator,
                    palette,
                    cx,
                    |app, next, window, cx| {
                        if let Some(s) = app.pdf_tools.session.as_mut() {
                            s.split_mode = next;
                            s.error = None;
                            if next == SplitMode::Extract {
                                let name = default_output_name(&s.source, "extracted");
                                s.output_name_input.update(cx, |inp, cx| inp.set_value(name, window, cx));
                            }
                            cx.notify();
                        }
                    },
                );
                body = body.child(segment);

                let total_pages = session.info.as_ref().map(|i| i.page_count).unwrap_or(0);
                match split_mode {
                    SplitMode::Extract => {
                        let range_val = session.range_input.read(cx).value().to_string();
                        let preview = if total_pages > 0 && !range_val.trim().is_empty() {
                            match ops::preview_page_range(&range_val, total_pages) {
                                Ok(pages) => Some((m::pdf_range_preview_extract(pages.len(), total_pages), false)),
                                Err(err) => Some((err.to_string(), true)),
                            }
                        } else {
                            None
                        };
                        body = body
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(SPACING.inline_tight)
                                    .child(field_label(m::PDF_PAGE_RANGE_LABEL.get()))
                                    .child(TextField::new(&session.range_input))
                                    .when_some(preview, |col, (msg, is_err)| {
                                        col.child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(rgb(if is_err { palette.danger } else { palette.muted }))
                                                .child(msg),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(SPACING.inline_tight)
                                    .child(field_label(m::PDF_OUTPUT_FILENAME.get()))
                                    .child(TextField::new(&session.output_name_input)),
                            );
                    }
                    SplitMode::Every => {
                        let chunk_val = session.chunk_size_input.read(cx).value().to_string();
                        let preview = chunk_val
                            .trim()
                            .parse::<usize>()
                            .ok()
                            .filter(|&n| n > 0 && total_pages > 0)
                            .map(|n| m::pdf_split_every_preview(total_pages.div_ceil(n), total_pages));
                        body = body.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACING.inline_tight)
                                .child(field_label(m::PDF_SPLIT_EVERY_LABEL.get()))
                                .child(TextField::new(&session.chunk_size_input))
                                .when_some(preview, |col, msg| {
                                    col.child(div().text_size(px(11.)).text_color(rgb(palette.muted)).child(msg))
                                }),
                        );
                    }
                    SplitMode::Ranges => {
                        body = body.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACING.inline_tight)
                                .child(field_label(m::PDF_SPLIT_RANGES_LABEL.get()))
                                .child(TextField::new(&session.multi_ranges_input)),
                        );
                    }
                }
            }
            PdfToolKind::EditPages => {
                let edit_mode = session.edit_mode;
                let indicator = session.edit_indicator.clone();
                let tabs = [
                    (EditPageMode::Rotate, m::PDF_EDIT_TAB_ROTATE.get()),
                    (EditPageMode::Delete, m::PDF_EDIT_TAB_DELETE.get()),
                    (EditPageMode::Reorder, m::PDF_EDIT_TAB_REORDER.get()),
                ];
                body = body.child(Self::render_segmented_tabs(
                    "pdf-edit-mode",
                    edit_mode,
                    &tabs,
                    &indicator,
                    palette,
                    cx,
                    |app, next, window, cx| {
                        if let Some(s) = app.pdf_tools.session.as_mut() {
                            s.edit_mode = next;
                            s.error = None;
                            let suffix = if next == EditPageMode::Rotate { "rotated" } else { "edited" };
                            let name = default_output_name(&s.source, suffix);
                            s.output_name_input.update(cx, |inp, cx| inp.set_value(name, window, cx));
                            let ph = if next == EditPageMode::Reorder {
                                m::PDF_REORDER_RANGE_PH.get()
                            } else {
                                m::PDF_PAGE_RANGE_PH.get()
                            };
                            s.range_input.update(cx, |inp, cx| inp.set_placeholder(ph, window, cx));
                            cx.notify();
                        }
                    },
                ));

                let total_pages = session.info.as_ref().map(|i| i.page_count).unwrap_or(0);
                let range_val = session.range_input.read(cx).value().to_string();

                if edit_mode == EditPageMode::Rotate {
                    let angle_indicator = session.angle_indicator.clone();
                    let angles = [(90, "90° 顺时针"), (180, "180°"), (270, "270° 逆时针")];
                    body = body
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACING.inline_tight)
                                .child(field_label(m::PDF_ROTATE_ANGLE_LABEL.get()))
                                .child(Self::render_segmented_tabs(
                                    "pdf-rotate-angle",
                                    session.rotate_angle,
                                    &angles,
                                    &angle_indicator,
                                    palette,
                                    cx,
                                    |app, angle, _, cx| {
                                        if let Some(s) = app.pdf_tools.session.as_mut() {
                                            s.rotate_angle = angle;
                                            cx.notify();
                                        }
                                    },
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(SPACING.inline_tight)
                                .child(field_label(m::PDF_ROTATE_RANGE_LABEL.get()))
                                .child(TextField::new(&session.range_input)),
                        );
                } else {
                    let (label, preview) = match edit_mode {
                        EditPageMode::Delete => {
                            let prev = if total_pages > 0 && !range_val.trim().is_empty() {
                                match ops::preview_page_range(&range_val, total_pages) {
                                    Ok(pages) => {
                                        let unique: std::collections::HashSet<usize> = pages.into_iter().collect();
                                        Some((m::pdf_range_preview_delete(unique.len(), total_pages), false))
                                    }
                                    Err(err) => Some((err.to_string(), true)),
                                }
                            } else {
                                None
                            };
                            (m::PDF_DELETE_RANGE_LABEL.get(), prev)
                        }
                        EditPageMode::Reorder => {
                            let prev = if total_pages > 0 && !range_val.trim().is_empty() {
                                match ops::preview_page_range(&range_val, total_pages) {
                                    Ok(pages) => Some((m::pdf_range_preview_reorder(pages.len(), total_pages), false)),
                                    Err(err) => Some((err.to_string(), true)),
                                }
                            } else {
                                None
                            };
                            (m::PDF_REORDER_RANGE_LABEL.get(), prev)
                        }
                        EditPageMode::Rotate => unreachable!(),
                    };
                    body = body.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(field_label(label))
                            .child(TextField::new(&session.range_input))
                            .when_some(preview, |col, (msg, is_err)| {
                                col.child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(rgb(if is_err { palette.danger } else { palette.muted }))
                                        .child(msg),
                                )
                            }),
                    );
                }

                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACING.inline_tight)
                        .child(field_label(m::PDF_OUTPUT_FILENAME.get()))
                        .child(TextField::new(&session.output_name_input)),
                );
            }
            PdfToolKind::Security => {
                let sec_mode = session.security_mode;
                let indicator = session.security_indicator.clone();
                let tabs = [
                    (SecurityMode::Encrypt, m::PDF_SEC_TAB_ENCRYPT.get()),
                    (SecurityMode::Decrypt, m::PDF_SEC_TAB_DECRYPT.get()),
                ];
                body = body.child(Self::render_segmented_tabs(
                    "pdf-sec-mode",
                    sec_mode,
                    &tabs,
                    &indicator,
                    palette,
                    cx,
                    |app, next, window, cx| {
                        if let Some(s) = app.pdf_tools.session.as_mut() {
                            s.security_mode = next;
                            s.error = None;
                            let suffix = match next {
                                SecurityMode::Encrypt => "encrypted",
                                SecurityMode::Decrypt => "decrypted",
                            };
                            let name = default_output_name(&s.source, suffix);
                            s.output_name_input.update(cx, |inp, cx| inp.set_value(name, window, cx));
                            cx.notify();
                        }
                    },
                ));

                match sec_mode {
                    SecurityMode::Encrypt => {
                        body = body
                            .child(div().text_size(px(11.5)).text_color(rgb(palette.muted)).child(m::PDF_SEC_ENCRYPT_HINT.get()))
                            .when(locked, |col| {
                                col.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(SPACING.inline_tight)
                                        .child(field_label(m::PDF_PASSWORD_OPEN.get()))
                                        .child(TextField::new(&session.open_password_input).mask_toggle()),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(SPACING.inline_tight)
                                    .child(field_label(m::PDF_PASSWORD_USER.get()))
                                    .child(TextField::new(&session.user_password_input).mask_toggle()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(SPACING.inline_tight)
                                    .child(field_label(m::PDF_PASSWORD_OWNER.get()))
                                    .child(TextField::new(&session.owner_password_input).mask_toggle()),
                            );
                    }
                    SecurityMode::Decrypt => {
                        body = body
                            .child(div().text_size(px(11.5)).text_color(rgb(palette.muted)).child(m::PDF_SEC_DECRYPT_HINT.get()))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(SPACING.inline_tight)
                                    .child(field_label(m::PDF_PASSWORD_OPEN.get()))
                                    .child(TextField::new(&session.open_password_input).mask_toggle()),
                            );
                    }
                }

                body = body.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(SPACING.inline_tight)
                        .child(field_label(m::PDF_OUTPUT_FILENAME.get()))
                        .child(TextField::new(&session.output_name_input)),
                );
            }
            PdfToolKind::ExportAnnotations => {
                let (total, with_notes) = session.annot_summary;
                body = body
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(palette.muted))
                            .child(m::PDF_EXPORT_ANNOTS_HINT.get()),
                    )
                    .child(
                        div()
                            .px(SPACING.inset)
                            .py(SPACING.inset_compact)
                            .rounded(RADIUS.control)
                            .bg(if total > 0 {
                                palette.accent_alpha(0.08)
                            } else {
                                rgb(palette.surface).into()
                            })
                            .border_1()
                            .border_color(palette.card_border())
                            .text_size(px(12.))
                            .text_color(rgb(if total > 0 { palette.text } else { palette.muted }))
                            .child(if total > 0 {
                                m::pdf_export_annots_summary(total, with_notes)
                            } else {
                                m::PDF_EXPORT_ANNOTS_EMPTY.get().to_owned()
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACING.inline_tight)
                            .child(field_label(m::PDF_OUTPUT_FILENAME.get()))
                            .child(TextField::new(&session.output_name_input)),
                    );
            }
        }

        if let Some(error) = &session.error {
            body = body.child(
                div()
                    .px(SPACING.inset_compact)
                    .py(SPACING.inline_tight)
                    .rounded(RADIUS.control)
                    .bg(palette.danger_surface())
                    .text_size(px(11.5))
                    .text_color(rgb(palette.danger))
                    .child(error.clone()),
            );
        }

        let primary_label = if busy {
            m::PDF_RUNNING.get()
        } else {
            m::PDF_SAVE_COPY.get()
        };

        let can_sync_db = kind == PdfToolKind::Metadata
            && !locked
            && !busy
            && self
                .projects
                .directory()
                .and_then(|proj| {
                    let root = dunce::canonicalize(proj.root_path()).ok()?;
                    let src = dunce::canonicalize(&session.source).ok()?;
                    src.strip_prefix(&root)
                        .ok()
                        .map(|r| r.to_string_lossy().replace('\\', "/"))
                })
                .is_some();
        let sync_rel_path = if can_sync_db {
            self.projects.directory().and_then(|proj| {
                let root = dunce::canonicalize(proj.root_path()).ok()?;
                let src = dunce::canonicalize(&session.source).ok()?;
                src.strip_prefix(&root)
                    .ok()
                    .map(|r| r.to_string_lossy().replace('\\', "/"))
            })
        } else {
            None
        };
        let export_empty = kind == PdfToolKind::ExportAnnotations && session.annot_summary.0 == 0;
        let primary_disabled = busy
            || export_empty
            || (locked && kind != PdfToolKind::Security && kind != PdfToolKind::Merge);

        let card = div()
            .w(px(468.))
            .p(SPACING.inset)
            .rounded(RADIUS.dialog)
            .border_1()
            .border_color(palette.card_border())
            .shadow(palette.modal_shadow())
            .bg(palette.elevated_surface())
            .flex()
            .flex_col()
            .gap(SPACING.group_tight)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_semibold()
                            .text_color(rgb(palette.text))
                            .child(title),
                    )
                    .child(
                        crate::ui::control("close-pdf-tools-dialog", IconName::Close)
                            .when(open && !busy, |ctrl| {
                                ctrl.on_click(cx.listener(|app, _, _, cx| {
                                    app.pdf_tools.open = false;
                                    cx.notify();
                                }))
                            }),
                    ),
            )
            .child(body)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(SPACING.stack)
                    .child(
                        div().when_some(sync_rel_path, |slot, rel| {
                            slot.child(
                                crate::ui::button_secondary("pdf-meta-sync-db", m::PDF_SYNC_DB_METADATA.get())
                                    .when(open, |btn| {
                                        btn.on_click(cx.listener(move |app, _, _, cx| {
                                            app.sync_pdf_metadata_to_database(Some(vec![rel.clone()]), cx);
                                        }))
                                    }),
                            )
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.stack)
                            .child(
                                crate::ui::button_secondary("cancel-pdf-tools", crate::i18n::common::CANCEL.get())
                                    .when(open && !busy, |btn| {
                                        btn.on_click(cx.listener(|app, _, _, cx| {
                                            app.pdf_tools.open = false;
                                            cx.notify();
                                        }))
                                    }),
                            )
                            .child(
                                crate::ui::button_primary("apply-pdf-tools", primary_label)
                                    .when(primary_disabled, |btn| btn.opacity(0.5))
                                    .when(open && !primary_disabled, |btn| {
                                        btn.on_click(cx.listener(|app, _, window, cx| {
                                            app.execute_pdf_tool(window, cx);
                                        }))
                                    }),
                            ),
                    ),
            );

        Some(
            crate::ui::modal_presence_shell("pdf-tools-backdrop", card, open, sample)
                .when(open && !busy, |backdrop| {
                    backdrop.on_mouse_down(MouseButton::Left, cx.listener(|app, _, _, cx| {
                        app.pdf_tools.open = false;
                        cx.notify();
                    }))
                })
                .into_any_element(),
        )
    }

    fn render_segmented_tabs<K: Copy + Eq + std::hash::Hash + 'static>(
        id: &'static str,
        active: K,
        tabs: &[(K, &'static str)],
        indicator: &SharedSelectionIndicator<K>,
        palette: crate::theme::Palette,
        cx: &mut Context<Self>,
        on_select: impl Fn(&mut Self, K, &mut Window, &mut Context<Self>) + Copy + 'static,
    ) -> impl IntoElement {
        let mut row = div()
            .id(id)
            .relative()
            .w_full()
            .p(px(3.))
            .rounded(RADIUS.control)
            .bg(rgb(palette.surface))
            .border_1()
            .border_color(palette.card_border())
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                indicator
                    .layer(active, palette.elevated_surface())
                    .radius(RADIUS.chip)
                    .border(px(1.), palette.card_border().into()),
            );

        for (ix, &(key, label)) in tabs.iter().enumerate() {
            let selected = key == active;
            row = row.child(
                div()
                    .id((id, ix))
                    .relative()
                    .flex_1()
                    .h(px(26.))
                    .px(SPACING.inline)
                    .rounded(RADIUS.chip)
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .when(selected, |d| d.font_medium().text_color(rgb(palette.text)))
                    .when(!selected, |d| {
                        d.text_color(rgb(palette.muted))
                            .hover(move |s| s.text_color(rgb(palette.text)))
                    })
                    .when(selected, |d| d.child(indicator.marker()))
                    .child(label)
                    .on_click(cx.listener(move |app, _, window, cx| {
                        on_select(app, key, window, cx);
                    })),
            );
        }
        row
    }
}

/// Shared menu items for a single PDF file, used by both the PDF tab/split dropdown
/// and the file-tree context submenu.
pub(super) fn populate_pdf_tools_menu(
    menu: FolioMenu,
    app: Entity<Workspace>,
    path: PathBuf,
) -> FolioMenu {
    let p1 = path.clone();
    let a1 = app.clone();
    let p2 = path.clone();
    let a2 = app.clone();
    let p3 = path.clone();
    let a3 = app.clone();
    let p4 = path.clone();
    let a4 = app.clone();
    let p5 = path.clone();
    let a5 = app.clone();
    let p6 = path;
    let a6 = app;
    menu.min_w(px(220.))
        .item(
            FolioMenuItem::new(m::PDF_TOOL_METADATA.get())
                .icon(IconName::FileText)
                .on_click(move |_, window, cx| {
                    a1.update(cx, |app, cx| {
                        app.open_pdf_tool(PdfToolKind::Metadata, vec![p1.clone()], window, cx);
                    });
                }),
        )
        .item(
            FolioMenuItem::new(m::PDF_TOOL_EXPORT_ANNOTS.get())
                .icon(IconName::Download)
                .on_click(move |_, window, cx| {
                    a6.update(cx, |app, cx| {
                        app.open_pdf_tool(PdfToolKind::ExportAnnotations, vec![p6.clone()], window, cx);
                    });
                }),
        )
        .separator()
        .item(
            FolioMenuItem::new(m::PDF_TOOL_MERGE.get())
                .icon(IconName::Files)
                .on_click(move |_, window, cx| {
                    a2.update(cx, |app, cx| {
                        app.open_pdf_tool(PdfToolKind::Merge, vec![p2.clone()], window, cx);
                    });
                }),
        )
        .item(
            FolioMenuItem::new(m::PDF_TOOL_SPLIT.get())
                .icon(IconName::Scissors)
                .on_click(move |_, window, cx| {
                    a3.update(cx, |app, cx| {
                        app.open_pdf_tool(PdfToolKind::Split, vec![p3.clone()], window, cx);
                    });
                }),
        )
        .item(
            FolioMenuItem::new(m::PDF_TOOL_EDIT_PAGES.get())
                .icon(IconName::RotateCcw)
                .on_click(move |_, window, cx| {
                    a4.update(cx, |app, cx| {
                        app.open_pdf_tool(PdfToolKind::EditPages, vec![p4.clone()], window, cx);
                    });
                }),
        )
        .separator()
        .item(
            FolioMenuItem::new(m::PDF_TOOL_SECURITY.get())
                .icon(IconName::Shield)
                .on_click(move |_, window, cx| {
                    a5.update(cx, |app, cx| {
                        app.open_pdf_tool(PdfToolKind::Security, vec![p5.clone()], window, cx);
                    });
                }),
        )
}

pub(super) fn pdf_tools_submenu(app: Entity<Workspace>, path: PathBuf) -> FolioMenuItem {
    FolioMenuItem::submenu(m::PDF_TOOLS_MENU.get(), move |sub| {
        let p1 = path.clone();
        let a1 = app.clone();
        let p2 = path.clone();
        let a2 = app.clone();
        let p3 = path.clone();
        let a3 = app.clone();
        let p4 = path.clone();
        let a4 = app.clone();
        let p5 = path.clone();
        let a5 = app.clone();
        let p6 = path;
        let a6 = app;
        sub.min_w(px(220.))
            .item(
                FolioMenuItem::new(m::PDF_TOOL_METADATA.get())
                    .icon(IconName::FileText)
                    .on_click(move |_, window, cx| {
                        a1.update(cx, |app, cx| {
                            app.open_pdf_tool(PdfToolKind::Metadata, vec![p1.clone()], window, cx);
                        });
                    }),
            )
            .item(
                FolioMenuItem::new(m::PDF_TOOL_EXPORT_ANNOTS.get())
                    .icon(IconName::Download)
                    .on_click(move |_, window, cx| {
                        a6.update(cx, |app, cx| {
                            app.open_pdf_tool(PdfToolKind::ExportAnnotations, vec![p6.clone()], window, cx);
                        });
                    }),
            )
            .separator()
            .item(
                FolioMenuItem::new(m::PDF_TOOL_MERGE.get())
                    .icon(IconName::Files)
                    .on_click(move |_, window, cx| {
                        a2.update(cx, |app, cx| {
                            app.open_pdf_tool(PdfToolKind::Merge, vec![p2.clone()], window, cx);
                        });
                    }),
            )
            .item(
                FolioMenuItem::new(m::PDF_TOOL_SPLIT.get())
                    .icon(IconName::Scissors)
                    .on_click(move |_, window, cx| {
                        a3.update(cx, |app, cx| {
                            app.open_pdf_tool(PdfToolKind::Split, vec![p3.clone()], window, cx);
                        });
                    }),
            )
            .item(
                FolioMenuItem::new(m::PDF_TOOL_EDIT_PAGES.get())
                    .icon(IconName::RotateCcw)
                    .on_click(move |_, window, cx| {
                        a4.update(cx, |app, cx| {
                            app.open_pdf_tool(PdfToolKind::EditPages, vec![p4.clone()], window, cx);
                        });
                    }),
            )
            .separator()
            .item(
                FolioMenuItem::new(m::PDF_TOOL_SECURITY.get())
                    .icon(IconName::Shield)
                    .on_click(move |_, window, cx| {
                        a5.update(cx, |app, cx| {
                            app.open_pdf_tool(PdfToolKind::Security, vec![p5.clone()], window, cx);
                        });
                    }),
            )
    })
    .icon(IconName::Wrench)
}
