//! Agent review owns immutable comparisons. Only Workspace can publish a restoration.
use super::*;
use crate::ui::{self, FolioTooltipExt as _, RADIUS, SPACING};
use folio_history::Segment;
use gpui::{MouseButton, ScrollHandle};
use gpui_kit::{
    assets::IconName,
    component::diff::{Diff, DiffFile, DiffMode, DiffState},
};
use similar::TextDiff;

#[derive(PartialEq)]
enum Status {
    Safe,
    Restored,
    Blocked(String),
}

struct Item {
    segment: Segment,
    dir_prefix: String,
    file_name: String,
    status: Status,
    patch: Vec<DiffFile>,
    added: usize,
    removed: usize,
    diff_lines: usize,
    hunks: usize,
    expanded: bool,
    diff: Option<Entity<DiffState>>,
}

pub(super) struct Review {
    root: PathBuf,
    session: String,
    turn: String,
    database: PathBuf,
    items: Vec<Item>,
    scroll: ScrollHandle,
}

fn split_dir_and_name(path: &str) -> (String, String) {
    let normalized = path.replace('\\', "/");
    match normalized.rfind('/') {
        Some(idx) => (
            normalized[..=idx].to_owned(),
            normalized[idx + 1..].to_owned(),
        ),
        None => (String::new(), normalized),
    }
}

fn count_patch_rows(unified: &str) -> (usize, usize) {
    let mut lines = 0usize;
    let mut hunks = 0usize;
    for line in unified.lines().skip(2) {
        if line.starts_with("@@") {
            hunks += 1;
        } else {
            lines += 1;
        }
    }
    (lines, hunks)
}

impl Workspace {
    fn turn_status(&self, database: &Path, segment: &Segment) -> Status {
        if segment.creation_trashed() {
            return Status::Restored;
        }
        if segment.conflict {
            return Status::Blocked("写入交错、路径变化或记录未完成".into());
        }
        match self.preflight_restore(
            &segment.path,
            database,
            segment.before.as_deref(),
            restore::RestoreGuard::StrictDisk {
                expected_disk_revision: &segment.after,
            },
        ) {
            restore::RestorePreflight::Ready { .. } => Status::Safe,
            restore::RestorePreflight::AlreadyMatches => Status::Restored,
            restore::RestorePreflight::Blocked(reason) => Status::Blocked(reason.short_status()),
        }
    }

