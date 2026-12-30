//! Agent review owns immutable comparisons. Only Workspace can publish a restoration.
use super::*;
use folio_history::{History, Segment};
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
    fn turn_status(&self, segment: &Segment) -> Status {
        if segment.conflict {
            return Status::Blocked("写入交错、路径变化或记录未完成".into());
        }
        let buffer = self.documents.open_buffer(&segment.path);
        if buffer.is_some_and(|b| b.is_dirty() || b.conflict().is_some() || b.is_deleted()) {
            return Status::Blocked("存在草稿或冲突".into());
        }
        let disk = match self.read_workspace_document(&segment.path) {
            Ok(disk) => disk,
            Err(e) if e.kind() == io::ErrorKind::NotFound && segment.before.is_none() => {
                return Status::Restored;
            }
            Err(e) => return Status::Blocked(e.to_string()),
        };
        if buffer.is_some_and(|b| b.saved().revision != disk.revision) {
            return Status::Blocked("编辑器尚未同步".into());
        }
        if segment.before.as_ref() == Some(&disk.revision) {
            Status::Restored
        } else if segment.after == disk.revision {
            Status::Safe
        } else {
            Status::Blocked("有后续修改".into())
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
            let mut db = History::open(&database).map_err(io::Error::other)?;
            let segments = {
                let _guard = folio_history::WRITER.lock().unwrap();
                db.reconcile_turn(session, turn, root)
                    .map_err(io::Error::other)?;
                db.segments(session, turn).map_err(io::Error::other)?
            };
            for segment in segments {
                let read = |hash: &str| {
                    String::from_utf8(db.content(hash).map_err(io::Error::other)?)
                        .map_err(io::Error::other)
                };
                let old = segment
                    .before
                    .as_deref()
                    .map(read)
                    .transpose()?
                    .unwrap_or_default();
                let new = read(&segment.after)?;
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
                    status: self.turn_status(&segment),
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
        let current = History::open(&review.database)
            .and_then(|db| db.segments(&review.session, &review.turn));
        let segments = match current {
            Ok(segments) => segments,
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
                    self.turn_status(&item.segment)
                } else {
                    Status::Blocked("历史或路径已变化，请重新审阅".into())
                };
            }
        }
        for (index, item) in review.items.iter_mut().enumerate() {
            if only.is_some_and(|id| id != index) || item.status != Status::Safe {
                continue;
            }
            let segment = &item.segment;
            item.status = self.turn_status(segment);
            if item.status != Status::Safe {
                continue;
            }
            let result = self.undo_segment(&review.database, segment, window, cx);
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
        let path = &segment.path;
        let project = self
            .projects
            .directory()
            .ok_or_else(|| io::Error::other("项目已切换"))?;
        if storage::history_path(Some(&project.id))? != database {
            return Err(io::Error::other("项目已切换"));
        }
        let Some(hash) = &segment.before else {
            if self
                .delete_paths(vec![path.clone()], None, window, cx)
                .is_empty()
            {
                return Err(io::Error::other("移入回收站失败"));
            }
            return Ok(());
        };
        let original = History::open(database)
            .and_then(|db| db.content(hash))
            .map_err(io::Error::other)?;
        let text = String::from_utf8(original).map_err(io::Error::other)?;
        if self.documents.open.contains_key(path) {
            if !self.save_with_mode(path, SaveMode::Restore(&text), cx)? {
                return Err(io::Error::other("检测到外部修改"));
            }
            let document = &self.documents.open[path];
            if !files::is_markdown(path) {
                document.reload_editors(self.documents.reading_editors.get(path), window, cx);
            }
            self.documents.source_changed(path);
            self.sync_markdown_panes(path, window, cx);
        } else {
            let full = files::project_path(&project.root_path(), path)?;
            let write = files::write_document(
                &full,
                &text,
                &segment.after,
                Some(files::HistoryWrite {
                    database,
                    key: path,
                    source: folio_history::Source::Restore,
                }),
            )?;
            if write.outcome.is_err() {
                return Err(io::Error::other("检测到外部修改"));
            }
            if let Some(warning) = write.warning {
                self.report(warning, cx);
            }
            self.documents.record_local_write(&full);
            if files::is_markdown(path) {
                self.sync_markdown_links_from_text(path, &text, cx);
                self.sync_tags_from_markdown_text(path, &text, cx);
                self.refresh_active_markdown_backlinks(cx);
            }
            self.mark_database_file_dirty(path, cx);
            self.schedule_rag_sync();
        }
        Ok(())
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
