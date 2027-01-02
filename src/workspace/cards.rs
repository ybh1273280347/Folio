//! Workspace coordination for the Card Wall ("灵感集") view and `.card.md` document lifecycle.

use super::Workspace;
use crate::cards::{
    CARD_CHAR_LIMIT, CardColor, CardContentResolver, CardDocument, CardWallEvent, CardWallPane,
    build_new_card_source, current_iso_timestamp, generate_card_stem,
    measure_card_length, parse_card_document, update_card_source,
};
use crate::files::{self, FileKind, ProjectFile};
use crate::math::MathRenderer;
use crate::model::AppSettings;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

pub(super) struct CardViews {
    pane: Entity<CardWallPane>,
    open: bool,
    dirty: bool,
    disk_cache: RefCell<HashMap<String, Option<CardDocument>>>,
}

impl CardViews {
    pub(super) fn new(
        math: Entity<MathRenderer>,
        settings: &AppSettings,
        window: &mut Window,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let pane = cx.new(|cx| CardWallPane::new(math, settings, window, cx));
        cx.subscribe_in(&pane, window, |app, _, event: &CardWallEvent, window, cx| {
            app.handle_card_wall_event(event, window, cx);
        })
        .detach();
        Self {
            pane,
            open: false,
            dirty: true,
            disk_cache: RefCell::new(HashMap::new()),
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn dismiss(&mut self) {
        self.open = false;
    }

    pub(super) fn render_wall(&self) -> AnyElement {
        self.pane.clone().into_any_element()
    }

    pub(super) fn apply_settings(&self, settings: &AppSettings, cx: &mut App) {
        self.pane.update(cx, |pane, cx| pane.apply_settings(settings, cx));
    }

    pub(super) fn refresh_locale(&self, window: &mut Window, cx: &mut App) {
        self.pane.update(cx, |pane, cx| pane.refresh_locale(window, cx));
    }

    pub(super) fn notify(&self, cx: &mut App) {
        self.pane.update(cx, |_, cx| cx.notify());
    }

    pub(super) fn mark_dirty_only(&mut self) {
        self.dirty = true;
        self.disk_cache.borrow_mut().clear();
    }
}

impl Workspace {
    pub(super) fn open_cards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.trash.dismiss();
        self.graph.dismiss();
        self.database.dismiss();
        self.scholar.dismiss();
        self.cards.open = true;
        if self.cards.dirty {
            self.refresh_cards_data(cx);
        }
        self.cards.pane.update(cx, |pane, cx| pane.focus(window, cx));
        cx.notify();
    }

    pub(super) fn close_cards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.cards.open {
            return;
        }
        self.cards.dismiss();
        if self.promote_first_reading_pane_if_tabs_empty(true, window, cx) {
            if let Err(error) = self.remember_session() {
                self.report(error, cx);
            }
        } else {
            self.focus_active_or_workspace(window, cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_cards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cards.open {
            self.close_cards(window, cx);
        } else {
            self.open_cards(window, cx);
        }
    }

    pub(in crate::workspace) fn mark_cards_dirty(&mut self, cx: &mut Context<Self>) {
        self.cards.mark_dirty_only();
        if self.cards.open {
            self.refresh_cards_data(cx);
        } else {
            self.documents.notify_card_consumers(cx);
        }
    }

    /// Build a decoupled live card resolver for Markdown embeds and Canvas sticky nodes.
    pub(in crate::workspace) fn card_content_resolver(
        weak: WeakEntity<Self>,
    ) -> CardContentResolver {
        Arc::new(move |rel_path, cx| {
            let app = weak.upgrade()?;
            app.read(cx).resolve_card_document(rel_path)
        })
    }

    /// Resolve a `.card.md` document by project-relative path, preferring any open
    /// `DocumentBuffer` draft and caching closed disk reads until `mark_cards_dirty`.
    pub(in crate::workspace) fn resolve_card_document(&self, rel_path: &str) -> Option<CardDocument> {
        let normalized = rel_path
            .replace('\\', "/")
            .trim_start_matches("./")
            .trim_start_matches('/')
            .to_owned();
        if !files::is_card_markdown_path(&normalized) {
            return None;
        }
        let project = self.projects.directory()?;
        let root = project.root_path();

        #[cfg(windows)]
        let normalized = self.documents.open_buffers()
            .find(|(path, _)| path.eq_ignore_ascii_case(&normalized))
            .map_or(normalized, |(path, _)| path.to_owned());
        if let Some(buffer) = self.documents.open_buffer(&normalized) {
            if buffer.is_deleted() {
                return None;
            }
            let abs_path = root.join(&normalized);
            let mtime = fs::metadata(&abs_path)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            return Some(parse_card_document(
                normalized,
                buffer.text().to_owned(),
                mtime,
                buffer.is_dirty(),
            ));
        }

        let cache_key = {
            #[cfg(windows)]
            {
                normalized.to_ascii_lowercase()
            }
            #[cfg(not(windows))]
            {
                normalized.clone()
            }
        };
        if let Some(cached) = self.cards.disk_cache.borrow().get(&cache_key) {
            return cached.clone();
        }
        let abs_path = files::project_path(&root, &normalized).ok()?;
        let parsed = files::read_document_at(&abs_path).ok().map(|disk| {
            let mtime = fs::metadata(&abs_path)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            parse_card_document(normalized, disk.text, mtime, false)
        });
        self.cards
            .disk_cache
            .borrow_mut()
            .insert(cache_key, parsed.clone());
        parsed
    }

    pub(super) fn refresh_cards_data(&mut self, cx: &mut Context<Self>) {
        self.documents.notify_card_consumers(cx);
        let has_workspace = self.projects.directory().is_some();
        let cards = self.tree.files().iter()
            .filter(|file| files::is_card_markdown_path(&file.path))
            .filter_map(|file| self.resolve_card_document(&file.path))
            .collect();

        self.cards
            .pane
            .update(cx, |pane, cx| pane.set_cards(cards, has_workspace, cx));
        self.cards.dirty = false;
    }

    fn handle_card_wall_event(
        &mut self,
        event: &CardWallEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            CardWallEvent::CreateCard {
                body,
                color,
                topics,
            } => {
                match self.create_card_note(body, *color, topics, cx) {
                    Ok(_) => self.cards.pane.update(cx, |pane, cx| pane.cancel_composer(window, cx)),
                    Err(error) => self.report(error, cx),
                }
            }
            CardWallEvent::SaveCard(edit) => {
                match self.save_card_edit(edit, window, cx) {
                    Ok(()) => self.cards.pane.update(cx, |pane, cx| pane.cancel_editing(window, cx)),
                    Err(error) => self.report(error, cx),
                }
            }
            CardWallEvent::UpdateTopics { rel_path, revision, topics } => {
                if let Err(error) = self.update_card_note(rel_path, Some(revision), None, None, Some(topics), window, cx) {
                    self.report(error, cx);
                }
            }
            CardWallEvent::ChangeColor { rel_path, color } => {
                if let Err(error) =
                    self.update_card_note(rel_path, None, None, Some(*color), None, window, cx)
                {
                    self.report(error, cx);
                }
            }
            CardWallEvent::OpenSource { rel_path } => {
                let file = ProjectFile {
                    path: rel_path.clone(),
                    kind: FileKind::Markdown,
                };
                self.cards.dismiss();
                if let Err(error) = self.open_file(&file, window, cx) {
                    self.report(error, cx);
                }
            }
            CardWallEvent::ConvertToMarkdown { rel_path } => {
                if let Err(error) = self.convert_card_to_markdown(rel_path, window, cx) {
                    self.report(error, cx);
                }
            }
            CardWallEvent::DeleteCard { rel_path } => {
                self.delete_file(rel_path, window, cx);
            }
            CardWallEvent::OpenLink {
                source_rel_path,
                url,
            } => {
                if let Some(project) = self.projects.directory() {
                    let abs = project.root_path().join(source_rel_path);
                    self.cards.dismiss();
                    self.open_markdown_link(&abs, url, window, cx);
                }
            }
            CardWallEvent::Close => {
                self.close_cards(window, cx);
            }
        }
    }

    fn create_card_note(
        &mut self,
        body: &str,
        color: CardColor,
        topics: &[String],
        cx: &mut Context<Self>,
    ) -> io::Result<CardDocument> {
        let project = self
            .projects
            .directory()
            .ok_or_else(|| io::Error::other(crate::i18n::cards::err_no_workspace_for_cards()))?;
        let root = project.root_path();
        let dir_rel = self.settings.cards_directory.trim().replace('\\', "/");
        let dir_rel = dir_rel.trim_matches('/');
        let dir_rel = if dir_rel.is_empty() { "Cards" } else { dir_rel };

        let stem = generate_card_stem();
        let created_iso = current_iso_timestamp();
        let content = build_new_card_source(body, color, topics, &created_iso);
        let created = files::create_card_in(&root, Some(dir_rel), &stem, &content)?;
        let created_rel = created.path.clone();
        let full = files::project_path(&root, &created_rel)?;

        self.tree.insert_folder(dir_rel);
        self.tree.insert_file(created);
        self.documents.record_local_tree_path(&full);
        self.documents.record_local_write(&full);
        self.sync_markdown_links_from_text(&created_rel, &content, cx);
        self.mark_database_file_dirty(&created_rel, cx);
        self.mark_graph_dirty(cx);
        self.schedule_rag_sync();
        self.mark_cards_dirty(cx);
        cx.notify();
        Ok(parse_card_document(created_rel, content, 0, false))
    }

    pub(super) fn save_card_edit(
        &mut self,
        edit: &crate::cards::CardEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        self.update_card_note(&edit.rel_path, Some(&edit.revision), Some(&edit.body),
            Some(edit.color), Some(&edit.topics), window, cx)
    }

    pub(in crate::workspace) fn create_and_embed_card_in_markdown(
        &mut self,
        pane: &Entity<crate::markdown::MarkdownPane>,
        initial_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.create_card_note(initial_text, CardColor::Wheat, &[], cx) {
            Ok(card) => {
                pane.update(cx, |pane, cx| {
                    pane.insert_and_edit_card_embed(card, window, cx);
                });
            }
            Err(error) => self.report(error, cx),
        }
    }

    pub(in crate::workspace) fn create_and_insert_card_in_canvas(
        &mut self,
        canvas_path: &str,
        world_pos: (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pane) = self.documents.canvas_pane(canvas_path).cloned() else {
            return;
        };
        match self.create_card_note("", CardColor::Wheat, &[], cx) {
            Ok(card) => {
                pane.update(cx, |pane, cx| {
                    if let Err(error) = pane.add_card_node(card, world_pos, true, window, cx) {
                        cx.emit(crate::canvas::CanvasEvent::Notice(error));
                    }
                });
            }
            Err(error) => self.report(error, cx),
        }
    }

    fn update_card_note(
        &mut self,
        rel_path: &str,
        expected: Option<&str>,
        body: Option<&str>,
        color: Option<CardColor>,
        topics: Option<&[String]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let root = self.projects.directory()
            .ok_or_else(|| io::Error::other(crate::i18n::cards::err_no_workspace_for_cards()))?
            .root_path();
        let conflict = || io::Error::other(crate::i18n::cards::EDIT_CONFLICT.get());
        let path = files::project_path(&root, rel_path)?;
        let snapshot = self.try_markdown_snapshot(&path)?.ok_or_else(conflict)?;
        if expected.is_some_and(|revision| files::sha256_hex(snapshot.text.as_bytes()) != revision) {
            return Err(conflict());
        }
        let source = update_card_source(&snapshot.text, body, color, topics);
        if !self.save_markdown_snapshot(&path, snapshot.target, &source, None, window, cx)? {
            return Err(conflict());
        }
        self.sync_tags_from_markdown_text(rel_path, &source, cx);
        self.mark_database_file_dirty(rel_path, cx);
        cx.notify();
        Ok(())
    }

    pub(in crate::workspace) fn convert_card_to_markdown(
        &mut self,
        rel_path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let file_name = Path::new(rel_path)
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| io::Error::other("无效的文件路径"))?;
        let Some(new_name) = files::card_to_markdown_name(file_name) else {
            return Ok(());
        };
        let unique_name = self.unique_sibling_name(rel_path, &new_name);
        self.rename_document(rel_path, &unique_name, window, cx)?;
        Ok(())
    }