    pub(in crate::workspace) fn review_turn(
        &mut self,
        root: &Path,
        session: &str,
        turn: &str,
        focus_path: Option<&str>,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let project = self
            .projects
            .directory()
            .ok_or_else(|| io::Error::other("请先打开所属项目"))?;
        if dunce::canonicalize(project.root_path())? != dunce::canonicalize(root)? {
            return Err(io::Error::other("请切回对话所属项目"));
        }
        let database = storage::history_path(Some(&project.id))?;
        self.documents.review = None;
        let mut items = Vec::new();
        if database.try_exists()? {
            let (segments, diffs) = {
                let _guard = folio_history::lock_writer(&database)?;
                folio_history::with_history_if_exists(&database, |db| {
                    db.reconcile_turn(session, turn, root)?;
                    let segments = db.segments(session, turn)?;
                    let mut diffs = Vec::with_capacity(segments.len());
                    for segment in &segments {
                        let old = segment
                            .before
                            .as_deref()
                            .map(|h| db.content_text(h))
                            .transpose()?
                            .unwrap_or_default();
                        let new = db.content_text(&segment.after)?;
                        diffs.push((old, new));
                    }
                    Ok((segments, diffs))
                })
                .map_err(io::Error::other)?
                .unwrap_or_default()
            };
            for (segment, (old, new)) in segments.into_iter().zip(diffs) {
                let lines = TextDiff::configure()
                    .timeout(Duration::from_millis(150))
                    .diff_lines(&old, &new);
                let (mut removed, mut added) = (0usize, 0usize);
                for op in lines
                    .ops()
                    .iter()
                    .filter(|op| op.tag() != similar::DiffTag::Equal)
                {
                    removed += op.old_range().len();
                    added += op.new_range().len();
                }
                let (patch, diff_lines, hunks) = if old == new {
                    (Vec::new(), 0, 0)
                } else {
                    let unified = lines
                        .unified_diff()
                        .header("a/before", "b/after")
                        .to_string();
                    let (diff_lines, hunks) = count_patch_rows(&unified);
                    let patch = DiffFile::parse(&unified).map_err(io::Error::other)?;
                    (patch, diff_lines, hunks)
                };
                let (dir_prefix, file_name) = split_dir_and_name(segment.display_path());
                items.push(Item {
                    status: self.turn_status(&database, &segment),
                    segment,
                    dir_prefix,
                    file_name,
                    patch,
                    added,
                    removed,
                    diff_lines,
                    hunks,
                    expanded: false,
                    diff: None,
                });
            }
        }
        if items.is_empty() {
            self.report("本轮没有记录到生效的文本修改", cx);
            return Ok(());
        }
        let initial_expand = focus_path
            .and_then(|target| items.iter().position(|item| item.segment.display_path() == target))
            .or_else(|| {
                items
                    .iter()
                    .position(|item| matches!(item.status, Status::Blocked(_)))
            })
            .unwrap_or(0);
        items[initial_expand].expanded = true;
        let patch = items[initial_expand].patch.clone();
        items[initial_expand].diff =
            Some(cx.new(|cx| DiffState::new(patch, cx).with_mode(DiffMode::Unified)));

        self.documents.history = None;
        self.documents.review = Some(Review {
            root: root.to_path_buf(),
            session: session.to_owned(),
            turn: turn.to_owned(),
            database,
            items,
            scroll: ScrollHandle::new(),
        });
        cx.notify();
        Ok(())
    }

    pub(in crate::workspace) fn request_undo_turn(
        &mut self,
        root: &Path,
        session: &str,
        turn: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let project = self
            .projects
            .directory()
            .ok_or_else(|| io::Error::other("请先打开所属项目"))?;
        if dunce::canonicalize(project.root_path())? != dunce::canonicalize(root)? {
            return Err(io::Error::other("请切回对话所属项目"));
        }
        let database = storage::history_path(Some(&project.id))?;
        if !database.try_exists()? {
            self.report("本轮没有可撤销的文本修改", cx);
            self.ai
                .update(cx, |ai, cx| ai.refresh_turn_changes(session, turn, cx));
            return Ok(());
        }
        let segments = {
            let _guard = folio_history::lock_writer(&database)?;
            folio_history::with_history_if_exists(&database, |db| {
                db.reconcile_turn(session, turn, root)?;
                db.segments(session, turn)
            })
            .map_err(io::Error::other)?
            .unwrap_or_default()
        };
        if segments.is_empty() {
            self.report("本轮没有可撤销的文本修改", cx);
            self.ai
                .update(cx, |ai, cx| ai.refresh_turn_changes(session, turn, cx));
            return Ok(());
        }
        let statuses: Vec<Status> = segments
            .iter()
            .map(|segment| self.turn_status(&database, segment))
            .collect();
        if statuses
            .iter()
            .any(|status| matches!(status, Status::Blocked(_)))
        {
            return self.review_turn(root, session, turn, None, cx);
        }
        let safe_segments: Vec<Segment> = segments
            .into_iter()
            .zip(&statuses)
            .filter_map(|(segment, status)| (*status == Status::Safe).then_some(segment))
            .collect();
        if safe_segments.is_empty() {
            self.report("本轮修改已经撤销", cx);
            self.ai
                .update(cx, |ai, cx| ai.refresh_turn_changes(session, turn, cx));
            return Ok(());
        }
        let mut preview_lines: Vec<String> = safe_segments
            .iter()
            .take(5)
            .map(|seg| format!("• {}", seg.path))
            .collect();
        if safe_segments.len() > 5 {
            preview_lines.push(format!("… 共 {} 个文件", safe_segments.len()));
        }
        let description = format!(
            "将撤销以下 {} 个文件的修改：\n{}",
            safe_segments.len(),
            preview_lines.join("\n")
        );
        let root_owned = root.to_path_buf();
        let session_owned = session.to_owned();
        let turn_owned = turn.to_owned();
        self.ask(
            Dialog::UndoTurn,
            "撤销本轮修改？".into(),
            description,
            DialogButtons::Confirm("撤销".into()),
            cx,
            move |app, window, cx| {
                if let Err(error) =
                    app.confirm_undo_turn(&root_owned, &session_owned, &turn_owned, &safe_segments, window, cx)
                {
                    app.report(error, cx);
                }
            },
        );
        Ok(())
    }

