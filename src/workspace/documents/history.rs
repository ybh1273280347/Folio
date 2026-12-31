//! Read-only version history drawer with Notion-style timeline cards,
//! WYSIWYG Markdown diff preview inside a read-only `BlockEditor`, a full-preview
//! restore confirmation modal, and lossless source-byte whole/partial restoration.

use super::*;
use crate::ui::{
    self, FolioTooltipExt as _, RADIUS, SPACING, SharedSelectionIndicator, with_folio_tooltip,
};
use chrono::{Datelike as _, Weekday};
use gpui_kit::component::diff::{Diff, DiffFile, DiffLinePosition, DiffMode, DiffSide, DiffState};
use markdown_editor::{BlockEditor, BlockEditorState, CalloutStyle, DiffBlockAction, DiffChange};
use similar::{ChangeTag, DiffTag, TextDiff};
use std::{ops::Range, sync::Arc};

const PREVIEW_PADDING_X: f32 = 36.;
const HEADER_HEIGHT: f32 = 40.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Author {
    User,
    Agent,
    External,
}

impl Author {
    fn from_source(source: &str) -> Self {
        match source {
            "agent" => Self::Agent,
            "external" => Self::External,
            _ => Self::User,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::User => "我",
            Self::Agent => "AI",
            Self::External => "外部",
        }
    }

    fn dot_color(self, is_dark: bool) -> Rgba {
        match (self, is_dark) {
            (Self::User, false) => rgb(0x2383e2),
            (Self::User, true) => rgb(0x529cca),
            (Self::Agent, false) => rgb(0x8b5cf6),
            (Self::Agent, true) => rgb(0xa78bfa),
            (Self::External, false) => rgb(0xd97706),
            (Self::External, true) => rgb(0xf59e0b),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AuthorFilter {
    All,
    AgentOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CompareTarget {
    /// Show what the selected version changed relative to its predecessor.
    Previous,
    /// Show differences between the current draft and the selected version.
    Current,
    /// Clean read-only view of the selected version with no diff highlights.
    Clean,
}

#[derive(Clone, Debug)]
struct Version {
    time_label: String,
    time_with_seconds: String,
    author: Author,
    detail: &'static str,
    hash: String,
    prev_hash: Option<String>,
    prev_time_label: Option<String>,
    is_current: bool,
    is_baseline: bool,
}

struct LineChange {
    position: DiffLinePosition,
    base: Range<usize>,
    target: Range<usize>,
}

#[derive(Clone, Copy, Debug, Default)]
struct RestoreStats {
    hunks: usize,
    added_lines: usize,
    removed_lines: usize,
}

struct RestoreModal {
    editor: Option<Entity<BlockEditorState>>,
    scroll: ScrollHandle,
    stats: RestoreStats,
}

struct Preview {
    selected: usize,
    compare: CompareTarget,
    show_source_diff: bool,
    /// Exact raw text of the selected historical version.
    selected_text: SharedString,
    /// Exact raw text of the comparison base (`prev_version` or `current_draft`).
    base_text: String,
    /// Exact raw text of the active buffer at comparison time (safety guard for restore).
    compared_draft: String,
    /// Whether the selected version differs from the current draft.
    differs_from_draft: bool,
    /// Whether `base_text != selected_text` under the active `compare` mode.
    has_raw_diff: bool,
    /// Navigable block-level WYSIWYG changes (for Markdown mode).
    wysiwyg_changes: Vec<DiffChange>,
    /// Line-level diff state & changes (for source diff mode and non-Markdown files).
    source_diff: Option<Entity<DiffState>>,
    line_changes: Vec<LineChange>,
    active_change: usize,
    /// Notion-style full-preview restore confirmation modal.
    restore_modal: Option<RestoreModal>,
}

impl Preview {
    fn change_count(&self, is_markdown: bool) -> usize {
        if self.compare == CompareTarget::Clean {
            return 0;
        }
        if is_markdown && !self.show_source_diff {
            self.wysiwyg_changes.len()
        } else {
            self.line_changes.len()
        }
    }

    /// Label for the per-change action when the current diff maps directly onto `compared_draft`.
    fn partial_action_label(&self) -> Option<&'static str> {
        match self.compare {
            CompareTarget::Current => Some("恢复此处"),
            CompareTarget::Previous if !self.differs_from_draft && self.has_raw_diff => {
                Some("撤销此处")
            }
            _ => None,
        }
    }
}

pub(super) struct Drawer {
    pub(super) path: String,
    pub(super) role: PaneRole,
    is_markdown: bool,
    open: bool,
    focus: FocusHandle,
    list: ScrollHandle,
    scroll: ScrollHandle,
    database: PathBuf,
    versions: Vec<Version>,
    filter: AuthorFilter,
    has_agent_versions: bool,
    selection_indicator: SharedSelectionIndicator<usize>,
    filter_indicator: SharedSelectionIndicator<AuthorFilter>,
    compare_indicator: SharedSelectionIndicator<CompareTarget>,
    /// Reusable read-only WYSIWYG editor for Markdown history previews & inline diffs.
    editor: Option<Entity<BlockEditorState>>,
    preview: Option<Preview>,
}

fn line_changes(diff: &TextDiff<'_, '_, '_, str>) -> Vec<LineChange> {
    let offsets = |lines: &[&str]| {
        let mut offsets = vec![0];
        for line in lines {
            offsets.push(offsets.last().unwrap() + line.len());
        }
        offsets
    };
    let base = offsets(diff.old_slices());
    let target = offsets(diff.new_slices());
    diff.ops()
        .iter()
        .filter(|op| op.tag() != DiffTag::Equal)
        .map(|op| {
            let old = op.old_range();
            let new = op.new_range();
            LineChange {
                position: if old.is_empty() {
                    DiffLinePosition::new("history", DiffSide::Modified, new.start + 1)
                } else {
                    DiffLinePosition::new("history", DiffSide::Original, old.start + 1)
                },
                base: base[old.start]..base[old.end],
                target: target[new.start]..target[new.end],
            }
        })
        .collect()
}

fn compute_restore_stats(current: &str, target: &str) -> RestoreStats {
    let diff = TextDiff::configure()
        .timeout(Duration::from_millis(150))
        .diff_lines(current, target);
    let hunks = diff
        .ops()
        .iter()
        .filter(|op| op.tag() != DiffTag::Equal)
        .count();
    let mut added_lines = 0usize;
    let mut removed_lines = 0usize;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => added_lines += 1,
            ChangeTag::Delete => removed_lines += 1,
            ChangeTag::Equal => {}
        }
    }
    RestoreStats {
        hunks,
        added_lines,
        removed_lines,
    }
}

fn weekday_zh(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Mon => "星期一",
        Weekday::Tue => "星期二",
        Weekday::Wed => "星期三",
        Weekday::Thu => "星期四",
        Weekday::Fri => "星期五",
        Weekday::Sat => "星期六",
        Weekday::Sun => "星期日",
    }
}

fn format_version_time(timestamp: i64, today: chrono::NaiveDate) -> (String, String) {
    let time = chrono::DateTime::from_timestamp(timestamp, 0)
        .unwrap_or_else(chrono::Utc::now)
        .with_timezone(&chrono::Local);
    let date = time.date_naive();
    let days = (today - date).num_days();
    let prefix = match days {
        0 => "今天".to_string(),
        1 => "昨天".to_string(),
        2..=6 => weekday_zh(date.weekday()).to_string(),
        _ if date.year() == today.year() => time.format("%-m月%-d日").to_string(),
        _ => time.format("%Y年%-m月%-d日").to_string(),
    };
    (
        format!("{prefix} {}", time.format("%H:%M")),
        format!("{prefix} {}", time.format("%H:%M:%S")),
    )
}

fn detail_for_source(source: &str) -> &'static str {
    match source {
        "agent" => "AI 修改",
        "auto" => "自动保存",
        "save" => "手动保存",
        "external" => "外部修改",
        "restore" => "版本恢复",
        _ => "历史记录",
    }
}

