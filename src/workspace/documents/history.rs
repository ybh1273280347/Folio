//! Read-only versions and replacements against the exact draft compared by the user.
use super::*;
use crate::ui::{self, with_folio_tooltip};
use gpui_kit::{
    base::text::TextView,
    component::diff::{Diff, DiffFile, DiffLinePosition, DiffMode, DiffSide, DiffState},
};
use similar::{DiffTag, TextDiff};
use std::ops::Range;

struct Version {
    day: String,
    time: String,
    label: String,
    hash: String,
}

struct Change {
    position: DiffLinePosition,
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
    active: usize,
    confirm: bool,
}

pub(super) struct Drawer {
    pub(super) path: String,
    pub(super) role: PaneRole,
    open: bool,
    focus: FocusHandle,
    list: ScrollHandle,
    scroll: ScrollHandle,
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
                position: if old.is_empty() {
                    DiffLinePosition::new("history", DiffSide::Modified, new.start + 1)
                } else {
                    DiffLinePosition::new("history", DiffSide::Original, old.start + 1)
                },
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
            for (index, entry) in entries.iter().enumerate() {
                let source = match entry.source.as_str() {
                    "agent" => "AI 修改",
                    "auto" => "自动保存",
                    "save" => "保存",
                    "external" => "外部修改",
                    "restore" => "恢复",
                    _ => "其他修改",
                };
                let time = chrono::DateTime::from_timestamp(entry.started, 0)
                    .unwrap()
                    .with_timezone(&chrono::Local);
                let day = match (today - time.date_naive()).num_days() {
                    0 => "今天".to_string(),
                    1 => "昨天".to_string(),
                    _ => time.format("%Y 年 %-m 月 %-d 日").to_string(),
                };
                let time = time.format("%H:%M:%S").to_string();
                if !entry.interrupted {
                    versions.push(Version {
                        day: day.clone(),
                        time: time.clone(),
                        label: source.to_owned(),
                        hash: entry.after.clone(),
                    });
                }
                if !entry.interrupted
                    && entries
                        .get(index + 1)
                        .is_some_and(|older| !older.interrupted && older.after == entry.before)
                {
                    continue;
                }
                let suffix = if entry.interrupted {
                    "中断前"
                } else {
                    "前"
                };
                versions.push(Version {
                    day,
                    time,
                    label: format!("{source}{suffix}"),
                    hash: entry.before.clone(),
                });
            }
        }
        let initial = versions
            .iter()
            .position(|v| v.hash != self.documents.open[path].buffer.saved().revision)
            .or_else(|| (!versions.is_empty()).then_some(0));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.documents.history = Some(Drawer {
            role: key.role,
            open: true,
            focus,
            list: ScrollHandle::new(),
            scroll: ScrollHandle::new(),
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
        let show_diff = drawer.preview.as_ref().is_some_and(|p| p.show_diff);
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
            show_diff,
            active: 0,
            confirm: false,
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
        let selected = preview.selected;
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
        if change.is_some() {
            self.select_version(selected, cx)?;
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
                .with_size(px(14.))
                .h(px(26.))
                .label("历史")
                .rounded(RADIUS.chip)
                .when(active, |b| b.bg(rgb(crate::theme::palette().selection)))
                .icon(ui::icon(IconName::Clock).size(px(16.)))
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
            216.
        } else {
            268.
        };
        let timeline = ui::horizontal_drawer(
            ui::DrawerSide::Right,
            open,
            progress,
            width,
            drawer.timeline(cx),
        );
        Some(
            div()
                .id("history-surface")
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
                        let drawer = app.documents.history.as_mut().unwrap();
                        if let Some(p) = drawer.preview.as_mut().filter(|p| p.confirm) {
                            p.confirm = false;
                            cx.notify();
                        } else {
                            app.close_history(window, cx);
                        }
                        cx.stop_propagation();
                    }),
                )
                .on_key_down(cx.listener(|app, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.modifiers.number_of_modifiers() != 0 {
                        return;
                    }
                    let drawer = app.documents.history.as_mut().unwrap();
                    match event.keystroke.key.as_str() {
                        "up" | "down" if !drawer.versions.is_empty() => {
                            let old = drawer.preview.as_ref().map_or(0, |p| p.selected);
                            let next = if event.keystroke.key == "up" {
                                old.saturating_sub(1)
                            } else {
                                (old + 1).min(drawer.versions.len() - 1)
                            };
                            drawer.list.scroll_to_item(next);
                            if next != old
                                && let Err(error) = app.select_version(next, cx)
                            {
                                app.report(error, cx);
                            }
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .child(drawer.page(&self.settings, window, cx))
                .child(timeline)
                .into_any_element(),
        )
    }
}

impl Drawer {
    fn timeline(&self, cx: &mut Context<Workspace>) -> Div {
        let palette = crate::theme::palette();
        let muted = rgb(palette.muted);
        let accent = rgb(palette.accent);
        div()
            .size_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(palette.card_border())
            .bg(rgb(palette.background))
            .child(
                div()
                    .h(px(44.))
                    .flex_shrink_0()
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(ui::icon(IconName::Clock).size(px(15.)).text_color(muted))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("历史版本"))
                    .child(div().flex_1())
                    .child(
                        Button::new("history-close")
                            .ghost()
                            .compact()
                            .size(px(24.))
                            .icon(ui::icon(IconName::Close).size(px(14.)))
                            .accessibility_label("退出历史版本")
                            .on_click(
                                cx.listener(|app, _, window, cx| app.close_history(window, cx)),
                            ),
                    ),
            )
            .child(
                div()
                    .id("history-versions")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.list)
                    .px(px(8.))
                    .pb(px(16.))
                    .children(self.versions.iter().enumerate().map(|(index, v)| {
                        let selected = self.preview.as_ref().is_some_and(|p| p.selected == index);
                        let group = index == 0 || self.versions[index - 1].day != v.day;
                        div()
                            .when(group, |d| {
                                d.child(
                                    div()
                                        .px(px(8.))
                                        .pt(px(16.))
                                        .pb(px(6.))
                                        .text_size(px(12.))
                                        .text_color(muted)
                                        .child(v.day.clone()),
                                )
                            })
                            .child(
                                div()
                                    .id(("history-version", index))
                                    .rounded(RADIUS.control)
                                    .h(px(36.))
                                    .flex()
                                    .items_center()
                                    .px(px(10.))
                                    .gap(px(10.))
                                    .cursor_pointer()
                                    .when(selected, |r| {
                                        r.bg(rgb(palette.selection)).text_color(accent)
                                    })
                                    .when(!selected, |r| r.hover(|s| s.bg(rgb(palette.hover))))
                                    .child(div().size(px(6.)).rounded_full().bg(if selected {
                                        accent
                                    } else {
                                        rgb(palette.border)
                                    }))
                                    .child(
                                        div()
                                            .w(px(60.))
                                            .text_size(px(12.))
                                            .when(!selected, |s| s.text_color(muted))
                                            .child(v.time.clone()),
                                    )
                                    .child(div().flex_1().truncate().child(v.label.clone()))
                                    .when(selected, |r| {
                                        r.child(ui::icon(IconName::Check).size(px(14.)))
                                    })
                                    .on_click(cx.listener(move |app, _, window, cx| {
                                        window.focus(
                                            &app.documents.history.as_ref().unwrap().focus,
                                            cx,
                                        );
                                        if let Err(error) = app.select_version(index, cx) {
                                            app.report(error, cx);
                                        }
                                    })),
                            )
                    })),
            )
    }

    fn page(
        &self,
        settings: &AppSettings,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Div {
        let palette = crate::theme::palette();
        let muted = rgb(palette.muted);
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
                .gap(px(12.))
                .text_color(muted)
                .child(ui::icon(IconName::Clock).size(px(32.)))
                .child(if self.versions.is_empty() {
                    "此文件还没有历史版本"
                } else {
                    "无法读取此版本"
                });
        };
        let v = &self.versions[p.selected];
        let text = p.original.clone();
        let mut bar = div()
            .flex()
            .items_center()
            .flex_wrap()
            .flex_shrink_0()
            .min_h(px(44.))
            .px(px(12.))
            .py(px(6.))
            .gap(px(8.))
            .border_b_1()
            .border_color(palette.card_border());
        if p.confirm {
            bar = bar
                .child(div().flex_1().child(format!(
                    "恢复到 {} {}？当前内容将保留在历史中。",
                    v.day, v.time
                )))
                .child(
                    button("history-cancel", "取消").on_click(cx.listener(|app, _, _, cx| {
                        app.documents
                            .history
                            .as_mut()
                            .unwrap()
                            .preview
                            .as_mut()
                            .unwrap()
                            .confirm = false;
                        cx.notify();
                    })),
                )
                .child(
                    ui::button_secondary("history-confirm", "确认恢复").on_click(cx.listener(
                        |app, _, window, cx| {
                            if let Err(error) = app.restore_version(None, window, cx) {
                                app.report(error, cx);
                            }
                        },
                    )),
                );
        } else {
            bar = bar
                .child(
                    div()
                        .flex_1()
                        .min_w(px(92.))
                        .truncate()
                        .text_color(muted)
                        .child(format!("{}  {}  ·  {}", v.day, v.time, v.label)),
                )
                .child(
                    button(
                        "history-mode",
                        if p.show_diff {
                            "查看原文"
                        } else {
                            "查看差异"
                        },
                    )
                    .on_click(cx.listener(|app, _, _, cx| {
                        let p = app
                            .documents
                            .history
                            .as_mut()
                            .unwrap()
                            .preview
                            .as_mut()
                            .unwrap();
                        p.show_diff = !p.show_diff;
                        cx.notify();
                    })),
                )
                .child(with_folio_tooltip(
                    "history-copy-tip",
                    "history",
                    "复制原文",
                    Button::new("history-copy")
                        .ghost()
                        .compact()
                        .size(px(26.))
                        .icon(ui::icon(IconName::Copy).size(px(14.)))
                        .accessibility_label("复制原文")
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()))
                        }),
                ))
                .when(!p.changes.is_empty(), |row| {
                    row.child(
                        ui::button_secondary("history-restore", "恢复此版本").on_click(
                            cx.listener(|app, _, _, cx| {
                                app.documents
                                    .history
                                    .as_mut()
                                    .unwrap()
                                    .preview
                                    .as_mut()
                                    .unwrap()
                                    .confirm = true;
                                cx.notify();
                            }),
                        ),
                    )
                });
        }
        let page = page.child(bar);
        if p.show_diff {
            let Some(diff) = &p.diff else {
                return page.justify_between().child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(muted)
                        .child("与当前稿一致"),
                );
            };
            let mut controls = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .px(px(12.))
                .py(px(6.))
                .text_color(muted)
                .text_size(px(12.))
                .child("当前稿 → 历史版本")
                .child(div().flex_1())
                .child(format!(
                    "{}/{}   {}",
                    p.active + 1,
                    p.changes.len(),
                    p.changes[p.active].label
                ));
            for (next, icon, label) in [
                (false, IconName::ChevronUp, "上一处"),
                (true, IconName::ChevronDown, "下一处"),
            ] {
                controls = controls.child(
                    Button::new(label)
                        .compact()
                        .ghost()
                        .size(px(24.))
                        .icon(ui::icon(icon).size(px(14.)))
                        .accessibility_label(label)
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let p = app
                                .documents
                                .history
                                .as_mut()
                                .unwrap()
                                .preview
                                .as_mut()
                                .unwrap();
                            let n = p.changes.len();
                            p.active = (p.active + if next { 1 } else { n - 1 }) % n;
                            p.diff.as_ref().unwrap().update(cx, |d, cx| {
                                d.scroll_to_line(p.changes[p.active].position.clone(), cx)
                            });
                            cx.notify();
                        })),
                );
            }
            let active = p.active;
            return page
                .when(!p.confirm, |page| {
                    page.child(controls.child(button("history-apply", "恢复此处").on_click(
                        cx.listener(move |app, _, window, cx| {
                            if let Err(error) = app.restore_version(Some(active), window, cx) {
                                app.report(error, cx);
                            }
                        }),
                    )))
                })
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .child(Diff::new(diff).soft_wrap(true).header_visible(false)),
                );
        }
        let mut body = div()
            .id("history-preview-scroll")
            .track_scroll(&self.scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(24.))
            .py(px(24.));
        if let Some((markdown, extensions)) = &p.markdown {
            let size = px(settings.markdown_font_size as f32);
            let style =
                gpui_kit::base::text::TextViewStyle::from_theme(&gpui_kit::base::Theme::global(cx));
            let style = ui::apply_inline_code_style(
                markdown_editor::markdown_table_style(style),
                ui::inline_code_style(settings, size),
            )
            .with_paragraph_gap(ui::markdown_paragraph_gap(size, window.rem_size()))
            .with_heading(move |level| ui::markdown_heading_style(size, level))
            .with_code_block(ui::block_code_style(settings, size));
            body = body
                .font_family(ui::sans_font(&settings.markdown_font))
                .text_size(size)
                .child(
                    div()
                        .mx_auto()
                        .when(settings.line_width_limited, |s| s.max_w(px(820.)))
                        .child(
                            TextView::markdown(("history-preview", p.selected), markdown.clone())
                                .style(style)
                                .markdown_extensions(extensions.clone())
                                .selectable(true),
                        ),
                );
        } else {
            body = body
                .text_size(px(settings.editor_font_size as f32))
                .font_family(settings.editor_font.clone())
                .child(p.original.clone());
        }
        page.child(body)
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