    fn confirm_undo_turn(
        &mut self,
        root: &Path,
        session: &str,
        turn: &str,
        approved: &[Segment],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let Some(answer) = self.ask(
            Dialog::UndoTurn,
            String::new(),
            String::new(),
            DialogButtons::Confirm(String::new()),
            cx,
            |_, _, _| {},
        ) else {
            return Ok(());
        };
        if answer != rfd::MessageDialogResult::Ok {
            return Ok(());
        }
        let project = self
            .projects
            .directory()
            .ok_or_else(|| io::Error::other("请先打开所属项目"))?;
        if dunce::canonicalize(project.root_path())? != dunce::canonicalize(root)? {
            return Err(io::Error::other("请切回对话所属项目"));
        }
        let database = storage::history_path(Some(&project.id))?;
        let segments = {
            let _guard = folio_history::lock_writer(&database)?;
            if folio_history::Activity::turn(&database, session, turn).active()? {
                return Err(io::Error::other("本轮仍在执行，请稍后撤销"));
            }
            folio_history::with_history_if_exists(&database, |db| {
                db.reconcile_turn(session, turn, root)?;
                db.segments(session, turn)
            })
            .map_err(io::Error::other)?
            .unwrap_or_default()
        };
        let statuses: Vec<Status> = segments
            .iter()
            .map(|segment| self.turn_status(&database, segment))
            .collect();
        if segments.iter().zip(&statuses).any(|(segment, status)| match status {
            Status::Blocked(_) => true,
            Status::Safe => !approved.contains(segment),
            Status::Restored => false,
        }) || approved.iter().any(|segment| !segments.contains(segment)) {
            self.report("部分文件状态已变化，请在审阅抽屉中确认", cx);
            return self.review_turn(root, session, turn, None, cx);
        }
        let mut undone = 0usize;
        let mut failures = Vec::new();
        for (segment, status) in segments.iter().zip(statuses) {
            if status != Status::Safe {
                continue;
            }
            match self.undo_segment(&database, segment, window, cx) {
                Ok(()) => undone += 1,
                Err(error) => failures.push(format!("{}：{error}", segment.path)),
            }
        }
        self.ai
            .update(cx, |ai, cx| ai.refresh_turn_changes(session, turn, cx));
        if !failures.is_empty() {
            self.report(format!("部分文件未能撤销：{}", failures.join("，")), cx);
            return self.review_turn(root, session, turn, None, cx);
        }
        if self
            .documents
            .review
            .as_ref()
            .is_some_and(|r| r.session == session && r.turn == turn)
        {
            self.documents.review = None;
        }
        if undone > 0 {
            self.report(format!("已撤销 {undone} 个文件的修改"), cx);
        } else {
            self.report("本轮修改已经撤销", cx);
        }
        cx.notify();
        Ok(())
    }