/// Build a deduplicated, noise-free version timeline from raw `folio_history` entries.
fn build_versions(
    entries: &[folio_history::Entry],
    current_saved_revision: &str,
    buffer_dirty: bool,
    today: chrono::NaiveDate,
) -> Vec<Version> {
    let mut versions: Vec<Version> = Vec::new();
    let mut current_marked = false;

    for (index, entry) in entries.iter().enumerate() {
        let author = Author::from_source(&entry.source);
        let detail = detail_for_source(&entry.source);
        let (time_label, time_with_seconds) = format_version_time(entry.started, today);

        if !entry.interrupted {
            let duplicate = versions.last().is_some_and(|v| v.hash == entry.after);
            if !duplicate {
                let is_current =
                    !buffer_dirty && !current_marked && entry.after == current_saved_revision;
                if is_current {
                    current_marked = true;
                }
                let prev_hash = (!entry.before.is_empty() && entry.before != entry.after)
                    .then(|| entry.before.clone());
                versions.push(Version {
                    time_label: time_label.clone(),
                    time_with_seconds: time_with_seconds.clone(),
                    author,
                    detail,
                    hash: entry.after.clone(),
                    prev_hash,
                    prev_time_label: None,
                    is_current,
                    is_baseline: false,
                });
            }
        } else if !entry.before.is_empty()
            && versions.last().is_none_or(|v| v.hash != entry.before)
        {
            versions.push(Version {
                time_label: time_label.clone(),
                time_with_seconds: time_with_seconds.clone(),
                author,
                detail: "中断前快照",
                hash: entry.before.clone(),
                prev_hash: None,
                prev_time_label: None,
                is_current: false,
                is_baseline: false,
            });
        }

        // Only emit an intermediate `before` snapshot when there is a real discontinuity.
        let is_oldest = index + 1 == entries.len();
        if !is_oldest
            && !entry.interrupted
            && !entry.before.is_empty()
            && entries
                .get(index + 1)
                .is_some_and(|older| !older.interrupted && older.after != entry.before)
            && versions.last().is_none_or(|v| v.hash != entry.before)
        {
            let older_hash = entries
                .get(index + 1)
                .filter(|o| !o.interrupted && o.after != entry.before)
                .map(|o| o.after.clone());
            versions.push(Version {
                time_label,
                time_with_seconds,
                author: Author::External,
                detail: "变更前状态",
                hash: entry.before.clone(),
                prev_hash: older_hash,
                prev_time_label: None,
                is_current: false,
                is_baseline: false,
            });
        }
    }

    // Keep one clean baseline snapshot at the bottom so the pre-history file state is always recoverable.
    if let Some(oldest) = entries.last()
        && !oldest.before.is_empty()
        && versions.last().is_none_or(|v| v.hash != oldest.before)
    {
        let (time_label, time_with_seconds) = format_version_time(oldest.started, today);
        versions.push(Version {
            time_label,
            time_with_seconds,
            author: Author::User,
            detail: "初始版本",
            hash: oldest.before.clone(),
            prev_hash: None,
            prev_time_label: None,
            is_current: !buffer_dirty
                && !current_marked
                && oldest.before == current_saved_revision,
            is_baseline: true,
        });
    }

    // Disambiguate adjacent versions that landed within the exact same minute.
    let mut needs_seconds = vec![false; versions.len()];
    for i in 1..versions.len() {
        if versions[i - 1].time_label == versions[i].time_label {
            needs_seconds[i - 1] = true;
            needs_seconds[i] = true;
        }
    }
    for (v, show_sec) in versions.iter_mut().zip(needs_seconds) {
        if show_sec {
            v.time_label = v.time_with_seconds.clone();
        }
    }

    // Populate human-readable predecessor labels so the UI always tells the user
    // exactly which two versions are being compared.
    for i in 0..versions.len() {
        let Some(prev_hash) = versions[i].prev_hash.clone() else {
            continue;
        };
        let label = versions[i + 1..]
            .iter()
            .find(|older| older.hash == prev_hash)
            .map(|older| {
                if older.is_baseline {
                    format!("初始版本 ({})", older.time_label)
                } else {
                    older.time_label.clone()
                }
            })
            .unwrap_or_else(|| "上一版本".to_owned());
        versions[i].prev_time_label = Some(label);
    }

    versions
}

fn default_compare_for_version(v: &Version, preferred: Option<CompareTarget>) -> CompareTarget {
    if v.is_current {
        return CompareTarget::Previous;
    }
    if v.prev_hash.is_none() {
        return match preferred {
            Some(CompareTarget::Clean) => CompareTarget::Clean,
            _ => CompareTarget::Current,
        };
    }
    match preferred {
        Some(CompareTarget::Current) => CompareTarget::Current,
        _ => CompareTarget::Previous,
    }
}

