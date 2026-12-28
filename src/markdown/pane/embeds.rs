//! Bookmark/tweet creation popovers, image/external text drop & clipboard paste, and formula editor modal.

use super::*;

impl MarkdownPane {
    pub(super) fn open_bookmark_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let anchor_bounds = self
            .visual_editor
            .read(cx)
            .caret_window_bounds()
            .or_else(|| self.visual_editor.read(cx).selection_window_bounds())
            .unwrap_or_else(|| Bounds::new(point(px(240.), px(160.)), size(px(1.), px(22.))));
        self.link_edit = None;
        self.footnote_edit = None;
        self.dismiss_link_hover(cx);
        self.bookmark_create = Some(BookmarkCreateSession {
            anchor_bounds,
            error: None,
        });
        let input = self.bookmark_input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |state, cx| {
                state.set_value(String::new(), window, cx);
                state.focus(window, cx);
            });
        });
        cx.notify();
    }

    pub(super) fn apply_bookmark_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.bookmark_create.is_none() {
            return;
        }
        let raw = self.bookmark_input.read(cx).value().trim().to_owned();
        let Some(normalized) = crate::markdown::embeds::bookmark::normalize_bookmark_url(&raw) else {
            if let Some(session) = self.bookmark_create.as_mut() {
                session.error = Some(crate::i18n::markdown::BOOKMARK_INVALID_URL.get().into());
            }
            cx.notify();
            return;
        };
        self.bookmark_create = None;
        let fence = crate::markdown::embeds::bookmark::bookmark_fence(&normalized);
        let mut inserted_block: Option<BlockId> = None;
        self.visual_editor.update(cx, |editor, cx| {
            let before_ids: std::collections::HashSet<BlockId> = editor
                .model()
                .document()
                .leaves()
                .filter(|b| b.code_language().is_some_and(|l| l.eq_ignore_ascii_case("bookmark")))
                .map(|b| b.id())
                .collect();
            editor.replace_selected_markdown(&fence, cx);
            inserted_block = editor
                .model()
                .document()
                .leaves()
                .find(|b| {
                    b.code_language().is_some_and(|l| l.eq_ignore_ascii_case("bookmark"))
                        && !before_ids.contains(&b.id())
                })
                .map(|b| b.id());
            editor.focus(window, cx);
        });
        if let Some(block) = inserted_block {
            self.bookmark.update(cx, |renderer, cx| {
                renderer.fetch_and_writeback(block, normalized, cx);
            });
        }
        let visual_editor = self.visual_editor.clone();
        window.defer(cx, move |window, cx| {
            visual_editor.update(cx, |editor, cx| editor.focus(window, cx));
        });
        cx.notify();
    }

    pub(super) fn open_tweet_popover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let anchor_bounds = self
            .visual_editor
            .read(cx)
            .caret_window_bounds()
            .or_else(|| self.visual_editor.read(cx).selection_window_bounds())
            .unwrap_or_else(|| Bounds::new(point(px(240.), px(160.)), size(px(1.), px(22.))));
        self.link_edit = None;
        self.footnote_edit = None;
        self.bookmark_create = None;
        self.dismiss_link_hover(cx);
        self.tweet_create = Some(TweetCreateSession {
            anchor_bounds,
            error: None,
        });
        let input = self.tweet_input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |state, cx| {
                state.set_value(String::new(), window, cx);
                state.focus(window, cx);
            });
        });
        cx.notify();
    }

    pub(super) fn apply_tweet_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tweet_create.is_none() {
            return;
        }
        let raw = self.tweet_input.read(cx).value().trim().to_owned();
        let Some((canonical, _, _)) = crate::markdown::embeds::tweet::parse_tweet_url(&raw) else {
            if let Some(session) = self.tweet_create.as_mut() {
                session.error = Some(crate::i18n::markdown::TWEET_INVALID_URL.get().into());
            }
            cx.notify();
            return;
        };
        self.tweet_create = None;
        let fence = crate::markdown::embeds::tweet::tweet_fence(&canonical);
        let mut inserted_block: Option<BlockId> = None;
        self.visual_editor.update(cx, |editor, cx| {
            let before_ids: std::collections::HashSet<BlockId> = editor
                .model()
                .document()
                .leaves()
                .filter(|b| b.code_language().is_some_and(|l| l.eq_ignore_ascii_case("tweet")))
                .map(|b| b.id())
                .collect();
            editor.replace_selected_markdown(&fence, cx);
            inserted_block = editor
                .model()
                .document()
                .leaves()
                .find(|b| {
                    b.code_language().is_some_and(|l| l.eq_ignore_ascii_case("tweet"))
                        && !before_ids.contains(&b.id())
                })
                .map(|b| b.id());
            editor.focus(window, cx);
        });
        if let Some(block) = inserted_block {
            self.tweet.update(cx, |renderer, cx| {
                renderer.fetch_and_writeback(block, canonical, cx);
            });
        }
        let visual_editor = self.visual_editor.clone();
        window.defer(cx, move |window, cx| {
            visual_editor.update(cx, |editor, cx| editor.focus(window, cx));
        });
        cx.notify();
    }

    pub(super) fn render_tweet_create_popover(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.tweet_create.as_ref()?;
        let palette = crate::theme::palette();
        let width = px(320.);
        let height = if session.error.is_some() { px(142.) } else { px(124.) };
        let rel_left = (session.anchor_bounds.left() - pane_origin.x)
            .clamp(
                SPACING.inset,
                (pane_size.width - width - SPACING.inset).max(SPACING.inset),
            );
        let below_top = session.anchor_bounds.bottom() - pane_origin.y + SPACING.inline;
        let above_top = (session.anchor_bounds.top() - pane_origin.y - height - SPACING.inline)
            .max(SPACING.inset);
        let rel_top = if below_top + height + SPACING.inset <= pane_size.height {
            below_top
        } else {
            above_top
        };

        Some(
            div()
                .id("md-tweet-create-popover")
                .absolute()
                .left(rel_left)
                .top(rel_top)
                .w(width)
                .p(SPACING.inset)
                .rounded(RADIUS.card)
                .bg(rgb(palette.surface))
                .border_1()
                .border_color(palette.card_border())
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(SPACING.inline)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(|pane, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        pane.tweet_create = None;
                        pane.defer_focus_visual(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(crate::ui::TextField::new(&self.tweet_input).compact())
                .when_some(session.error.clone(), |el, err| {
                    el.child(div().text_size(px(11.5)).text_color(rgb(0xd93025)).child(err))
                })
                .child(
                    div()
                        .id("md-tweet-create-submit")
                        .w_full()
                        .h(px(30.))
                        .rounded(RADIUS.chip)
                        .bg(rgb(palette.accent))
                        .hover(|s| s.bg(palette.accent_hover()))
                        .active(|s| s.bg(palette.accent_active()))
                        .text_color(rgb(0xffffff))
                        .text_size(px(12.5))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|pane, _, window, cx| {
                            pane.apply_tweet_create(window, cx);
                        }))
                        .child(crate::i18n::markdown::TWEET_CREATE_BUTTON.get()),
                )
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .text_size(px(11.5))
                        .text_color(rgb(palette.muted))
                        .child(crate::i18n::markdown::TWEET_HELPER_TEXT.get()),
                )
                .into_any_element(),
        )
    }

    pub(super) fn render_bookmark_create_popover(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.bookmark_create.as_ref()?;
        let palette = crate::theme::palette();
        let width = px(320.);
        let height = if session.error.is_some() { px(142.) } else { px(124.) };
        let rel_left = (session.anchor_bounds.left() - pane_origin.x)
            .clamp(
                SPACING.inset,
                (pane_size.width - width - SPACING.inset).max(SPACING.inset),
            );
        let below_top = session.anchor_bounds.bottom() - pane_origin.y + SPACING.inline;
        let above_top = (session.anchor_bounds.top() - pane_origin.y - height - SPACING.inline)
            .max(SPACING.inset);
        let rel_top = if below_top + height + SPACING.inset <= pane_size.height {
            below_top
        } else {
            above_top
        };

        Some(
            div()
                .id("md-bookmark-create-popover")
                .absolute()
                .left(rel_left)
                .top(rel_top)
                .w(width)
                .p(SPACING.inset)
                .rounded(RADIUS.card)
                .bg(rgb(palette.surface))
                .border_1()
                .border_color(palette.card_border())
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(SPACING.inline)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(|pane, ev: &KeyDownEvent, window, cx| {
                    if ev.keystroke.key == "escape" {
                        pane.bookmark_create = None;
                        pane.defer_focus_visual(window, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(crate::ui::TextField::new(&self.bookmark_input).compact())
                .when_some(session.error.clone(), |el, err| {
                    el.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(0xd93025))
                            .child(err),
                    )
                })
                .child(
                    div()
                        .id("md-bookmark-create-submit")
                        .w_full()
                        .h(px(30.))
                        .rounded(RADIUS.chip)
                        .bg(rgb(palette.accent))
                        .hover(|s| s.bg(palette.accent_hover()))
                        .active(|s| s.bg(palette.accent_active()))
                        .text_color(rgb(0xffffff))
                        .text_size(px(12.5))
                        .font_weight(gpui::FontWeight::MEDIUM)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|pane, _, window, cx| {
                            pane.apply_bookmark_create(window, cx);
                        }))
                        .child(crate::i18n::markdown::BOOKMARK_CREATE_BUTTON.get()),
                )
                .child(
                    div()
                        .w_full()
                        .text_center()
                        .text_size(px(11.5))
                        .text_color(rgb(palette.muted))
                        .child(crate::i18n::markdown::BOOKMARK_HELPER_TEXT.get()),
                )
                .into_any_element(),
        )
    }

    pub(super) fn insert_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = rfd::AsyncFileDialog::new()
            .set_parent(window)
            .set_title(crate::i18n::markdown::DIALOG_INSERT_IMAGE.get())
            .add_filter(crate::i18n::markdown::IMAGE_FILTER_LABEL.get(), &["png", "jpg", "jpeg", "webp", "gif", "svg"]);
        let directory = self
            .path
            .parent()
            .expect("Markdown file has parent")
            .to_path_buf();
        let pane = cx.entity();
        cx.spawn_in(window, async move |_, cx| {
            let Some(handle) = picker.pick_file().await else {
                return;
            };
            let source = handle.path().to_path_buf();
            let filename = source
                .file_name()
                .expect("selected image has name")
                .to_owned();
            let destination = directory.join(&filename);
            let _ = pane.update_in(cx, |pane, _, cx| {
                if source != destination && destination.exists() {
                    pane.pending_image = Some((source, destination));
                    cx.notify();
                    return;
                }
                if source != destination
                    && let Err(error) = std::fs::copy(source, &destination)
                {
                    pane.image_error = Some(error.to_string());
                    cx.notify();
                    return;
                }
                pane.insert_image_reference(&filename.to_string_lossy(), cx);
            });
        })
        .detach();
    }

    pub(super) fn insert_image_reference(&mut self, filename: &str, cx: &mut Context<Self>) {
        let insertion = crate::i18n::markdown::image_markdown_insertion(filename);
        self.insert_visual_markdown(&insertion, cx);
    }

    pub(super) fn drop_image_files(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        use crate::image::clipboard::{copy_image_to_dir, is_supported_image_path};
        use gpui_kit::base::text::editor_host::ImageNode;

        let at = window.mouse_position();
        let gap = self.visual_editor.update(cx, |editor, cx| {
            editor.set_external_block_drag_over(false, cx);
            editor.block_insertion_gap_at(at)
        });
        let Some(gap) = gap else {
            return;
        };

        let mut sources = paths.paths().iter().filter(|path| is_supported_image_path(path)).peekable();
        if sources.peek().is_none() {
            return;
        }
        let directory = crate::image::markdown_paste_image_dir(&self.path);
        if let Err(error) = std::fs::create_dir_all(&directory) {
            self.image_error = Some(format!("{}: {error}", directory.display()));
            cx.notify();
            return;
        }

        let mut images = Vec::new();
        let mut copied_targets = Vec::new();
        let import = sources.try_for_each(|source| -> Result<(), String> {
            let target = if source.parent() == Some(directory.as_path()) {
                source.clone()
            } else {
                let target = copy_image_to_dir(source, &directory)?;
                copied_targets.push(target.clone());
                target
            };
            let mut image = ImageNode::default();
            image.url = crate::image::markdown_relative_image_ref(&self.path, &target).into();
            image.alt = Some(crate::i18n::markdown::IMAGE_ALT.get().into());
            images.push(image);
            Ok(())
        });

        if import.is_ok() && !images.is_empty() {
            match self.visual_editor.update(cx, |editor, cx| editor.drop_image_blocks(gap, at, images, cx)) {
                Ok(()) => self.focus(window, cx),
                Err(error) => self.image_error = Some(format!("{error:?}")),
            }
        }
        if import.is_ok() && !copied_targets.is_empty() {
            cx.emit(MarkdownEvent::FilesChanged);
        }
        if let Err(error) = import {
            let cleanup_error = copied_targets.into_iter().find_map(|target| {
                std::fs::remove_file(&target)
                    .err()
                    .map(|cleanup| format!("Failed to clean up {}: {cleanup}", target.display()))
            });
            self.image_error = Some(cleanup_error.unwrap_or(error));
        }
        cx.notify();
    }

    pub(super) fn drop_external_text(
        &mut self,
        text: &gpui::ExternalText,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = window.mouse_position();
        match self
            .visual_editor
            .update(cx, |editor, cx| editor.drop_external_text(at, text.text(), cx))
        {
            Ok(true) => {
                self.focus(window, cx);
                cx.notify();
            }
            Ok(false) => {}
            Err(error) => {
                self.image_error = Some(format!("{error:?}"));
                cx.notify();
            }
        }
    }

    pub(super) fn insert_visual_markdown(&mut self, markdown: &str, cx: &mut Context<Self>) {
        self.visual_editor.update(cx, |editor, cx| {
            let Ok(mut range) = editor.capture_selection() else {
                return;
            };
            let revision = editor.revision();
            // Import the reference as an image node where the selection accepts Markdown.
            editor.replace_selected_markdown(markdown, cx);
            if editor.revision() == revision {
                // Code and table cells keep the existing text insertion behavior.
                let _ = editor.replace_captured(&mut range, markdown, cx);
            }
        });
    }

    pub(super) fn save_clipboard_images_markdown(
        &mut self,
        item: &ClipboardItem,
        cx: &mut Context<Self>,
    ) -> Result<Option<String>, String> {
        let dir = crate::image::markdown_paste_image_dir(&self.path);
        let saved = crate::image::save_clipboard_images_to_dir(item, &dir)?;
        if saved.is_empty() {
            return Ok(None);
        }
        let markdown = saved
            .iter()
            .map(|saved_path| {
                let rel = crate::image::markdown_relative_image_ref(&self.path, saved_path);
                crate::i18n::markdown::image_markdown_insertion(&rel)
            })
            .collect::<Vec<_>>()
            .join("\n");
        cx.emit(MarkdownEvent::FilesChanged);
        Ok(Some(markdown))
    }

    pub(super) fn paste_clipboard_images_visual(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) {
        match self.save_clipboard_images_markdown(item, cx) {
            Ok(Some(markdown)) => self.insert_visual_markdown(&markdown, cx),
            Ok(None) => {}
            Err(err) => {
                self.image_error = Some(err);
                cx.notify();
            }
        }
    }

    pub(crate) fn handle_source_paste(
        &mut self,
        item: &ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match crate::image::clipboard::extract_images_from_clipboard(item) {
            Ok(sources) if sources.is_empty() => false,
            Ok(_) => match self.save_clipboard_images_markdown(item, cx) {
                Ok(Some(markdown)) => {
                    if let Some(source) = &self.source_state {
                        source.editor.update(cx, |editor, cx| {
                            editor.insert(&markdown, window, cx);
                        });
                    }
                    true
                }
                Ok(None) => false,
                Err(err) => {
                    self.image_error = Some(err);
                    cx.notify();
                    true
                }
            },
            Err(err) => {
                self.image_error = Some(err);
                cx.notify();
                true
            }
        }
    }

    pub(super) fn confirm_image_import(&mut self, cx: &mut Context<Self>) {
        let (source, destination) = self.pending_image.take().expect("prompt has image paths");
        if let Err(error) = std::fs::copy(source, &destination) {
            self.image_error = Some(error.to_string());
        } else {
            let filename = destination
                .file_name()
                .expect("import destination has filename")
                .to_string_lossy();
            self.insert_image_reference(&filename, cx);
        }
        cx.notify();
    }

    pub(super) fn apply_formula_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.formula_editor.take() else {
            return;
        };
        let latex = session.editor.read(cx).value().to_string();
        let source = if session.display {
            format!("$$\n{latex}\n$$")
        } else {
            format!("${latex}$")
        };
        self.visual_editor.update(cx, |editor, cx| {
            editor.replace_selected_markdown(&source, cx);
        });
        self.defer_focus_visual(window, cx);
        cx.notify();
    }

    pub(super) fn cancel_formula_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.formula_editor.take().is_some() {
            self.defer_focus_visual(window, cx);
            cx.notify();
        }
    }

    pub(super) fn render_formula_editor_modal(
        &self,
        editor: Entity<EditorState>,
        display: bool,
        last_good: Rc<RefCell<Option<Arc<crate::math::layout::MathLayout>>>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
                    let latex_now = editor.read(cx).value().to_string();
                    let math = self.math.read(cx);
                    let scale = math.preview_scale(display);
                    let preview = {
                        let mut guard = last_good.borrow_mut();
                        math.preview(&latex_now, display, &mut guard)
                    };
                    let palette = crate::theme::palette();
                    let preview_bg = gpui_kit::rgb(palette.background);
                    let preview_border = palette.card_border();
                    let (preview_body, is_stale) = match preview {
                        MathPreview::Ready(layout) => {
                            let width = (layout.width * scale).ceil() + 4.;
                            let height = (layout.height * scale).ceil() + 6.;
                            (
                                Some(
                                    canvas(
                                        |_, _, _| (),
                                        move |bounds, _, window, cx| {
                                            layout.paint_with_alpha(
                                                bounds.origin,
                                                scale,
                                                1.0,
                                                window,
                                                cx,
                                            )
                                        },
                                    )
                                    .w(px(width))
                                    .h(px(height))
                                    .into_any_element(),
                                ),
                                false,
                            )
                        }
                        MathPreview::Stale(layout) => {
                            let width = (layout.width * scale).ceil() + 4.;
                            let height = (layout.height * scale).ceil() + 6.;
                            (
                                Some(
                                    canvas(
                                        |_, _, _| (),
                                        move |bounds, _, window, cx| {
                                            layout.paint_with_alpha(
                                                bounds.origin,
                                                scale,
                                                0.42,
                                                window,
                                                cx,
                                            )
                                        },
                                    )
                                    .w(px(width))
                                    .h(px(height))
                                    .into_any_element(),
                                ),
                                true,
                            )
                        }
                        MathPreview::Empty | MathPreview::Pending | MathPreview::Failed => {
                            (None, false)
                        }
                    };
                    // Block the underlying editor's mouse handler while the formula input is open,
                    // and intercept Escape / Ctrl+Enter in capture phase before Editor or Workspace
                    // actions (Escape / Dismiss / Compile) can consume them.
                    crate::ui::modal_overlay(
                        crate::i18n::markdown::EDIT_FORMULA_TITLE.get(),
                        None,
                        div()
                            .flex()
                            .flex_col()
                            .gap(SPACING.stack)
                            .capture_action(cx.listener(
                                |pane, _: &gpui_kit::base::input::Escape, window, cx| {
                                    pane.cancel_formula_editor(window, cx);
                                    cx.stop_propagation();
                                },
                            ))
                            .capture_action(cx.listener(
                                |pane, _: &crate::workspace::Dismiss, window, cx| {
                                    pane.cancel_formula_editor(window, cx);
                                    cx.stop_propagation();
                                },
                            ))
                            .capture_action(cx.listener(
                                |pane, action: &gpui_kit::base::input::Enter, window, cx| {
                                    if action.secondary {
                                        pane.apply_formula_editor(window, cx);
                                        cx.stop_propagation();
                                    }
                                },
                            ))
                            .capture_action(cx.listener(
                                |pane, _: &crate::workspace::Compile, window, cx| {
                                    pane.apply_formula_editor(window, cx);
                                    cx.stop_propagation();
                                },
                            ))
                            .capture_key_down(cx.listener(
                                |pane, ev: &KeyDownEvent, window, cx| {
                                    if ev.keystroke.key == "escape" {
                                        pane.cancel_formula_editor(window, cx);
                                        cx.stop_propagation();
                                    } else if ev.keystroke.key == "enter"
                                        && (ev.keystroke.modifiers.control
                                            || ev.keystroke.modifiers.platform)
                                    {
                                        pane.apply_formula_editor(window, cx);
                                        cx.stop_propagation();
                                    }
                                },
                            ))
                            .child(
                                div()
                                    .w_full()
                                    .min_h(px(96.))
                                    .px(SPACING.inset_surface)
                                    .py(SPACING.inset_surface)
                                    .rounded(RADIUS.card)
                                    .bg(preview_bg)
                                    .border_1()
                                    .border_color(if is_stale {
                                        preview_border
                                    } else {
                                        palette.accent_alpha(0.28)
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .overflow_hidden()
                                    .children(preview_body),
                            )
                            .child(
                                div().h(px(140.)).w_full().child(
                                    Editor::new(&editor)
                                        .appearance(false)
                                        .bordered(true)
                                        .size_full()
                                        .font_family(
                                            crate::model::monospace_family(
                                                &self.settings.block_code_font,
                                            )
                                            .to_owned(),
                                        )
                                        .text_size(px(16.)),
                                ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .gap(SPACING.inline)
                                    .child(
                                        crate::ui::button_secondary(
                                            "cancel-formula",
                                            crate::i18n::common::CANCEL.get(),
                                        )
                                        .on_click(cx.listener(|pane, _, window, cx| {
                                            pane.cancel_formula_editor(window, cx);
                                        })),
                                    )
                                    .child(
                                        crate::ui::button_primary(
                                            "apply-formula",
                                            crate::i18n::common::APPLY.get(),
                                        )
                                        .on_click(cx.listener(|pane, _, window, cx| {
                                            pane.apply_formula_editor(window, cx);
                                        })),
                                    ),
                            ),
                    )
                    .into_any_element()
    }
}