    fn undo_turn(&mut self, only: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let mut review = self.documents.review.take().unwrap();
        let current = (|| -> io::Result<_> {
            let _guard = folio_history::lock_writer(&review.database)?;
            if folio_history::Activity::turn(&review.database, &review.session, &review.turn).active()? {
                return Err(io::Error::other("本轮仍在执行，请稍后撤销"));
            }
            folio_history::with_history_if_exists(&review.database, |db| {
                db.reconcile_turn(&review.session, &review.turn, &review.root)?;
                db.segments(&review.session, &review.turn)
            }).map_err(io::Error::other)
        })();
        let segments = match current {
            Ok(Some(segments)) => segments,
            Ok(None) => Vec::new(),
            Err(error) => {
                self.documents.review = Some(review);
                self.report(error, cx);
                return;
            }
        };
        for item in &mut review.items {
            if item.status == Status::Safe {
                item.status = if segments.iter().any(|s| {
                    !s.conflict
                        && s.path == item.segment.path
                        && s.before == item.segment.before
                        && s.after == item.segment.after
                }) {
                    self.turn_status(&review.database, &item.segment)
                } else {
                    Status::Blocked("历史或路径已变化".into())
                };
            }
        }
        for (index, item) in review.items.iter_mut().enumerate() {
            if only.is_some_and(|id| id != index) || item.status != Status::Safe {
                continue;
            }
            let result = self.undo_segment(&review.database, &item.segment, window, cx);
            item.status = match result {
                Ok(()) => Status::Restored,
                Err(e) => Status::Blocked(e.to_string()),
            };
        }
        let (review_session, review_turn) = (review.session.clone(), review.turn.clone());
        self.documents.review = Some(review);
        self.ai.update(cx, |ai, cx| {
            ai.refresh_turn_changes(&review_session, &review_turn, cx)
        });
        cx.notify();
    }

    fn undo_segment(
        &mut self,
        database: &Path,
        segment: &Segment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let target = match &segment.before {
            None => restore::RestoreTarget::TrashCreated,
            Some(hash) => {
                let text = folio_history::with_history_if_exists(database, |db| {
                    db.content_text(hash)
                })
                .map_err(io::Error::other)?
                .ok_or_else(|| io::Error::other("历史数据库不存在"))?;
                restore::RestoreTarget::Content(text)
            }
        };
        match self.apply_restore(
            restore::RestoreRequest {
                path: &segment.path,
                database,
                target,
                guard: restore::RestoreGuard::StrictDisk {
                    expected_disk_revision: &segment.after,
                },
            },
            window,
            cx,
        )? {
            restore::RestoreOutcome::Restored | restore::RestoreOutcome::AlreadyMatches => Ok(()),
            restore::RestoreOutcome::Blocked(reason) => Err(io::Error::other(reason.message())),
        }
    }
}

