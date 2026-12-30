//! Read-only versions and replacements against the exact draft compared by the user.
use super::*;
use gpui_kit::{
    base::text::TextView,
    component::diff::{Diff, DiffFile, DiffMode, DiffState},
};
use similar::{DiffTag, TextDiff};
use std::ops::Range;

struct Version {
    label: String,
    hash: String,
}

struct Change {
    label: String,
    current: Range<usize>,
    historical: Range<usize>,
}

struct Preview {
    markdown: Option<(SharedString, gpui_kit::base::text::MarkdownExtensions)>,
    selected: usize,
    original: SharedString,
    compared: String,
    diff: Option<Entity<DiffState>>,
    changes: Vec<Change>,
    show_diff: bool,
}

pub(super) struct Drawer {
    pub(super) path: String,
    database: PathBuf,
    versions: Vec<Version>,
    preview: Option<Preview>,
}

fn changes(diff: &TextDiff<'_, '_, '_, str>) -> Vec<Change> {
    let offsets = |lines: &[&str]| {
        let mut offsets = vec![0];
        for line in lines {
            offsets.push(offsets.last().unwrap() + line.len());
        }
        offsets
    };
    let current = offsets(diff.old_slices());
    let historical = offsets(diff.new_slices());
    diff.ops()
        .iter()
        .filter(|op| op.tag() != DiffTag::Equal)
        .map(|op| {
            let old = op.old_range();
            let new = op.new_range();
            Change {
                label: format!("第 {} 行  −{}  +{}", old.start + 1, old.len(), new.len()),
                current: current[old.start]..current[old.end],
                historical: historical[new.start]..historical[new.end],
            }
        })
        .collect()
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
            .and_then(|_| self.load_history(&file.path, cx))
        {
            self.report(error, cx);
        }
    }

    fn load_history(&mut self, path: &str, cx: &mut Context<Self>) -> io::Result<()> {
        self.documents.review = None;
        let database = storage::history_path(self.projects.directory().map(|p| p.id.as_str()))?;
        let mut versions = Vec::new();
        if database.try_exists()? {
            let _guard = folio_history::WRITER.lock().unwrap();
            let disk = self.read_workspace_document(path)?;
            let mut db = folio_history::History::open(&database).map_err(io::Error::other)?;
            db.reconcile(path, &disk.revision)
                .map_err(io::Error::other)?;
            let mut last_before = None;
            for entry in db.entries(path).map_err(io::Error::other)? {
                let source = match entry.source.as_str() {
                    "agent" => "Agent 修改",
                    "auto" => "自动保存",
                    "save" => "保存",
                    "external" => "外部修改",
                    "restore" => "恢复",
                    _ => "其他修改",
                };
                let time = chrono::DateTime::from_timestamp(entry.started, 0)
                    .unwrap()
                    .with_timezone(&chrono::Local);
                let label = format!("{}   {}", time.format("%Y-%m-%d %H:%M:%S"), source);
                if !entry.interrupted && last_before.as_ref() != Some(&entry.after) {
                    versions.push(Version {
                        label: label.clone(),
                        hash: entry.after,
                    });
                }
                last_before = Some(entry.before.clone());
                let suffix = if entry.interrupted {
                    "中断前"
                } else {
                    "前"
                };
                versions.push(Version {
                    label: format!("{label}{suffix}"),
                    hash: entry.before,
                });
            }
        }
        let initial = versions
            .iter()
            .position(|v| v.hash != self.documents.open[path].buffer.saved().revision)
            .or_else(|| (!versions.is_empty()).then_some(0));
        self.documents.history = Some(Drawer {
            path: path.to_owned(),
            database,
            versions,
            preview: None,
        });
        if let Some(index) = initial {
            self.select_version(index, cx)?;
        }
        cx.notify();
        Ok(())
    }

    fn select_version(&mut self, index: usize, cx: &mut Context<Self>) -> io::Result<()> {
        let drawer = self.documents.history.as_mut().unwrap();
        let bytes = folio_history::History::open(&drawer.database)
            .and_then(|db| db.content(&drawer.versions[index].hash))
            .map_err(io::Error::other)?;
        let original = String::from_utf8(bytes).map_err(io::Error::other)?;
        let compared = self.documents.open[&drawer.path].buffer.text().to_owned();
        let lines = TextDiff::configure()
            .timeout(Duration::from_millis(150))
            .diff_lines(&compared, &original);
        let changes = changes(&lines);
        let diff = if changes.is_empty() {
            None
        } else {
            let patch = lines
                .unified_diff()
                .header("a/current", "b/history")
                .to_string();
            let files = DiffFile::parse(&patch).map_err(io::Error::other)?;
            Some(cx.new(|cx| DiffState::new(files, cx).with_mode(DiffMode::Unified)))
        };
        drawer.preview = Some(Preview {
            markdown: files::is_markdown(&drawer.path).then(|| {
                (
                    markdown_editor::normalize_math(&original).into(),
                    crate::markdown::extensions::markdown_extensions(
                        &self.math,
                        crate::math::MathDisplaySize::Markdown,
                        cx,
                    ),
                )
            }),
            selected: index,
            original: original.into(),
            compared,
            diff,
            changes,
            show_diff: false,
        });
        cx.notify();
        Ok(())
    }

    fn restore_version(
        &mut self,
        change: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let drawer = self.documents.history.as_ref().unwrap();
        let path = drawer.path.clone();
        let preview = drawer.preview.as_ref().unwrap();
        let buffer = &self.documents.open[&path].buffer;
        if buffer.is_dirty() || buffer.is_deleted() || buffer.conflict().is_some() {
            return Err(io::Error::other(
                "请先保存草稿或处理文件冲突，再恢复历史版本",
            ));
        }
        if buffer.text() != preview.compared {
            return Err(io::Error::other("当前内容已变化，请重新选择版本比较"));
        }
        let mut text = preview.original.to_string();
        if let Some(index) = change {
            let block = &preview.changes[index];
            text = preview.compared.clone();
            text.replace_range(
                block.current.clone(),
                &preview.original[block.historical.clone()],
            );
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
        self.documents.history = None;
        self.report("已恢复，恢复前的内容保留在历史版本中", cx);
        Ok(())
    }
}