    pub(in crate::workspace) fn convert_markdown_to_card(
        &mut self,
        rel_path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let file_name = Path::new(rel_path)
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| io::Error::other("无效的文件路径"))?;
        let Some(new_name) = files::markdown_to_card_name(file_name) else {
            return Ok(());
        };
        let content = if let Some(buffer) = self
            .documents
            .open_buffer(rel_path)
            .filter(|b| !b.is_deleted())
        {
            buffer.text().to_owned()
        } else {
            self.read_workspace_document(rel_path)?.text
        };
        let metrics = measure_card_length(&content);
        if metrics.exceeds_limit() {
            return Err(io::Error::other(crate::i18n::cards::err_convert_too_long(
                metrics.effective_chars,
                CARD_CHAR_LIMIT,
            )));
        }
        let unique_name = self.unique_sibling_name(rel_path, &new_name);
        self.rename_document(rel_path, &unique_name, window, cx)?;
        Ok(())
    }

    fn unique_sibling_name(&self, rel_path: &str, desired_name: &str) -> String {
        let Some(project) = self.projects.directory() else {
            return desired_name.to_owned();
        };
        let parent = Path::new(rel_path).parent().unwrap_or_else(|| Path::new(""));
        let parent_abs = project.root_path().join(parent);
        if !parent_abs.join(desired_name).exists() {
            return desired_name.to_owned();
        }
        let (stem, ext) = if let Some(s) = desired_name.strip_suffix(".card.md") {
            (s, ".card.md")
        } else if let Some(s) = desired_name.strip_suffix(".md") {
            (s, ".md")
        } else {
            (desired_name, "")
        };
        let mut idx = 1usize;
        loop {
            let candidate = format!("{stem}-{idx}{ext}");
            if !parent_abs.join(&candidate).exists() {
                return candidate;
            }
            idx += 1;
        }
    }
}