impl Review {
    pub(super) fn render(&self, window: &mut Window, cx: &mut Context<Workspace>) -> AnyElement {
        let palette = crate::theme::palette();
        let theme = gpui_kit::component::theme::Theme::global(cx);
        let rem = window.rem_size();
        let mono_font_size = rem * (f32::from(theme.mono_font_size) / 16.);
        let diff_line_height = mono_font_size * 1.6;
        let max_diff_h = px(420.);

        let safe_count = self
            .items
            .iter()
            .filter(|i| i.status == Status::Safe)
            .count();
        let has_conflicts = self
            .items
            .iter()
            .any(|i| matches!(i.status, Status::Blocked(_)));
        let any_expanded = self.items.iter().any(|i| i.expanded);
        let border = palette.card_border();
        let row_hover = rgb(palette.hover);
        let add_fg = crate::theme::color(if palette.is_dark() { 0x4ade80 } else { 0x16a34a });
        let safe_dot = crate::theme::color(if palette.is_dark() { 0x4ade80 } else { 0x22c55e });
        let del_fg = rgb(palette.danger);
        let conflict_tint = gpui::Hsla::from(rgb(palette.danger)).alpha(if palette.is_dark() {
            0.14
        } else {
            0.08
        });

        div()
            .flex()
            .flex_col()
            .h_full()
            .w(relative(0.52))
            .min_w(px(340.))
            .bg(rgb(palette.surface))
            .border_l_1()
            .border_color(border)
            .text_size(px(13.))
            .text_color(rgb(palette.text))
            .child(
                // Compact top bar with icon-only actions
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(SPACING.inset)
                    .py(SPACING.stack_tight)
                    .border_b_1()
                    .border_color(border)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .child(
                                ui::icon(IconName::FileDiff)
                                    .size(px(15.))
                                    .text_color(rgb(palette.muted)),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("本轮修改 · {}", self.items.len())),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(SPACING.inline_tight)
                            .when(self.items.len() > 1, |row| {
                                let tip = if any_expanded { "全部收起" } else { "全部展开" };
                                row.child(
                                    div()
                                        .id("turn-toggle-all")
                                        .w(px(26.))
                                        .h(px(26.))
                                        .rounded(RADIUS.control)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(rgb(palette.muted))
                                        .hover(move |s| s.bg(row_hover).text_color(rgb(palette.text)))
                                        .folio_tooltip("turn-review", tip)
                                        .child(ui::icon(IconName::ChevronsDownUp).size(px(14.)))
                                        .on_click(cx.listener(|app, _, _, cx| {
                                            let Some(review) = app.documents.review.as_mut() else {
                                                return;
                                            };
                                            let collapse = review.items.iter().any(|i| i.expanded);
                                            for item in &mut review.items {
                                                item.expanded = !collapse;
                                                if item.expanded && item.diff.is_none() {
                                                    let patch = item.patch.clone();
                                                    item.diff = Some(cx.new(|cx| {
                                                        DiffState::new(patch, cx)
                                                            .with_mode(DiffMode::Unified)
                                                    }));
                                                }
                                            }
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(safe_count > 0, |row| {
                                let tip = if has_conflicts {
                                    format!("仅撤销安全项 ({safe_count})")
                                } else {
                                    format!("撤销全部 ({safe_count})")
                                };
                                row.child(
                                    div()
                                        .id("turn-undo-all")
                                        .w(px(26.))
                                        .h(px(26.))
                                        .rounded(RADIUS.control)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(rgb(palette.muted))
                                        .hover(move |s| s.bg(row_hover).text_color(rgb(palette.text)))
                                        .folio_tooltip("turn-review", tip)
                                        .child(ui::icon(IconName::RotateCcw).size(px(14.)))
                                        .on_click(cx.listener(|app, _, window, cx| {
                                            app.undo_turn(None, window, cx);
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .id("turn-close")
                                    .w(px(26.))
                                    .h(px(26.))
                                    .rounded(RADIUS.control)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_color(rgb(palette.muted))
                                    .hover(move |s| s.bg(row_hover).text_color(rgb(palette.text)))
                                    .folio_tooltip("turn-review", "关闭")
                                    .child(ui::icon(IconName::Close).size(px(14.)))
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.documents.review = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                // Scrollable per-file accordion list
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        div()
                            .id("turn-review-list")
                            .h_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .children(self.items.iter().enumerate().map(|(i, item)| {
                                let open_target = self.root.join(&item.segment.path);
                                let can_open = open_target.is_file();
                                let is_safe = item.status == Status::Safe;
                                let blocked_reason = match &item.status {
                                    Status::Blocked(reason) => Some(reason.clone()),
                                    _ => None,
                                };
                                let status_dot = match &item.status {
                                    Status::Safe => div()
                                        .id(("turn-status", i))
                                        .w(px(16.))
                                        .h(px(16.))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .folio_tooltip("turn-review", "可安全撤销")
                                        .child(
                                            div()
                                                .w(px(7.))
                                                .h(px(7.))
                                                .rounded_full()
                                                .bg(safe_dot),
                                        )
                                        .into_any_element(),
                                    Status::Blocked(reason) => div()
                                        .id(("turn-status", i))
                                        .w(px(16.))
                                        .h(px(16.))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .folio_tooltip("turn-review", reason.clone())
                                        .child(
                                            div()
                                                .w(px(7.))
                                                .h(px(7.))
                                                .rounded_full()
                                                .bg(del_fg),
                                        )
                                        .into_any_element(),
                                    Status::Restored => div()
                                        .id(("turn-status", i))
                                        .w(px(16.))
                                        .h(px(16.))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(rgb(palette.muted))
                                        .folio_tooltip("turn-review", "已撤销")
                                        .child(ui::icon(IconName::Check).size(px(12.)))
                                        .into_any_element(),
                                };
                                let chevron = if item.expanded {
                                    IconName::ChevronDown
                                } else {
                                    IconName::ChevronRight
                                };
                                let raw_height = diff_line_height * (item.diff_lines.max(1) as f32)
                                    + rem * 0.35 * (item.hunks as f32)
                                    + px(10.);
                                let clamped_height = raw_height.clamp(px(44.), max_diff_h);
                                let diff_scrollable = raw_height > max_diff_h;

                                div()
                                    .flex()
                                    .flex_col()
                                    .border_b_1()
                                    .border_color(border)
                                    .child(
                                        // Accordion file header row
                                        div()
                                            .id(("turn-file", i))
                                            .px(SPACING.inset)
                                            .py(px(10.))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(SPACING.inline)
                                            .cursor_pointer()
                                            .hover(move |s| s.bg(row_hover))
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                let Some(review) = app.documents.review.as_mut()
                                                else {
                                                    return;
                                                };
                                                let Some(item) = review.items.get_mut(i) else {
                                                    return;
                                                };
                                                item.expanded = !item.expanded;
                                                if item.expanded && item.diff.is_none() {
                                                    let patch = item.patch.clone();
                                                    item.diff = Some(cx.new(|cx| {
                                                        DiffState::new(patch, cx)
                                                            .with_mode(DiffMode::Unified)
                                                    }));
                                                }
                                                cx.notify();
                                            }))
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .flex_1()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .overflow_hidden()
                                                    .child(status_dot)
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .flex()
                                                            .items_baseline()
                                                            .overflow_hidden()
                                                            .whitespace_nowrap()
                                                            .when(
                                                                !item.dir_prefix.is_empty(),
                                                                |row| {
                                                                    row.child(
                                                                        div()
                                                                            .min_w_0()
                                                                            .overflow_hidden()
                                                                            .text_ellipsis()
                                                                            .text_color(rgb(
                                                                                palette.muted,
                                                                            ))
                                                                            .child(
                                                                                item.dir_prefix
                                                                                    .clone(),
                                                                            ),
                                                                    )
                                                                },
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex_shrink_0()
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(rgb(palette.text))
                                                                    .child(item.file_name.clone()),
                                                            ),
                                                    )
                                                    .child(
                                                        ui::icon(chevron)
                                                            .size(px(13.))
                                                            .flex_shrink_0()
                                                            .text_color(rgb(palette.muted)),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.))
                                                    .flex_shrink_0()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(5.))
                                                            .text_size(px(12.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .when(
                                                                item.added > 0
                                                                    || item.removed == 0,
                                                                |row| {
                                                                    row.child(
                                                                        div()
                                                                            .text_color(add_fg)
                                                                            .child(format!(
                                                                                "+{}",
                                                                                item.added
                                                                            )),
                                                                    )
                                                                },
                                                            )
                                                            .when(item.removed > 0, |row| {
                                                                row.child(
                                                                    div()
                                                                        .text_color(del_fg)
                                                                        .child(format!(
                                                                            "-{}",
                                                                            item.removed
                                                                        )),
                                                                )
                                                            }),
                                                    )
                                                    .when(can_open, |row| {
                                                        row.child(
                                                            div()
                                                                .id(("turn-open-file", i))
                                                                .w(px(24.))
                                                                .h(px(24.))
                                                                .rounded(RADIUS.control)
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .cursor_pointer()
                                                                .text_color(rgb(palette.muted))
                                                                .hover(move |s| {
                                                                    s.bg(row_hover).text_color(rgb(
                                                                        palette.text,
                                                                    ))
                                                                })
                                                                .folio_tooltip(
                                                                    "turn-review",
                                                                    "打开文件",
                                                                )
                                                                .child(
                                                                    ui::icon(
                                                                        IconName::ExternalLink,
                                                                    )
                                                                    .size(px(13.)),
                                                                )
                                                                .on_mouse_down(
                                                                    MouseButton::Left,
                                                                    |_, _, cx| {
                                                                        cx.stop_propagation()
                                                                    },
                                                                )
                                                                .on_click(cx.listener(
                                                                    move |app, _, window, cx| {
                                                                        cx.stop_propagation();
                                                                        app.open_path_from_ai(
                                                                            &open_target,
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                        )
                                                    })
                                                    .when(is_safe, |row| {
                                                        row.child(
                                                            div()
                                                                .id(("turn-undo-one", i))
                                                                .w(px(24.))
                                                                .h(px(24.))
                                                                .rounded(RADIUS.control)
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .cursor_pointer()
                                                                .text_color(rgb(palette.muted))
                                                                .hover(move |s| {
                                                                    s.bg(row_hover).text_color(rgb(
                                                                        palette.text,
                                                                    ))
                                                                })
                                                                .folio_tooltip(
                                                                    "turn-review",
                                                                    "撤销此文件",
                                                                )
                                                                .child(
                                                                    ui::icon(IconName::RotateCcw)
                                                                        .size(px(13.)),
                                                                )
                                                                .on_mouse_down(
                                                                    MouseButton::Left,
                                                                    |_, _, cx| {
                                                                        cx.stop_propagation()
                                                                    },
                                                                )
                                                                .on_click(cx.listener(
                                                                    move |app, _, window, cx| {
                                                                        cx.stop_propagation();
                                                                        app.undo_turn(
                                                                            Some(i),
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    },
                                                                )),
                                                        )
                                                    }),
                                            ),
                                    )
                                    .when(item.expanded, |section| {
                                        section
                                            .when_some(blocked_reason, |s, reason| {
                                                s.child(
                                                    div()
                                                        .mx(SPACING.inset)
                                                        .mb(SPACING.inline_tight)
                                                        .px(SPACING.inline)
                                                        .py(px(5.))
                                                        .rounded(RADIUS.control)
                                                        .bg(conflict_tint)
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(6.))
                                                        .text_size(px(12.))
                                                        .text_color(del_fg)
                                                        .child(
                                                            div()
                                                                .w(px(6.))
                                                                .h(px(6.))
                                                                .rounded_full()
                                                                .bg(del_fg),
                                                        )
                                                        .child(reason),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .px(SPACING.inset)
                                                    .pb(SPACING.inset_compact)
                                                    .child(
                                                        div()
                                                            .min_w_0()
                                                            .rounded(RADIUS.control)
                                                            .border_1()
                                                            .border_color(border)
                                                            .overflow_hidden()
                                                            .when(diff_scrollable, |el| {
                                                                el.on_scroll(|_, _, cx| {
                                                                    cx.stop_propagation()
                                                                })
                                                            })
                                                            .child(if let Some(diff) = &item.diff {
                                                                if item.patch.is_empty() {
                                                                    div()
                                                                        .px(SPACING.inset_compact)
                                                                        .py(SPACING.stack_tight)
                                                                        .text_size(px(12.))
                                                                        .text_color(rgb(
                                                                            palette.muted,
                                                                        ))
                                                                        .child("空文件")
                                                                        .into_any_element()
                                                                } else {
                                                                    Diff::new(diff)
                                                                        .soft_wrap(true)
                                                                        .header_visible(false)
                                                                        .h(clamped_height)
                                                                        .into_any_element()
                                                                }
                                                            } else {
                                                                div().into_any_element()
                                                            }),
                                                    ),
                                            )
                                    })
                            })),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(crate::ui::scrollbar_vertical(&self.scroll)),
                    ),
            )
            .into_any_element()
    }
}
