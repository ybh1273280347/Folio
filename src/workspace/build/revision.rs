use super::*;
use gpui_kit::AppContext;
use crate::{
    i18n::workspace as tr,
    ui::{self, FolioTooltipExt},
};
use folio_latex_core::root::has_documentclass;
use folio_ui::DropdownSearchField;
use gpui_kit::{
    InteractiveElement, ScrollHandle, SharedString,
    component::input::{InputEvent, InputState},
};
use std::{cell::RefCell, collections::BTreeMap, fs};

const RECENT: &str = "latex-diff-recent.json";
type Recents = BTreeMap<PathBuf, Vec<PathBuf>>;

pub(super) fn remember(current: PathBuf, old: PathBuf) -> io::Result<()> {
    storage::update_workspace_json(RECENT, |all: &mut Recents| {
        let files = all.entry(current).or_default();
        files.retain(|file| file != &old && file.is_file());
        files.insert(0, old);
        files.truncate(3);
    })
}

pub(super) struct Menu {
    open: bool,
    presence: RefCell<ui::MotionPresence>,
    target: String,
    active: String,
    recent: Vec<PathBuf>,
    project: Vec<PathBuf>,
    search: Option<Entity<InputState>>,
    scroll: ScrollHandle,
}

impl Workspace {
    pub(in crate::workspace) fn close_revision_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = self.build.revision_menu.as_mut().filter(|m| m.open) else {
            return false;
        };
        menu.open = false;
        self.focus_active_or_workspace(window, cx);
        cx.notify();
        true
    }

    pub(in crate::workspace) fn toggle_revision_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.close_revision_menu(window, cx) {
            return;
        }
        let Some(target) = self
            .compile_target()
            .filter(|t| files::is_tex(Path::new(t)))
        else {
            self.report(tr::ERR_SELECT_MAIN_TEX.get(), cx);
            return;
        };
        let active = self.documents.active().to_owned();
        let current = self.document_path(&target);
        let mut candidates = Vec::new();
        if let Some(project) = self.projects.directory() {
            let root = project.root_path();
            for file in self.tree.files() {
                let path = Path::new(&file.path);
                if files::is_tex(path) && path != Path::new(&target) {
                    let open = self
                        .documents
                        .open_buffer_text(&file.path)
                        .map(has_documentclass);
                    candidates.push((root.join(path), open));
                }
            }
        }
        let scan = cx.background_spawn(async move {
            let mut all: Recents = storage::read_json(&storage::data_directory()?.join(RECENT))?;
            let mut recent = all.remove(&current).unwrap_or_default();
            recent.retain(|path| path.is_file() && path != &current);
            candidates.sort_by_key(|(_, open)| open.is_none());
            let mut project = Vec::new();
            for (path, open) in candidates {
                if recent.contains(&path) {
                    continue;
                }
                let main = match open {
                    Some(main) => main,
                    None => match fs::read_to_string(&path) {
                        Ok(text) => has_documentclass(&text),
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                            ) =>
                        {
                            continue;
                        }
                        Err(e) => return Err(e),
                    },
                };
                if main {
                    project.push(path);
                }
            }
            Ok((recent, project))
        });
        self.build.revision_scan = Some(cx.spawn_in(window, async move |this, cx| {
            let result = scan.await;
            let _ = this.update_in(cx, |app, window, cx| {
                if app.build.is_busy()
                    || app.documents.active() != active
                    || app.compile_target().as_ref() != Some(&target)
                {
                    return;
                }
                let (recent, project) = match result {
                    Ok(files) => files,
                    Err(error) => {
                        app.report(error, cx);
                        return;
                    }
                };
                let count = recent.len() + project.len();
                if count == 0 {
                    app.pick_tex_revision(target, window, cx);
                    return;
                }
                let search = (count > 5).then(|| {
                    let input = cx.new(|cx| {
                        InputState::new(window, cx).placeholder(tr::TEX_DIFF_SEARCH.get())
                    });
                    cx.subscribe_in(
                        &input,
                        window,
                        |app, input, event: &InputEvent, window, cx| {
                            let Some(menu) = app.build.revision_menu.as_ref().filter(|m| m.open)
                            else {
                                return;
                            };
                            match event {
                                InputEvent::Change => {
                                    menu.scroll.set_offset(Default::default());
                                    cx.notify();
                                }
                                InputEvent::PressEnter { .. } => {
                                    let query = input.read(cx).value().trim().to_lowercase();
                                    if let Some(path) = menu
                                        .recent
                                        .iter()
                                        .chain(&menu.project)
                                        .find(|p| matches_path(p, &query))
                                    {
                                        app.choose_revision(Some(path.clone()), window, cx);
                                    }
                                }
                                _ => {}
                            }
                        },
                    )
                    .detach();
                    input.update(cx, |input, cx| input.focus(window, cx));
                    input
                });
                app.build.revision_menu = Some(Menu {
                    open: true,
                    presence: RefCell::default(),
                    target,
                    active,
                    recent,
                    project,
                    search,
                    scroll: ScrollHandle::new(),
                });
                cx.notify();
            });
        }));
    }

    fn choose_revision(
        &mut self,
        path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.close_revision_menu(window, cx) || self.build.is_busy() {
            return;
        }
        let target = self.build.revision_menu.as_ref().unwrap().target.clone();
        if let Some(old) = path {
            self.start_build(target, Some(compiler::Revision::File(old)), cx);
        } else {
            self.pick_tex_revision(target, window, cx);
        }
    }

    pub(in crate::workspace) fn render_revision_menu(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let busy = self.build.is_busy();
        let menu = self.build.revision_menu.as_mut()?;
        if busy || self.zen_mode || self.documents.active() != menu.active {
            menu.open = false;
        }
        if !menu.presence.borrow().should_render(menu.open) {
            self.build.revision_menu = None;
            return None;
        }
        let palette = crate::theme::palette();
        let query = menu
            .search
            .as_ref()
            .map(|s| s.read(cx).value().trim().to_lowercase())
            .unwrap_or_default();
        let root = self.projects.directory().map(|project| project.root_path());
        let mut rows = div()
            .id("tex-revision-files")
            .max_h(px(280.))
            .overflow_y_scroll()
            .track_scroll(&menu.scroll)
            .flex()
            .flex_col()
            .px(SPACING.inline_tight);
        for (label, files) in [
            (tr::TEX_DIFF_RECENT, &menu.recent),
            (tr::TEX_DIFF_PROJECT, &menu.project),
        ] {
            let mut matching = files
                .iter()
                .filter(|path| matches_path(path, &query))
                .peekable();
            if matching.peek().is_none() {
                continue;
            }
            rows = rows.child(
                div()
                    .px(SPACING.inline)
                    .py(SPACING.inline_tight)
                    .text_size(px(11.))
                    .text_color(gpui_kit::rgb(palette.muted))
                    .child(label.get()),
            );
            for path in matching {
                let old = path.clone();
                let relative = root
                    .as_ref()
                    .and_then(|r| path.strip_prefix(r).ok())
                    .unwrap_or(path);
                let dir = relative.parent().unwrap().to_string_lossy().into_owned();
                let full = path.to_string_lossy().into_owned();
                rows =
                    rows.child(
                        div()
                            .id(SharedString::from(full.clone()))
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .h(px(28.))
                            .gap(SPACING.inline)
                            .px(SPACING.inline)
                            .rounded(RADIUS.chip)
                            .cursor_pointer()
                            .hover(|s| s.bg(gpui_kit::rgb(palette.hover)))
                            .folio_tooltip("tex-revision", full)
                            .child(div().truncate().font_medium().child(
                                relative.file_name().unwrap().to_string_lossy().into_owned(),
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(11.))
                                    .text_color(gpui_kit::rgb(palette.muted))
                                    .child(dir),
                            )
                            .on_click(cx.listener(move |app, _, window, cx| {
                                app.choose_revision(Some(old.clone()), window, cx)
                            })),
                    );
            }
        }
        let card = ui::popover_card("tex-revision-menu")
            .absolute()
            .top(px(ui::PANE_HEADER_HEIGHT) + SPACING.inline_tight)
            .right(px(88.))
            .w(px(320.))
            .text_size(px(12.))
            .py(SPACING.inline_tight)
            .flex()
            .flex_col()
            .overflow_hidden()
            .when_some(menu.search.as_ref(), |card, input| {
                card.child(
                    div()
                        .px(SPACING.inline)
                        .child(DropdownSearchField::new(input)),
                )
            })
            .child(ui::scroll_with_bar(rows, &menu.scroll, true))
            .child(
                div()
                    .h(px(1.))
                    .my(SPACING.inline_tight)
                    .bg(palette.subtle_divider()),
            )
            .child(
                div()
                    .id("tex-revision-browse")
                    .mx(SPACING.inline_tight)
                    .px(SPACING.inline)
                    .flex()
                    .items_center()
                    .gap(SPACING.inline)
                    .h(px(28.))
                    .rounded(RADIUS.chip)
                    .cursor_pointer()
                    .hover(|s| s.bg(gpui_kit::rgb(palette.hover)))
                    .child(ui::icon(IconName::FolderOpen).size(px(14.)))
                    .child(tr::TEX_DIFF_BROWSE.get())
                    .on_click(
                        cx.listener(|app, _, window, cx| app.choose_revision(None, window, cx)),
                    ),
            );
        ui::popover_panel(
            "tex-revision-panel",
            menu.open,
            &menu.presence,
            card,
            ui::RevealAnchor::TopRight,
            px(ui::PANE_HEADER_HEIGHT),
            cx.listener(|app, _, window, cx| {
                app.close_revision_menu(window, cx);
            }),
            cx.reduce_motion(),
            window,
        )
    }
}

fn matches_path(path: &Path, query: &str) -> bool {
    query.is_empty()
        || path
            .to_string_lossy()
            .replace('\\', "/")
            .to_lowercase()
            .contains(&query.replace('\\', "/"))
}