fn create_readonly_markdown_editor(
    doc_path: &Path,
    settings: &AppSettings,
    math: &Entity<crate::math::MathRenderer>,
    scroll: ScrollHandle,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> Entity<BlockEditorState> {
    let extensions = crate::markdown::extensions::markdown_extensions(
        math,
        crate::math::MathDisplaySize::Markdown,
        cx,
    );
    let callout_styles: Vec<_> = crate::markdown::extensions::CALLOUTS
        .iter()
        .map(|&(name, title, color)| CalloutStyle {
            name: name.into(),
            title: title.into(),
            color: gpui_kit::rgb(color).into(),
        })
        .collect();
    let doc_dir = doc_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let image_cache = crate::image::MarkdownImageCache::default();
    let body_size = px(settings.markdown_font_size as f32);
    let rem_size = window.rem_size();
    let inline_code = ui::inline_code_style(settings, body_size);
    let block_code = ui::block_code_style(settings, body_size);
    let paragraph_gap = ui::markdown_paragraph_gap(body_size, rem_size);
    let heading_size = body_size;

    cx.new(|cx| {
        let mut editor = BlockEditorState::new(window, cx)
            .with_content_folding()
            .with_clipboard_policy(markdown_editor::ClipboardPolicy::Host)
            .with_image_source(move |uri| {
                crate::image::resolve_markdown_image_source_cached(&doc_dir, uri, &image_cache)
            });
        let _ = editor.set_markdown_extensions(extensions, cx);
        editor.set_callout_styles(callout_styles, cx);
        editor.set_scroll_handle(scroll);
        editor.set_code_styles(inline_code, block_code, cx);
        editor.set_typography_styles(
            paragraph_gap,
            move |level| ui::markdown_heading_style(heading_size, level),
            cx,
        );
        editor.set_readonly(true, cx);
        editor
    })
}

/// Render a scrollable read-only `BlockEditor` viewport using the exact scroll
/// container, smooth wheel capture, and scrollbar contract as `MarkdownPane`.
fn render_wysiwyg_viewport(
    scroll_id: &'static str,
    editor: &Entity<BlockEditorState>,
    scroll: &ScrollHandle,
    settings: &AppSettings,
    bottom_padding: Pixels,
    capture_wheel: bool,
    overlay: Option<AnyElement>,
    window: &mut Window,
    cx: &App,
) -> AnyElement {
    if editor.read(cx).advance_scroll_glide(!cx.reduce_motion()) {
        window.request_animation_frame();
    }
    let wheel_line_height = px((settings.markdown_font_size as f32 * 2.0).clamp(30.0, 36.0));

    div()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .when(capture_wheel, |area| {
            let editor = editor.clone();
            area.child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |_, hitbox, window, _| {
                        let editor = editor.clone();
                        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture
                                || event.modifiers.control
                                || event.modifiers.shift
                                || !hitbox.should_handle_scroll(window)
                            {
                                return;
                            }
                            match event.delta {
                                ScrollDelta::Lines(delta)
                                    if delta.y != 0.0 && delta.x == 0.0 =>
                                {
                                    let pixel_y = event.delta.pixel_delta(wheel_line_height).y;
                                    let handled = editor.update(cx, |ed, cx| {
                                        if cx.reduce_motion() {
                                            ed.instant_wheel_scroll(pixel_y, cx)
                                        } else {
                                            ed.smooth_wheel_scroll(pixel_y, cx)
                                        }
                                    });
                                    if handled {
                                        cx.stop_propagation();
                                    }
                                }
                                ScrollDelta::Pixels(_) => {
                                    editor.update(cx, |ed, _| ed.cancel_smooth_scroll());
                                }
                                _ => {}
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
        })
        .child(
            div()
                .id(scroll_id)
                .size_full()
                .flex()
                .items_start()
                .justify_center()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .flex_shrink_0()
                        .font_family(ui::sans_font(&settings.markdown_font))
                        .text_embolden(crate::model::stroke_strength(settings.markdown_font_weight))
                        .text_size(px(settings.markdown_font_size as f32))
                        .when_some(settings.markdown_line_height.ratio(), |el, ratio| {
                            el.line_height(relative(ratio))
                        })
                        .when(settings.line_width_limited, |content| {
                            content.max_w(px(
                                crate::markdown::LIMITED_LINE_WIDTH + PREVIEW_PADDING_X * 2.,
                            ))
                        })
                        .px(px(PREVIEW_PADDING_X))
                        .pt(SPACING.group)
                        .pb(bottom_padding)
                        .child(BlockEditor::new(editor)),
                ),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .child(ui::scrollbar_vertical(scroll)),
        )
        .children(overlay)
        .into_any_element()
}

impl Workspace {
    pub(in crate::workspace) fn open_history(
        &mut self,
        file: &ProjectFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) = self
            .open_file(file, window, cx)
            .and_then(|_| self.load_history(PaneKey::tab(&file.path), window, cx))
        {
            self.report(error, cx);
        }
    }

    fn load_history(
        &mut self,
        key: PaneKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let path = key.path.as_str();
        self.documents.review = None;
        let database = storage::history_path(self.projects.directory().map(|p| p.id.as_str()))?;
        let mut versions = Vec::new();
        if database.try_exists()? {
            let _guard = folio_history::WRITER.lock().unwrap();
            let disk = self.read_workspace_document(path)?;
            let mut db = folio_history::History::open(&database).map_err(io::Error::other)?;
            db.reconcile(path, &disk.revision)
                .map_err(io::Error::other)?;
            let today = chrono::Local::now().date_naive();
            let entries = db.entries(path).map_err(io::Error::other)?;
            let buffer = &self.documents.open[path].buffer;
            versions = build_versions(&entries, &buffer.saved().revision, buffer.is_dirty(), today);
        }

        let is_markdown = files::is_markdown(path);
        let scroll = ScrollHandle::new();
        let editor = is_markdown.then(|| {
            let full_path = self.document_path(path);
            create_readonly_markdown_editor(
                &full_path,
                &self.settings,
                &self.math,
                scroll.clone(),
                window,
                cx,
            )
        });
        let has_agent_versions = versions.iter().any(|v| v.author == Author::Agent);
        let initial = (!versions.is_empty()).then_some(0);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);

        self.documents.history = Some(Drawer {
            role: key.role,
            is_markdown,
            open: true,
            focus,
            list: ScrollHandle::new(),
            scroll,
            path: path.to_owned(),
            database,
            versions,
            filter: AuthorFilter::All,
            has_agent_versions,
            selection_indicator: SharedSelectionIndicator::default(),
            filter_indicator: SharedSelectionIndicator::default(),
            compare_indicator: SharedSelectionIndicator::default(),
            editor,
            preview: None,
        });

        if let Some(index) = initial {
            self.select_version(index, None, cx)?;
        }
        cx.notify();
        Ok(())
    }

    fn select_version(
        &mut self,
        index: usize,
        preferred_compare: Option<CompareTarget>,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let (database, path, is_markdown, version, show_source_diff, editor) = {
            let drawer = self.documents.history.as_ref().unwrap();
            let show_source_diff = drawer
                .preview
                .as_ref()
                .map_or(!drawer.is_markdown, |p| p.show_source_diff);
            (
                drawer.database.clone(),
                drawer.path.clone(),
                drawer.is_markdown,
                drawer.versions[index].clone(),
                show_source_diff,
                drawer.editor.clone(),
            )
        };

        let db = folio_history::History::open(&database).map_err(io::Error::other)?;
        let selected_bytes = db.content(&version.hash).map_err(io::Error::other)?;
        let selected_text = String::from_utf8(selected_bytes).map_err(io::Error::other)?;
        let current_draft = self.documents.open[&path].buffer.text().to_owned();
        let differs_from_draft = selected_text != current_draft;
        let effective_compare = default_compare_for_version(&version, preferred_compare);

        let base_text = match effective_compare {
            CompareTarget::Previous => {
                if let Some(prev_hash) = &version.prev_hash {
                    let prev_bytes = db.content(prev_hash).map_err(io::Error::other)?;
                    String::from_utf8(prev_bytes).map_err(io::Error::other)?
                } else {
                    selected_text.clone()
                }
            }
            CompareTarget::Current => current_draft.clone(),
            CompareTarget::Clean => selected_text.clone(),
        };

        let has_raw_diff = effective_compare != CompareTarget::Clean && base_text != selected_text;
        let (old_header, new_header) = match effective_compare {
            CompareTarget::Previous => ("a/previous", "b/selected"),
            CompareTarget::Current => ("a/current", "b/history"),
            CompareTarget::Clean => ("a/selected", "b/selected"),
        };

        let (line_changes, source_diff) = if has_raw_diff {
            let lines = TextDiff::configure()
                .timeout(Duration::from_millis(150))
                .diff_lines(&base_text, &selected_text);
            let changes = line_changes(&lines);
            let diff = if changes.is_empty() {
                None
            } else {
                let patch = lines
                    .unified_diff()
                    .header(old_header, new_header)
                    .to_string();
                let files = DiffFile::parse(&patch).map_err(io::Error::other)?;
                Some(cx.new(|cx| DiffState::new(files, cx).with_mode(DiffMode::Unified)))
            };
            (changes, diff)
        } else {
            (Vec::new(), None)
        };

        let is_dark = crate::theme::palette().is_dark();
        let partial_label = match effective_compare {
            CompareTarget::Current if has_raw_diff => Some("恢复此处"),
            CompareTarget::Previous if !differs_from_draft && has_raw_diff => Some("撤销此处"),
            _ => None,
        };
        let mut wysiwyg_changes = Vec::new();
        if let Some(editor) = editor {
            let result = editor.update(cx, |ed, cx| {
                if has_raw_diff {
                    ed.set_diff_sources(&base_text, &selected_text, is_dark, cx)
                } else {
                    ed.set_source(&selected_text, cx).map(|()| Vec::new())
                }
            });
            match result {
                Ok(changes) => {
                    if let Some(first) = changes.first() {
                        let block = first.block;
                        editor.update(cx, |ed, cx| {
                            ed.set_active_diff_change(Some(0), Some(block), cx);
                        });
                    }
                    let workspace = cx.entity().downgrade();
                    let block_action = partial_label.map(|label| DiffBlockAction {
                        label: label.into(),
                        on_click: Arc::new(move |change_idx, window, cx| {
                            let _ = workspace.update(cx, |app, cx| {
                                if let Err(error) =
                                    app.restore_version(Some(change_idx), window, cx)
                                {
                                    app.report(error, cx);
                                }
                            });
                        }),
                    });
                    editor.update(cx, |ed, cx| {
                        ed.set_diff_block_action(block_action, cx);
                    });
                    wysiwyg_changes = changes;
                }
                Err(_) => {
                    let _ = editor.update(cx, |ed, cx| ed.set_source(&selected_text, cx));
                }
            }
        }

        let drawer = self.documents.history.as_mut().unwrap();
        drawer.scroll.set_offset(point(px(0.), px(0.)));
        drawer.preview = Some(Preview {
            selected: index,
            compare: effective_compare,
            show_source_diff: if is_markdown { show_source_diff } else { true },
            selected_text: selected_text.into(),
            base_text,
            compared_draft: current_draft,
            differs_from_draft,
            has_raw_diff,
            wysiwyg_changes,
            source_diff,
            line_changes,
            active_change: 0,
            restore_modal: None,
        });
        cx.notify();
        Ok(())
    }

    fn open_restore_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((path, is_markdown, selected_text, compared_draft)) =
            self.documents.history.as_ref().and_then(|d| {
                let p = d.preview.as_ref()?;
                Some((
                    d.path.clone(),
                    d.is_markdown,
                    p.selected_text.to_string(),
                    p.compared_draft.clone(),
                ))
            })
        else {
            return;
        };

        let scroll = ScrollHandle::new();
        let editor = is_markdown.then(|| {
            let full_path = self.document_path(&path);
            let editor = create_readonly_markdown_editor(
                &full_path,
                &self.settings,
                &self.math,
                scroll.clone(),
                window,
                cx,
            );
            let _ = editor.update(cx, |ed, cx| ed.set_source(&selected_text, cx));
            editor
        });
        let stats = compute_restore_stats(&compared_draft, &selected_text);

        if let Some(preview) = self
            .documents
            .history
            .as_mut()
            .and_then(|d| d.preview.as_mut())
        {
            preview.restore_modal = Some(RestoreModal {
                editor,
                scroll,
                stats,
            });
            cx.notify();
        }
    }

    fn close_restore_modal(&mut self, cx: &mut Context<Self>) {
        if let Some(preview) = self
            .documents
            .history
            .as_mut()
            .and_then(|d| d.preview.as_mut())
        {
            preview.restore_modal = None;
            cx.notify();
        }
    }

    fn step_history_change(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(drawer) = self.documents.history.as_mut() else {
            return;
        };
        let is_markdown = drawer.is_markdown;
        let editor = drawer.editor.clone();
        let Some(preview) = drawer.preview.as_mut() else {
            return;
        };
        let count = preview.change_count(is_markdown);
        if count == 0 {
            return;
        }
        preview.active_change = (preview.active_change + if forward { 1 } else { count - 1 }) % count;
        let active = preview.active_change;

        if is_markdown && !preview.show_source_diff {
            if let (Some(editor), Some(change)) = (editor, preview.wysiwyg_changes.get(active)) {
                let block = change.block;
                editor.update(cx, |ed, cx| {
                    ed.set_active_diff_change(Some(active), Some(block), cx);
                });
            }
        } else if let (Some(diff), Some(change)) =
            (preview.source_diff.as_ref(), preview.line_changes.get(active))
        {
            let pos = change.position.clone();
            diff.update(cx, |d, cx| d.scroll_to_line(pos, cx));
        }
        cx.notify();
    }

    fn restore_blocked_reason(&self, path: &str, compared_draft: &str) -> Option<&'static str> {
        let buffer = &self.documents.open.get(path)?.buffer;
        if buffer.is_dirty() {
            return Some("当前有未保存草稿，请先保存后再恢复");
        }
        if buffer.is_deleted() {
            return Some("原文件已被删除，无法直接恢复");
        }
        if buffer.conflict().is_some() {
            return Some("文件存在外部冲突，请先处理冲突后再恢复");
        }
        if buffer.text() != compared_draft {
            return Some("当前内容已发生变化，请关闭弹窗重新选择版本");
        }
        None
    }

    fn restore_version(
        &mut self,
        change: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let drawer = self.documents.history.as_ref().unwrap();
        let path = drawer.path.clone();
        let database = drawer.database.clone();
        let is_markdown = drawer.is_markdown;
        let preview = drawer.preview.as_ref().unwrap();
        let selected = preview.selected;
        let compare = preview.compare;
        let differs_from_draft = preview.differs_from_draft;
        let prev_hash = drawer.versions[selected].prev_hash.clone();
        if let Some(reason) = self.restore_blocked_reason(&path, &preview.compared_draft) {
            return Err(io::Error::other(reason));
        }

        let mut text = preview.selected_text.to_string();
        let mut reverted_current_edit = false;
        if let Some(index) = change {
            text = preview.compared_draft.clone();
            if compare == CompareTarget::Current {
                if is_markdown && !preview.show_source_diff {
                    let block = &preview.wysiwyg_changes[index];
                    let replacement = &preview.selected_text[block.target_range.clone()];
                    text.replace_range(block.base_range.clone(), replacement);
                } else {
                    let block = &preview.line_changes[index];
                    text.replace_range(
                        block.base.clone(),
                        &preview.selected_text[block.target.clone()],
                    );
                }
            } else if compare == CompareTarget::Previous && !differs_from_draft {
                reverted_current_edit = true;
                if is_markdown && !preview.show_source_diff {
                    let block = &preview.wysiwyg_changes[index];
                    let replacement = &preview.base_text[block.base_range.clone()];
                    text.replace_range(block.target_range.clone(), replacement);
                } else {
                    let block = &preview.line_changes[index];
                    text.replace_range(
                        block.target.clone(),
                        &preview.base_text[block.base.clone()],
                    );
                }
            } else {
                return Err(io::Error::other("请先切换到「对比当前」模式再执行局部恢复"));
            }
        }

        if !self.save_with_mode(&path, SaveMode::Restore(&text), cx)? {
            return Err(io::Error::other("磁盘内容已变化，未覆盖文件"));
        }
        let document = &self.documents.open[&path];
        if !files::is_markdown(&path) {
            document.reload_editors(self.documents.reading_editors.get(&path), window, cx);
        }
        self.documents.source_changed(&path);
        self.sync_markdown_panes(&path, window, cx);
        if change.is_some() {
            // Refresh timeline versions from SQLite so the new restore snapshot and
            // `is_current` badge stay accurate, then stay focused on the target version.
            let target_hash = if reverted_current_edit {
                prev_hash
            } else {
                self.documents
                    .history
                    .as_ref()
                    .and_then(|d| d.versions.get(selected))
                    .map(|v| v.hash.clone())
            };
            if database.try_exists()? {
                let _guard = folio_history::WRITER.lock().unwrap();
                let db = folio_history::History::open(&database).map_err(io::Error::other)?;
                let entries = db.entries(&path).map_err(io::Error::other)?;
                let buffer = &self.documents.open[&path].buffer;
                let today = chrono::Local::now().date_naive();
                let refreshed =
                    build_versions(&entries, &buffer.saved().revision, buffer.is_dirty(), today);
                if let Some(drawer) = self.documents.history.as_mut() {
                    drawer.has_agent_versions =
                        refreshed.iter().any(|v| v.author == Author::Agent);
                    drawer.versions = refreshed;
                }
            }
            let next_idx = target_hash
                .as_deref()
                .and_then(|h| {
                    self.documents
                        .history
                        .as_ref()
                        .and_then(|d| d.versions.iter().position(|v| v.hash == h))
                })
                .unwrap_or(0);
            let next_compare = if next_idx == 0 {
                CompareTarget::Previous
            } else {
                CompareTarget::Current
            };
            self.select_version(next_idx, Some(next_compare), cx)?;
        } else {
            self.close_history(window, cx);
        }
        self.report("已恢复，恢复前的内容保留在历史版本中", cx);
        Ok(())
    }
}

