//! Agent review owns immutable comparisons. Only Workspace can publish a restoration.
use super::*;
use folio_history::Segment;
use gpui_kit::component::diff::{Diff, DiffFile, DiffMode, DiffState};
use similar::TextDiff;

#[derive(PartialEq)]
enum Status {
    Safe,
    Restored,
    Blocked(String),
}

struct Item {
    segment: Segment,
    status: Status,
    patch: Vec<DiffFile>,
    counts: String,
}

pub(super) struct Review {
    session: String,
    turn: String,
    database: PathBuf,
    items: Vec<Item>,
    selected: usize,
    diff: Entity<DiffState>,
}

impl Workspace {
    fn turn_status(&self, database: &Path, segment: &Segment) -> Status {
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
                let (mut removed, mut added) = (0, 0);
                for op in lines
                    .ops()
                    .iter()
                    .filter(|op| op.tag() != similar::DiffTag::Equal)
                {
                    removed += op.old_range().len();
                    added += op.new_range().len();
                }
                let counts = format!("+{added}  −{removed}");
                let patch = if old == new {
                    Vec::new()
                } else {
                    DiffFile::parse(
                        &lines
                            .unified_diff()
                            .header("a/before", "b/after")
                            .to_string(),
                    )
                    .map_err(io::Error::other)?
                };
                items.push(Item {
                    status: self.turn_status(&database, &segment),
                    segment,
                    patch,
                    counts,
                });
            }
        }
        let Some(first) = items.first() else {
            self.report("本轮没有记录到生效的文本修改", cx);
            return Ok(());
        };
        let diff =
            cx.new(|cx| DiffState::new(first.patch.clone(), cx).with_mode(DiffMode::Unified));
        self.documents.history = None;
        self.documents.review = Some(Review {
            session: session.to_owned(),
            turn: turn.to_owned(),
            database,
            items,
            selected: 0,
            diff,
        });
        cx.notify();
        Ok(())
    }

    fn undo_turn(&mut self, only: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let mut review = self.documents.review.take().unwrap();
        let current = folio_history::with_history_if_exists(&review.database, |db| {
            db.segments(&review.session, &review.turn)
        });
        let segments = match current {
            Ok(Some(segments)) => segments,
            Ok(None) => Vec::new(),
            Err(error) => {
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
                    Status::Blocked("历史或路径已变化，请重新审阅".into())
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
        self.documents.review = Some(review);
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
    pub(super) fn render(&self, cx: &mut Context<Workspace>) -> AnyElement {
        let palette = crate::theme::palette();
        let count = self
            .items
            .iter()
            .filter(|i| i.status == Status::Safe)
            .count();
        let conflicts = self
            .items
            .iter()
            .any(|i| matches!(i.status, Status::Blocked(_)));
        div()
            .flex()
            .flex_col()
            .h_full()
            .w(relative(0.52))
            .min_w_0()
            .p(px(12.))
            .gap(px(8.))
            .bg(rgb(palette.surface))
            .border_l_1()
            .border_color(palette.card_border())
            .text_size(px(13.))
            .text_color(rgb(palette.text))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("本轮修改")
                    .child(
                        button("turn-close", "关闭").on_click(cx.listener(|app, _, _, cx| {
                            app.documents.review = None;
                            cx.notify();
                        })),
                    ),
            )
            .child(
                div()
                    .id("turn-files")
                    .max_h(px(210.))
                    .overflow_y_scroll()
                    .children(self.items.iter().enumerate().map(|(i, item)| {
                        let status = match &item.status {
                            Status::Safe if item.segment.before.is_none() => "新建 · 可移入回收站",
                            Status::Safe => "可撤销",
                            Status::Restored => "已恢复",
                            Status::Blocked(reason) => reason.as_str(),
                        };
                        div()
                            .id(("turn-file", i))
                            .p(px(6.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .when(i == self.selected, |row| row.bg(rgb(palette.hover)))
                            .hover(|s| s.bg(rgb(palette.hover)))
                            .child(item.segment.path.clone())
                            .child(
                                div()
                                    .text_color(rgb(palette.muted))
                                    .child(format!("{}    {status}", item.counts)),
                            )
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let review = app.documents.review.as_mut().unwrap();
                                review.selected = i;
                                review.diff.update(cx, |state, cx| {
                                    state.set_files(review.items[i].patch.clone(), cx)
                                });
                                cx.notify();
                            }))
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(Diff::new(&self.diff).soft_wrap(true).header_visible(false)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .when(self.items[self.selected].status == Status::Safe, |row| {
                        row.child(button("turn-one", "撤销此文件").on_click(cx.listener(
                            |app, _, window, cx| {
                                let i = app.documents.review.as_ref().unwrap().selected;
                                app.undo_turn(Some(i), window, cx);
                            },
                        )))
                    })
                    .when(count > 0, |row| {
                        row.child(
                            button(
                                "turn-all",
                                if conflicts {
                                    format!("仅撤销安全项 ({count})")
                                } else {
                                    format!("撤销整轮 ({count})")
                                },
                            )
                            .on_click(
                                cx.listener(|app, _, window, cx| app.undo_turn(None, window, cx)),
                            ),
                        )
                    }),
            )
            .into_any_element()
    }
}