impl Drawer {
    pub(super) fn render(&self, cx: &mut Context<Workspace>) -> AnyElement {
        let palette = crate::theme::palette();
        let mut drawer = div()
            .flex()
            .flex_col()
            .h_full()
            .w(relative(0.46))
            .max_w(px(580.))
            .min_w_0()
            .bg(rgb(palette.surface))
            .border_l_1()
            .border_color(palette.card_border())
            .p(px(12.))
            .gap(px(8.))
            .text_size(px(13.))
            .text_color(rgb(palette.text))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child("历史版本")
                    .child(button("history-close", "关闭").on_click(cx.listener(
                        |app, _, _, cx| {
                            app.documents.history = None;
                            cx.notify();
                        },
                    ))),
            );
        if self.versions.is_empty() {
            return drawer.child("此文件还没有历史版本").into_any_element();
        }
        drawer = drawer.child(
            div()
                .id("history-versions")
                .max_h(px(136.))
                .overflow_y_scroll()
                .children(self.versions.iter().enumerate().map(|(index, version)| {
                    let selected = self.preview.as_ref().is_some_and(|p| p.selected == index);
                    div()
                        .id(("history-version", index))
                        .px(px(8.))
                        .py(px(5.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .when(selected, |row| {
                            row.bg(rgb(palette.hover)).text_color(rgb(palette.accent))
                        })
                        .hover(|row| row.bg(rgb(palette.hover)))
                        .child(version.label.clone())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Err(error) = app.select_version(index, cx) {
                                app.report(error, cx);
                            }
                        }))
                })),
        );
        let Some(p) = &self.preview else {
            return drawer.into_any_element();
        };
        let text = p.original.clone();
        drawer = drawer.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .child(
                    button(
                        "history-mode",
                        if p.show_diff {
                            "预览"
                        } else {
                            "查看差异"
                        },
                    )
                    .on_click(cx.listener(|app, _, _, cx| {
                        let preview = app
                            .documents
                            .history
                            .as_mut()
                            .unwrap()
                            .preview
                            .as_mut()
                            .unwrap();
                        preview.show_diff = !preview.show_diff;
                        cx.notify();
                    })),
                )
                .child(
                    button("history-copy", "复制原文").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()))
                    }),
                )
                .when(!p.changes.is_empty(), |row| {
                    row.child(button("history-restore", "恢复整篇").on_click(cx.listener(
                        |app, _, window, cx| {
                            if let Err(error) = app.restore_version(None, window, cx) {
                                app.report(error, cx);
                            }
                        },
                    )))
                }),
        );
        if p.show_diff {
            drawer = drawer.child("当前稿 → 历史版本");
            if let Some(diff) = &p.diff {
                drawer = drawer
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .overflow_hidden()
                            .child(Diff::new(diff).soft_wrap(true).header_visible(false)),
                    )
                    .child(
                        div()
                            .id("history-hunks")
                            .max_h(px(104.))
                            .overflow_y_scroll()
                            .children(p.changes.iter().enumerate().map(|(index, change)| {
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(change.label.clone())
                                    .child(button(("history-apply", index), "恢复此处").on_click(
                                        cx.listener(move |app, _, window, cx| {
                                            if let Err(error) =
                                                app.restore_version(Some(index), window, cx)
                                            {
                                                app.report(error, cx);
                                            }
                                        }),
                                    ))
                            })),
                    );
            } else {
                drawer = drawer.child("与当前稿一致");
            }
        } else {
            let preview = if let Some((markdown, extensions)) = &p.markdown {
                TextView::markdown(("history-preview", p.selected), markdown.clone())
                    .markdown_extensions(extensions.clone())
                    .selectable(true)
                    .into_any_element()
            } else {
                div().child(p.original.clone()).into_any_element()
            };
            drawer = drawer.child(
                div()
                    .id("history-preview-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(preview),
            );
        }
        drawer.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{TextDiff, changes};

    #[test]
    fn local_history_restores_only_the_chosen_original_lines() {
        let mut current = String::from("改动一\r\n相同\r\n改动二\r\n");
        let old = "旧一\r\n相同\r\n旧二";
        let blocks = changes(&TextDiff::from_lines(current.as_str(), old));
        let second = &blocks[1];
        current.replace_range(second.current.clone(), &old[second.historical.clone()]);
        assert_eq!(current, "改动一\r\n相同\r\n旧二");
    }
}