impl Workspace {
    pub(super) fn history_toggle(&self, key: PaneKey, cx: &mut Context<Self>) -> AnyElement {
        let active = self
            .documents
            .history
            .as_ref()
            .is_some_and(|d| d.open && d.path == key.path && d.role == key.role);
        let label = if active {
            "退出历史版本"
        } else {
            "历史版本"
        };
        let id = SharedString::from(format!("history-{:?}-{}", key.role, key.path));
        with_folio_tooltip(
            SharedString::from(format!("tip-{id}")),
            "tab-bar",
            label,
            Button::new(id)
                .ghost()
                .compact()
                .with_size(px(15.))
                .w(px(26.))
                .h(px(24.))
                .rounded(RADIUS.chip)
                .when(active, |b| b.bg(rgb(crate::theme::palette().selection)))
                .icon(ui::icon(IconName::Clock).size(px(14.)))
                .accessibility_label(label)
                .on_click(cx.listener(move |app, _, window, cx| {
                    if active {
                        app.close_history(window, cx);
                    } else if let Err(error) = app.load_history(key.clone(), window, cx) {
                        app.report(error, cx);
                    }
                })),
        )
        .into_any_element()
    }

    fn close_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let drawer = self.documents.history.as_mut().unwrap();
        drawer.open = false;
        if let Some(p) = drawer.preview.as_mut() {
            p.restore_modal = None;
        }
        let path = drawer.path.clone();
        if drawer.role == PaneRole::Tab {
            self.focus_document_tab(&path, window, cx);
        } else if let Some(md) = self.documents.markdown_panes.get(&PaneKey::reading(&path)) {
            md.update(cx, |pane, cx| pane.focus(window, cx));
        } else if let Some((editor, _)) = self.documents.reading_editors.get(&path) {
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
        cx.notify();
    }

    pub(super) fn history_surface(
        &self,
        key: &PaneKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let drawer = self
            .documents
            .history
            .as_ref()
            .filter(|d| d.path == key.path && d.role == key.role);
        let open = drawer.is_some_and(|d| d.open);
        let progress = if cx.reduce_motion() {
            if open { 1. } else { 0. }
        } else {
            ui::sample_drawer(
                SharedString::from(format!("history-motion-{:?}-{}", key.role, key.path)),
                open,
                window,
                cx,
            )
        };
        let drawer = drawer?;
        if !open && progress <= 0.001 {
            let workspace = cx.entity();
            cx.defer(move |cx| {
                workspace.update(cx, |app, _| {
                    if app.documents.history.as_ref().is_some_and(|d| !d.open) {
                        app.documents.history = None;
                    }
                })
            });
            return None;
        }
        let palette = crate::theme::palette();
        let width = if key.role == PaneRole::Reading {
            212.
        } else {
            252.
        };
        let timeline = ui::horizontal_drawer(
            ui::DrawerSide::Right,
            open,
            progress,
            width,
            drawer.timeline(cx),
        );
        let blocked_reason = drawer
            .preview
            .as_ref()
            .and_then(|p| self.restore_blocked_reason(&drawer.path, &p.compared_draft));
        let restore_modal = drawer.restore_modal(&self.settings, blocked_reason, window, cx);

        Some(
            div()
                .id("history-surface")
                .relative()
                .track_focus(&drawer.focus)
                .flex()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .text_size(px(13.))
                .text_color(rgb(palette.text))
                .bg(rgb(palette.surface))
                .on_action(
                    cx.listener(|app, _: &crate::workspace::Dismiss, window, cx| {
                        let has_modal = app
                            .documents
                            .history
                            .as_ref()
                            .and_then(|d| d.preview.as_ref())
                            .is_some_and(|p| p.restore_modal.is_some());
                        if has_modal {
                            app.close_restore_modal(cx);
                        } else {
                            app.close_history(window, cx);
                        }
                        cx.stop_propagation();
                    }),
                )
                .on_key_down(cx.listener(|app, event: &KeyDownEvent, _, cx| {
                    let has_modal = app
                        .documents
                        .history
                        .as_ref()
                        .and_then(|d| d.preview.as_ref())
                        .is_some_and(|p| p.restore_modal.is_some());
                    if has_modal {
                        return;
                    }
                    let mods = event.keystroke.modifiers;
                    if mods.alt && !mods.control && !mods.platform && !mods.shift {
                        match event.keystroke.key.as_str() {
                            "up" => {
                                app.step_history_change(false, cx);
                                cx.stop_propagation();
                            }
                            "down" => {
                                app.step_history_change(true, cx);
                                cx.stop_propagation();
                            }
                            _ => {}
                        }
                        return;
                    }
                    if mods.number_of_modifiers() != 0 {
                        return;
                    }
                    let drawer = app.documents.history.as_ref().unwrap();
                    let visible = drawer.visible_indices();
                    match event.keystroke.key.as_str() {
                        "up" | "down" if !visible.is_empty() => {
                            let old = drawer.preview.as_ref().map_or(visible[0], |p| p.selected);
                            let compare = drawer.preview.as_ref().map(|p| p.compare);
                            let pos = visible.iter().position(|&i| i == old).unwrap_or(0);
                            let next_pos = if event.keystroke.key == "up" {
                                pos.saturating_sub(1)
                            } else {
                                (pos + 1).min(visible.len() - 1)
                            };
                            let next = visible[next_pos];
                            app.documents
                                .history
                                .as_ref()
                                .unwrap()
                                .list
                                .scroll_to_item(next_pos);
                            if next != old
                                && let Err(error) = app.select_version(next, compare, cx)
                            {
                                app.report(error, cx);
                            }
                        }
                        "[" => app.step_history_change(false, cx),
                        "]" => app.step_history_change(true, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(drawer.page(&self.settings, window, cx))
                .child(timeline)
                .children(restore_modal)
                .into_any_element(),
        )
    }
}

impl Drawer {
    fn visible_indices(&self) -> Vec<usize> {
        self.versions
            .iter()
            .enumerate()
            .filter(|(_, v)| match self.filter {
                AuthorFilter::All => true,
                AuthorFilter::AgentOnly => v.author == Author::Agent,
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn timeline(&self, cx: &mut Context<Workspace>) -> Div {
        let palette = crate::theme::palette();
        let is_dark = palette.is_dark();
        let text = rgb(palette.text);
        let muted = rgb(palette.muted);
        let divider = palette.subtle_divider();
        let selection_bg = if is_dark {
            rgb(palette.selection)
        } else {
            rgb(palette.hover)
        };
        let hover_bg = rgb(palette.hover).opacity(if is_dark { 0.55 } else { 0.6 });
        let visible = self.visible_indices();
        let selected_index = self.preview.as_ref().map(|p| p.selected);

        let header = div()
            .h(px(HEADER_HEIGHT))
            .flex_shrink_0()
            .px(SPACING.inset)
            .border_b_1()
            .border_color(divider)
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(text)
                    .child("版本历史"),
            )
            .when(!self.versions.is_empty(), |row| {
                row.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(muted)
                        .child(format!("{}", visible.len())),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("history-close")
                    .ghost()
                    .compact()
                    .size(px(24.))
                    .rounded(RADIUS.chip)
                    .icon(ui::icon(IconName::Close).size(px(13.)))
                    .accessibility_label("退出历史版本")
                    .on_click(cx.listener(|app, _, window, cx| app.close_history(window, cx))),
            );

        let filter_bar = self.has_agent_versions.then(|| {
            let pill_bg = rgb(palette.surface);
            let track_bg = if is_dark {
                rgb(palette.hover).opacity(0.6)
            } else {
                rgb(palette.border).opacity(0.45)
            };
            div()
                .px(SPACING.inset_compact)
                .pt(SPACING.inline)
                .pb(SPACING.inline_tight)
                .flex_shrink_0()
                .child(
                    div()
                        .relative()
                        .p(px(2.))
                        .rounded(RADIUS.control)
                        .bg(track_bg)
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(
                            self.filter_indicator
                                .layer(self.filter, pill_bg)
                                .radius(px(5.))
                                .animated(!cx.reduce_motion()),
                        )
                        .children([
                            (AuthorFilter::All, "全部", None),
                            (
                                AuthorFilter::AgentOnly,
                                "仅 AI",
                                Some(Author::Agent.dot_color(is_dark)),
                            ),
                        ]
                        .into_iter()
                        .map(|(mode, label, dot)| {
                            let active = self.filter == mode;
                            div()
                                .id(("history-filter", mode as usize))
                                .relative()
                                .flex_1()
                                .h(px(24.))
                                .rounded(px(5.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(5.))
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .when(active, |el| {
                                    el.font_weight(FontWeight::MEDIUM)
                                        .text_color(text)
                                        .child(self.filter_indicator.marker())
                                })
                                .when(!active, |el| el.text_color(muted))
                                .when_some(dot, |el, color| {
                                    el.child(div().size(px(6.)).rounded_full().bg(color))
                                })
                                .child(label)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    let target_idx = {
                                        let drawer = app.documents.history.as_mut().unwrap();
                                        if drawer.filter == mode {
                                            return;
                                        }
                                        drawer.filter = mode;
                                        let vis = drawer.visible_indices();
                                        let cur = drawer.preview.as_ref().map(|p| p.selected);
                                        if cur.is_some_and(|c| vis.contains(&c)) {
                                            None
                                        } else {
                                            vis.first().copied()
                                        }
                                    };
                                    if let Some(idx) = target_idx {
                                        let compare = app
                                            .documents
                                            .history
                                            .as_ref()
                                            .and_then(|d| d.preview.as_ref())
                                            .map(|p| p.compare);
                                        if let Err(error) = app.select_version(idx, compare, cx) {
                                            app.report(error, cx);
                                        }
                                    } else {
                                        cx.notify();
                                    }
                                }))
                        })),
                )
        });

        let selected_visible = selected_index.filter(|idx| visible.contains(idx));

        let list = div()
            .id("history-versions")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.list)
            .px(SPACING.inset_compact)
            .py(SPACING.inline)
            .child(
                div()
                    .relative()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .when_some(selected_visible, |el, active_idx| {
                        el.child(
                            self.selection_indicator
                                .layer(active_idx, selection_bg)
                                .radius(RADIUS.control)
                                .animated(!cx.reduce_motion()),
                        )
                    })
                    .children(visible.into_iter().map(|index| {
                        let v = &self.versions[index];
                        let selected = selected_index == Some(index);
                        let dot_color = v.author.dot_color(is_dark);
                        let tooltip = if v.is_baseline {
                            format!("{} · 初始版本", v.time_with_seconds)
                        } else {
                            format!("{} · {}", v.time_with_seconds, v.detail)
                        };
                        let badge_bg = if is_dark {
                            rgb(palette.surface).opacity(0.65)
                        } else {
                            rgb(palette.surface).opacity(0.85)
                        };

                        div()
                            .id(("history-version", index))
                            .relative()
                            .w_full()
                            .rounded(RADIUS.control)
                            .px(px(10.))
                            .py(px(7.))
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .cursor_pointer()
                            .when(selected, |row| row.child(self.selection_indicator.marker()))
                            .when(!selected, |row| row.hover(move |s| s.bg(hover_bg)))
                            .folio_tooltip("history-list", tooltip)
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(px(12.5))
                                            .font_weight(if selected {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(text)
                                            .child(v.time_label.clone()),
                                    )
                                    .when(v.is_current, |row| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(5.))
                                                .py(px(1.))
                                                .rounded(px(4.))
                                                .bg(badge_bg)
                                                .text_size(px(10.5))
                                                .text_color(muted)
                                                .child("当前"),
                                        )
                                    })
                                    .when(v.is_baseline && !v.is_current, |row| {
                                        row.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(10.5))
                                                .text_color(muted)
                                                .child("初始"),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .size(px(6.))
                                            .rounded_full()
                                            .flex_shrink_0()
                                            .bg(dot_color),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(muted)
                                            .child(v.author.label()),
                                    ),
                            )
                            .on_click(cx.listener(move |app, _, window, cx| {
                                let (focus, compare) = {
                                    let drawer = app.documents.history.as_ref().unwrap();
                                    (
                                        drawer.focus.clone(),
                                        drawer.preview.as_ref().map(|p| p.compare),
                                    )
                                };
                                window.focus(&focus, cx);
                                if let Err(error) = app.select_version(index, compare, cx) {
                                    app.report(error, cx);
                                }
                            }))
                    })),
            );

        div()
            .size_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(divider)
            .bg(rgb(palette.background))
            .child(header)
            .children(filter_bar)
            .child(list)
    }

    fn page(
        &self,
        settings: &AppSettings,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Div {
        let palette = crate::theme::palette();
        let is_dark = palette.is_dark();
        let text_color = rgb(palette.text);
        let muted = rgb(palette.muted);
        let divider = palette.subtle_divider();

        let page = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden();

        let Some(p) = &self.preview else {
            return page
                .items_center()
                .justify_center()
                .gap(SPACING.inset_compact)
                .text_color(muted)
                .child(ui::icon(IconName::Clock).size(px(28.)))
                .child(if self.versions.is_empty() {
                    "此文件还没有历史版本"
                } else {
                    "无法读取此版本"
                });
        };

        let v = &self.versions[p.selected];
        let copy_text = p.selected_text.clone();
        let dot_color = v.author.dot_color(is_dark);

        // Explicit human-readable comparison basis so the user never has to guess
        // what green/red highlights are diffing against.
        let basis_info: Option<(String, &'static str)> = match p.compare {
            CompareTarget::Previous => v.prev_time_label.as_ref().map(|prev| {
                (
                    format!("较 {prev} 的改动"),
                    "绿底为该版本新增内容，红底删除线为该版本删除内容",
                )
            }),
            CompareTarget::Current => Some((
                "当前稿 → 此版本".to_owned(),
                "绿底为恢复后将还原的内容，红底删除线为恢复后将移除的内容",
            )),
            CompareTarget::Clean => Some((
                "纯净预览".to_owned(),
                "仅展示该版本的完整内容，不叠加差异高亮",
            )),
        };

        let compare_options: Option<[(CompareTarget, &'static str); 2]> = if v.is_current {
            None
        } else if v.prev_hash.is_some() {
            Some([
                (CompareTarget::Previous, "本次修改"),
                (CompareTarget::Current, "对比当前"),
            ])
        } else {
            Some([
                (CompareTarget::Current, "对比当前"),
                (CompareTarget::Clean, "纯净原文"),
            ])
        };

        let bar = div()
            .h(px(HEADER_HEIGHT))
            .flex_shrink_0()
            .px(SPACING.inset)
            .border_b_1()
            .border_color(divider)
            .flex()
            .items_center()
            .gap(SPACING.inline)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(text_color)
                            .whitespace_nowrap()
                            .child(v.time_label.clone()),
                    )
                    .when(v.is_current, |row| {
                        row.child(
                            div()
                                .px(px(6.))
                                .py(px(1.5))
                                .rounded(px(4.))
                                .bg(rgb(palette.hover))
                                .text_size(px(11.))
                                .text_color(muted)
                                .whitespace_nowrap()
                                .child("当前版本"),
                        )
                    })
                    .when(!v.is_current, |row| {
                        row.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .child(div().size(px(6.)).rounded_full().bg(dot_color))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(muted)
                                        .whitespace_nowrap()
                                        .child(v.author.label()),
                                ),
                        )
                    })
                    .when_some(basis_info, |row, (label, tip)| {
                        row.child(
                            div()
                                .id("history-diff-basis")
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .min_w_0()
                                .folio_tooltip("history-bar", tip)
                                .child(div().text_size(px(11.5)).text_color(muted).child("·"))
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(11.5))
                                        .text_color(muted)
                                        .child(label),
                                ),
                        )
                    }),
            )
            .when_some(compare_options, |row, options| {
                let pill_bg = palette.elevated_surface();
                let track_bg = if is_dark {
                    rgb(palette.hover).opacity(0.6)
                } else {
                    rgb(palette.hover)
                };
                let selected_idx = p.selected;
                row.child(
                    div()
                        .ml(SPACING.inline_tight)
                        .relative()
                        .p(px(2.))
                        .rounded(RADIUS.chip)
                        .bg(track_bg)
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(
                            self.compare_indicator
                                .layer(p.compare, pill_bg)
                                .radius(px(5.))
                                .animated(!cx.reduce_motion()),
                        )
                        .children(options.into_iter().map(|(target, label)| {
                            let active = p.compare == target;
                            div()
                                .id(("history-compare", target as usize))
                                .relative()
                                .h(px(22.))
                                .px(px(8.))
                                .rounded(px(5.))
                                .flex()
                                .items_center()
                                .cursor_pointer()
                                .text_size(px(11.5))
                                .whitespace_nowrap()
                                .when(active, |el| {
                                    el.font_weight(FontWeight::MEDIUM)
                                        .text_color(text_color)
                                        .child(self.compare_indicator.marker())
                                })
                                .when(!active, |el| el.text_color(muted))
                                .child(label)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    let cur = app
                                        .documents
                                        .history
                                        .as_ref()
                                        .and_then(|d| d.preview.as_ref())
                                        .map(|p| p.compare);
                                    if cur == Some(target) {
                                        return;
                                    }
                                    if let Err(error) =
                                        app.select_version(selected_idx, Some(target), cx)
                                    {
                                        app.report(error, cx);
                                    }
                                }))
                        })),
                )
            })
            .child(div().flex_1())
            .child(with_folio_tooltip(
                "history-copy-tip",
                "history-bar",
                "复制此版本原文",
                Button::new("history-copy")
                    .ghost()
                    .compact()
                    .w(px(26.))
                    .h(px(24.))
                    .rounded(RADIUS.chip)
                    .icon(ui::icon(IconName::Copy).size(px(14.)))
                    .accessibility_label("复制此版本原文")
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy_text.to_string()))
                    }),
            ))
            .when(self.is_markdown, |row| {
                let source_active = p.show_source_diff;
                let tip = if source_active {
                    "返回所见即所得"
                } else {
                    "查看源码差异"
                };
                row.child(with_folio_tooltip(
                    "history-source-tip",
                    "history-bar",
                    tip,
                    Button::new("history-source-toggle")
                        .ghost()
                        .compact()
                        .w(px(26.))
                        .h(px(24.))
                        .rounded(RADIUS.chip)
                        .when(source_active, |b| b.bg(rgb(palette.selection)))
                        .icon(ui::icon(IconName::Code).size(px(14.)))
                        .accessibility_label(tip)
                        .on_click(cx.listener(|app, _, _, cx| {
                            let p = app
                                .documents
                                .history
                                .as_mut()
                                .unwrap()
                                .preview
                                .as_mut()
                                .unwrap();
                            p.show_source_diff = !p.show_source_diff;
                            p.active_change = 0;
                            cx.notify();
                        })),
                ))
            })
            .child(if p.differs_from_draft {
                ui::button_primary("history-restore", "")
                    .min_h(px(26.))
                    .px(px(10.))
                    .py(px(3.))
                    .gap(px(5.))
                    .text_size(px(12.))
                    .child(ui::icon(IconName::RotateCcw).size(px(12.5)))
                    .child("开始恢复")
                    .on_click(cx.listener(|app, _, window, cx| {
                        app.open_restore_modal(window, cx);
                    }))
                    .into_any_element()
            } else {
                div()
                    .id("history-restore-disabled")
                    .min_h(px(26.))
                    .px(px(10.))
                    .py(px(3.))
                    .rounded(RADIUS.control)
                    .bg(rgb(palette.accent).opacity(0.35))
                    .text_color(rgb(palette.on_accent).opacity(0.88))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .text_size(px(12.))
                    .folio_tooltip("history-bar", "当前已是此版本")
                    .child(ui::icon(IconName::RotateCcw).size(px(12.5)))
                    .child("开始恢复")
                    .into_any_element()
            });

        let change_count = p.change_count(self.is_markdown);
        let partial_action_label =
            (change_count > 0 && p.restore_modal.is_none()).then(|| p.partial_action_label()).flatten();
        let active = p.active_change.min(change_count.saturating_sub(1));

        let floating_pill: Option<AnyElement> = if change_count > 0 {
            Some(
                div()
                    .absolute()
                    .bottom(px(20.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("history-change-pill")
                            .occlude()
                            .h(px(34.))
                            .px(px(10.))
                            .rounded_full()
                            .bg(palette.elevated_surface())
                            .border_1()
                            .border_color(palette.card_border())
                            .shadow(palette.popover_shadow())
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                div()
                                    .px(px(6.))
                                    .text_size(px(12.))
                                    .text_color(text_color)
                                    .whitespace_nowrap()
                                    .child(format!("{} / {} 项更改", active + 1, change_count)),
                            )
                            .child(
                                Button::new("history-change-prev")
                                    .ghost()
                                    .compact()
                                    .size(px(24.))
                                    .rounded_full()
                                    .icon(ui::icon(IconName::ChevronUp).size(px(13.)))
                                    .accessibility_label("上一处更改")
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.step_history_change(false, cx);
                                    })),
                            )
                            .child(
                                Button::new("history-change-next")
                                    .ghost()
                                    .compact()
                                    .size(px(24.))
                                    .rounded_full()
                                    .icon(ui::icon(IconName::ChevronDown).size(px(13.)))
                                    .accessibility_label("下一处更改")
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.step_history_change(true, cx);
                                    })),
                            )
                            .when_some(partial_action_label, |pill, action_label| {
                                pill.child(div().w(px(1.)).h(px(14.)).mx(px(4.)).bg(divider))
                                    .child(
                                        div()
                                            .id("history-apply-change")
                                            .h(px(24.))
                                            .px(px(8.))
                                            .rounded_full()
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(palette.accent))
                                            .hover(move |s| s.bg(rgb(palette.hover)))
                                            .child(action_label)
                                            .on_click(cx.listener(move |app, _, window, cx| {
                                                if let Err(error) =
                                                    app.restore_version(Some(active), window, cx)
                                                {
                                                    app.report(error, cx);
                                                }
                                            })),
                                    )
                            }),
                    )
                    .into_any_element(),
            )
        } else if self.is_markdown
            && !p.show_source_diff
            && p.compare != CompareTarget::Clean
            && p.has_raw_diff
        {
            Some(
                div()
                    .absolute()
                    .bottom(px(20.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .id("history-whitespace-pill")
                            .occlude()
                            .h(px(32.))
                            .px(px(12.))
                            .rounded_full()
                            .bg(palette.elevated_surface())
                            .border_1()
                            .border_color(palette.card_border())
                            .shadow(palette.popover_shadow())
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(12.))
                            .text_color(muted)
                            .child("仅空白或源码格式变化")
                            .child(
                                div()
                                    .id("history-open-source-diff")
                                    .cursor_pointer()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(palette.accent))
                                    .child("查看源码")
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        let p = app
                                            .documents
                                            .history
                                            .as_mut()
                                            .unwrap()
                                            .preview
                                            .as_mut()
                                            .unwrap();
                                        p.show_source_diff = true;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        let body: AnyElement = if !self.is_markdown || p.show_source_diff {
            if let Some(diff) = &p.source_diff {
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(Diff::new(diff).soft_wrap(true).header_visible(false))
                    .children(floating_pill)
                    .into_any_element()
            } else {
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("history-plain-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .px(px(24.))
                            .py(px(20.))
                            .text_size(px(settings.editor_font_size as f32))
                            .font_family(settings.editor_font.clone())
                            .child(p.selected_text.clone()),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(ui::scrollbar_vertical(&self.scroll)),
                    )
                    .into_any_element()
            }
        } else if let Some(editor) = &self.editor {
            render_wysiwyg_viewport(
                "history-wysiwyg-scroll",
                editor,
                &self.scroll,
                settings,
                px(88.),
                p.restore_modal.is_none(),
                floating_pill,
                window,
                cx,
            )
        } else {
            div().flex_1().into_any_element()
        };

        page.child(bar).child(body)
    }

    fn restore_modal(
        &self,
        settings: &AppSettings,
        blocked_reason: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Option<AnyElement> {
        let p = self.preview.as_ref()?;
        let modal = p.restore_modal.as_ref()?;
        let v = &self.versions[p.selected];
        let palette = crate::theme::palette();
        let is_dark = palette.is_dark();
        let text = rgb(palette.text);
        let muted = rgb(palette.muted);
        let divider = palette.subtle_divider();
        let backdrop = rgba(if is_dark { 0x00000094 } else { 0x0000005c });
        let filename = Path::new(&self.path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.clone());
        let doc_title = filename
            .strip_suffix(".md")
            .or_else(|| filename.strip_suffix(".markdown"))
            .unwrap_or(&filename)
            .to_owned();
        let stats_summary = if modal.stats.hunks == 0 {
            "与当前正文内容一致".to_owned()
        } else {
            format!(
                "涉及 {} 处变更（+{} / −{} 行）",
                modal.stats.hunks, modal.stats.added_lines, modal.stats.removed_lines
            )
        };
        let dot_color = v.author.dot_color(is_dark);
        let current_time = self
            .versions
            .iter()
            .find(|ver| ver.is_current)
            .map(|ver| ver.time_label.clone())
            .unwrap_or_else(|| "当前稿".to_owned());

        let checklist_item = |icon: IconName, title: &'static str, desc: String| {
            div()
                .flex()
                .items_start()
                .gap(px(10.))
                .child(
                    div()
                        .mt(px(2.))
                        .flex_shrink_0()
                        .text_color(muted)
                        .child(ui::icon(icon).size(px(15.))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(text)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .line_height(relative(1.45))
                                .text_color(muted)
                                .child(desc),
                        ),
                )
        };

        // Minimal dual-card visual echoing Notion's restore confirmation sidebar.
        let card_line = |w: f32| {
            div()
                .h(px(4.))
                .w(px(w))
                .rounded_full()
                .bg(rgb(palette.border).opacity(if is_dark { 0.65 } else { 0.85 }))
        };
        let version_cards = div()
            .relative()
            .h(px(88.))
            .w_full()
            .child(
                div()
                    .absolute()
                    .top(px(10.))
                    .left(px(0.))
                    .w(px(142.))
                    .p(px(10.))
                    .rounded(RADIUS.card)
                    .bg(palette.paper_stack())
                    .border_1()
                    .border_color(palette.paper_border())
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(muted)
                                    .truncate()
                                    .child(current_time),
                            )
                            .child(
                                div()
                                    .px(px(4.))
                                    .py(px(1.))
                                    .rounded(px(3.))
                                    .bg(rgb(palette.hover))
                                    .text_size(px(8.5))
                                    .text_color(muted)
                                    .child("当前"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(muted)
                            .truncate()
                            .child(doc_title.clone()),
                    )
                    .child(div().mt(px(3.)).flex().flex_col().gap(px(4.)).child(card_line(92.)).child(card_line(68.))),
            )
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .right(px(0.))
                    .w(px(148.))
                    .p(px(10.))
                    .rounded(RADIUS.card)
                    .bg(palette.paper_surface())
                    .border_1()
                    .border_color(palette.accent_alpha(0.45))
                    .shadow(palette.card_shadow())
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(div().size(px(5.)).rounded_full().bg(dot_color))
                            .child(
                                div()
                                    .text_size(px(9.5))
                                    .text_color(muted)
                                    .truncate()
                                    .child(v.time_label.clone()),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text)
                            .truncate()
                            .child(doc_title.clone()),
                    )
                    .child(div().mt(px(3.)).flex().flex_col().gap(px(4.)).child(card_line(100.)).child(card_line(76.))),
            );

        let sidebar = div()
            .w(px(284.))
            .flex_shrink_0()
            .h_full()
            .rounded_l(px(11.))
            .bg(palette.settings_sidebar_bg())
            .border_r_1()
            .border_color(divider)
            .p(px(20.))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(text)
                            .truncate()
                            .child(format!("恢复 {doc_title}")),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.5))
                            .text_color(muted)
                            .child(format!("恢复至 {}", v.time_label))
                            .child(div().size(px(5.)).rounded_full().bg(dot_color))
                            .child(v.author.label()),
                    ),
            )
            .child(
                div()
                    .mt(px(20.))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(muted)
                            .child("将恢复的内容"),
                    )
                    .child(checklist_item(
                        IconName::FileText,
                        "完整文档正文",
                        "按原始字节精确还原文本、公式、表格与 Frontmatter。".to_owned(),
                    ))
                    .child(checklist_item(
                        IconName::Clock,
                        "当前版本自动保留",
                        "恢复前的当前稿会自动写入历史记录，随时可再次回退。".to_owned(),
                    ))
                    .child(checklist_item(
                        IconName::Code,
                        "与当前稿的净变化",
                        stats_summary,
                    )),
            )
            .when_some(blocked_reason, |col, reason| {
                let (bg, border, fg) = palette.warning_badge();
                col.child(
                    div()
                        .mt(px(14.))
                        .px(px(10.))
                        .py(px(8.))
                        .rounded(RADIUS.control)
                        .bg(bg)
                        .border_1()
                        .border_color(border)
                        .flex()
                        .items_start()
                        .gap(px(8.))
                        .text_size(px(11.5))
                        .text_color(fg)
                        .child(
                            div()
                                .mt(px(1.))
                                .flex_shrink_0()
                                .child(ui::icon(IconName::ShieldAlert).size(px(14.))),
                        )
                        .child(reason),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(version_cards)
                    .child(if blocked_reason.is_none() {
                        ui::button_primary("history-modal-confirm", "恢复此版本")
                            .w_full()
                            .min_h(px(34.))
                            .text_size(px(13.))
                            .on_click(cx.listener(|app, _, window, cx| {
                                if let Err(error) = app.restore_version(None, window, cx) {
                                    app.report(error, cx);
                                }
                            }))
                            .into_any_element()
                    } else {
                        div()
                            .w_full()
                            .h(px(34.))
                            .rounded(RADIUS.control)
                            .bg(rgb(palette.accent).opacity(0.35))
                            .text_color(rgb(palette.on_accent).opacity(0.85))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(13.))
                            .child("恢复此版本")
                            .into_any_element()
                    })
                    .child(
                        div()
                            .text_size(px(11.))
                            .line_height(relative(1.45))
                            .text_color(muted)
                            .text_center()
                            .child("此操作不会删除任何其他版本，你可以随时再次恢复。"),
                    ),
            );

        let right_preview: AnyElement = if let Some(editor) = &modal.editor {
            render_wysiwyg_viewport(
                "history-confirm-wysiwyg-scroll",
                editor,
                &modal.scroll,
                settings,
                px(48.),
                true,
                None,
                window,
                cx,
            )
        } else {
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .child(
                    div()
                        .id("history-confirm-plain-scroll")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&modal.scroll)
                        .px(px(28.))
                        .py(px(20.))
                        .text_size(px(settings.editor_font_size as f32))
                        .font_family(settings.editor_font.clone())
                        .child(p.selected_text.clone()),
                )
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(ui::scrollbar_vertical(&modal.scroll)),
                )
                .into_any_element()
        };

        let right_pane = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded_r(px(11.))
            .bg(rgb(palette.surface))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .h(px(HEADER_HEIGHT))
                    .flex_shrink_0()
                    .px(SPACING.inset)
                    .border_b_1()
                    .border_color(divider)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(muted)
                            .child("恢复后完整预览（只读）"),
                    )
                    .child(
                        Button::new("history-modal-close")
                            .ghost()
                            .compact()
                            .size(px(26.))
                            .rounded(RADIUS.chip)
                            .icon(ui::icon(IconName::Close).size(px(14.)))
                            .accessibility_label("关闭恢复预览")
                            .on_click(cx.listener(|app, _, _, cx| app.close_restore_modal(cx))),
                    ),
            )
            .child(right_preview);

        Some(
            div()
                .id("history-restore-backdrop")
                .occlude()
                .absolute()
                .inset_0()
                .bg(backdrop)
                .flex()
                .items_center()
                .justify_center()
                .p(px(24.))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, _, _, cx| {
                        app.close_restore_modal(cx);
                        cx.stop_propagation();
                    }),
                )
                .child(
                    div()
                        .id("history-restore-dialog")
                        .occlude()
                        .w(relative(0.92))
                        .max_w(px(1060.))
                        .h(relative(0.90))
                        .max_h(px(740.))
                        .rounded(px(12.))
                        .bg(palette.elevated_surface())
                        .border_1()
                        .border_color(palette.card_border())
                        .shadow(palette.modal_shadow())
                        .overflow_hidden()
                        .flex()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        .child(sidebar)
                        .child(right_pane),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Author, CompareTarget, TextDiff, build_versions, compute_restore_stats,
        default_compare_for_version, line_changes,
    };

    #[test]
    fn local_history_restores_only_the_chosen_original_lines() {
        let mut current = String::from("改动一\r\n相同\r\n改动二\r\n");
        let old = "旧一\r\n相同\r\n旧二";
        let blocks = line_changes(&TextDiff::from_lines(current.as_str(), old));
        let second = &blocks[1];
        current.replace_range(second.base.clone(), &old[second.target.clone()]);
        assert_eq!(current, "改动一\r\n相同\r\n旧二");
    }

    #[test]
    fn timeline_maps_authors_deduplicates_and_resolves_predecessor_labels() {
        let today = chrono::Local::now().date_naive();
        let now = chrono::Utc::now().timestamp();
        let entries = vec![
            folio_history::Entry {
                id: 3,
                started: now,
                source: "agent".into(),
                before: "h2".into(),
                after: "h3".into(),
                interrupted: false,
            },
            folio_history::Entry {
                id: 2,
                started: now - 300,
                source: "auto".into(),
                before: "h1".into(),
                after: "h2".into(),
                interrupted: false,
            },
            folio_history::Entry {
                id: 1,
                started: now - 600,
                source: "save".into(),
                before: "h0".into(),
                after: "h1".into(),
                interrupted: false,
            },
        ];
        let versions = build_versions(&entries, "h3", false, today);
        assert_eq!(versions.len(), 4);
        assert_eq!(versions[0].author, Author::Agent);
        assert!(versions[0].is_current);
        assert_eq!(versions[0].prev_hash.as_deref(), Some("h2"));
        assert!(versions[0].prev_time_label.is_some());
        assert_eq!(versions[1].author, Author::User);
        assert_eq!(versions[2].author, Author::User);
        assert!(versions[3].is_baseline);
        assert_eq!(versions[3].hash, "h0");
        assert!(versions[3].prev_hash.is_none());
        assert_eq!(
            default_compare_for_version(&versions[3], None),
            CompareTarget::Current
        );
        assert_eq!(
            default_compare_for_version(&versions[0], Some(CompareTarget::Current)),
            CompareTarget::Previous
        );
    }

    #[test]
    fn restore_stats_counts_hunks_and_changed_lines() {
        let stats = compute_restore_stats("a\nb\nc\n", "a\nB\nc\nd\n");
        assert_eq!(stats.hunks, 2);
        assert_eq!(stats.added_lines, 2);
        assert_eq!(stats.removed_lines, 1);
    }
}
