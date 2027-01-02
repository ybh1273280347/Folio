//! Workspace coordination for the Card Wall ("灵感集") view and `.card.md` document lifecycle.

use super::Workspace;
use crate::cards::{
    CARD_CHAR_LIMIT, CardColor, CardContentResolver, CardDocument, CardWallEvent, CardWallPane,
    build_new_card_source, current_iso_timestamp, extract_inline_hashtags, generate_card_filename,
    measure_card_length, parse_card_document, update_card_source,
};
use crate::files::{self, FileKind, ProjectFile};
use crate::math::MathRenderer;
use crate::model::AppSettings;
use crate::storage;
use gpui_kit::*;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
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
        self.cards.dirty = true;
        self.cards.disk_cache.borrow_mut().clear();
        if self.cards.open {
            self.refresh_cards_data(cx);
        } else {
            self.documents.notify_card_consumers(cx);
        }
    }

    pub(super) fn reset_cards_after_project_switch(&mut self, cx: &mut Context<Self>) {
        self.cards.dirty = true;
        self.cards.disk_cache.borrow_mut().clear();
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

        let open_match = self.documents.open_buffer(&normalized).or_else(|| {
            #[cfg(windows)]
            {
                self.documents
                    .open_buffers()
                    .find(|(path, _)| path.eq_ignore_ascii_case(&normalized))
                    .map(|(_, buf)| buf)
            }
            #[cfg(not(windows))]
            {
                None
            }
        });
        if let Some(buffer) = open_match {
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
        let abs_path = root.join(&normalized);
        let parsed = fs::read_to_string(&abs_path).ok().map(|raw| {
            let mtime = fs::metadata(&abs_path)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            parse_card_document(normalized, raw, mtime, false)
        });
        self.cards
            .disk_cache
            .borrow_mut()
            .insert(cache_key, parsed.clone());
        parsed
    }

    pub(super) fn refresh_cards_data(&mut self, cx: &mut Context<Self>) {
        self.cards.disk_cache.borrow_mut().clear();
        self.documents.notify_card_consumers(cx);
        let Some(project) = self.projects.directory() else {
            self.cards
                .pane
                .update(cx, |pane, cx| pane.set_cards(Vec::new(), false, cx));
            self.cards.dirty = false;
            return;
        };
        let root = project.root_path();
        let mut cards: Vec<CardDocument> = Vec::new();
        for file in self.tree.files() {
            if !files::is_card_markdown_path(&file.path) {
                continue;
            }
            let abs_path = root.join(&file.path);
            let mtime = fs::metadata(&abs_path)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);

            let (raw, dirty) = if let Some(buffer) = self.documents.open_buffer(&file.path)
                && !buffer.is_deleted()
            {
                (buffer.text().to_owned(), buffer.is_dirty())
            } else {
                match fs::read_to_string(&abs_path) {
                    Ok(content) => (content, false),
                    Err(_) => continue,
                }
            };

            cards.push(parse_card_document(file.path.clone(), raw, mtime, dirty));
        }

        self.cards
            .pane
            .update(cx, |pane, cx| pane.set_cards(cards, true, cx));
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
                if let Err(error) = self.create_card_note(body, *color, topics, cx).map(|_| ()) {
                    self.report(error, cx);
                }
            }
            CardWallEvent::SaveCard {
                rel_path,
                body,
                color,
                topics,
            } => {
                if let Err(error) = self.update_card_note(
                    rel_path,
                    Some(body),
                    Some(*color),
                    Some(topics),
                    window,
                    cx,
                ) {
                    self.report(error, cx);
                }
            }
            CardWallEvent::UpdateTopics { rel_path, topics } => {
                if let Err(error) =
                    self.update_card_note(rel_path, None, None, Some(topics), window, cx)
                {
                    self.report(error, cx);
                }
            }
            CardWallEvent::ChangeColor { rel_path, color } => {
                if let Err(error) =
                    self.update_card_note(rel_path, None, Some(*color), None, window, cx)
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
                self.mark_cards_dirty(cx);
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
    ) -> io::Result<String> {
        let project = self
            .projects
            .directory()
            .ok_or_else(|| io::Error::other(crate::i18n::cards::err_no_workspace_for_cards()))?;
        let root = project.root_path();
        let dir_rel = self.settings.cards_directory.trim().replace('\\', "/");
        let dir_rel = dir_rel.trim_matches('/');
        let dir_rel = if dir_rel.is_empty() { "Cards" } else { dir_rel };

        let base_name = generate_card_filename();
        let stem = base_name.strip_suffix(".card.md").unwrap_or("card");
        let created_iso = current_iso_timestamp();
        let content = build_new_card_source(body, color, topics, &created_iso);
        let created = files::create_card_in(&root, Some(dir_rel), stem, &content)?;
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
        self.refresh_cards_data(cx);
        cx.notify();
        Ok(created_rel)
    }

    pub(in crate::workspace) fn save_card_note_from_embed(
        &mut self,
        rel_path: &str,
        body: &str,
        color: CardColor,
        topics: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(error) =
            self.update_card_note(rel_path, Some(body), Some(color), Some(topics), window, cx)
        {
            self.report(error, cx);
        }
    }

    pub(in crate::workspace) fn create_and_embed_card_in_markdown(
        &mut self,
        pane: &Entity<crate::markdown::MarkdownPane>,
        initial_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.create_card_note(initial_text, CardColor::Wheat, &[], cx) {
            Ok(rel_path) => {
                let card = self
                    .resolve_card_document(&rel_path)
                    .unwrap_or_else(|| parse_card_document(rel_path, initial_text.to_owned(), 0, false));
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
        match self.create_card_note("", CardColor::Wheat, &[], cx) {
            Ok(rel_path) => {
                let card = self
                    .resolve_card_document(&rel_path)
                    .unwrap_or_else(|| parse_card_document(rel_path, String::new(), 0, false));
                if let Some(pane) = self.documents.canvas_pane(canvas_path).cloned() {
                    pane.update(cx, |pane, cx| {
                        if let Err(error) = pane.add_card_node(card, world_pos, true, window, cx) {
                            cx.emit(crate::canvas::CanvasEvent::Notice(error));
                        }
                    });
                }
            }
            Err(error) => self.report(error, cx),
        }
    }

    fn update_card_note(
        &mut self,
        rel_path: &str,
        new_body: Option<&str>,
        new_color: Option<CardColor>,
        explicit_topics: Option<&[String]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
        let project = self
            .projects
            .directory()
            .ok_or_else(|| io::Error::other(crate::i18n::cards::err_no_workspace_for_cards()))?;
        let root = project.root_path();
        let project_id = project.id.clone();

        let is_open = self
            .documents
            .open_buffer(rel_path)
            .is_some_and(|buffer| !buffer.is_deleted());

        let existing_raw = if let Some(buffer) = self
            .documents
            .open_buffer(rel_path)
            .filter(|b| !b.is_deleted())
        {
            buffer.text().to_owned()
        } else {
            files::read_document(&root, rel_path)?.text
        };

        let updated_topics: Option<Vec<String>> = match (explicit_topics, new_body) {
            (Some(topics), Some(body)) => {
                let mut merged = Vec::new();
                let mut seen = BTreeSet::new();
                for topic in topics.iter().cloned().chain(extract_inline_hashtags(body)) {
                    let cleaned = topic.trim().trim_start_matches('#').trim().to_owned();
                    if !cleaned.is_empty() && seen.insert(cleaned.to_ascii_lowercase()) {
                        merged.push(cleaned);
                    }
                }
                Some(merged)
            }
            (Some(topics), None) => {
                let mut merged = Vec::new();
                let mut seen = BTreeSet::new();
                for topic in topics {
                    let cleaned = topic.trim().trim_start_matches('#').trim().to_owned();
                    if !cleaned.is_empty() && seen.insert(cleaned.to_ascii_lowercase()) {
                        merged.push(cleaned);
                    }
                }
                Some(merged)
            }
            (None, Some(body)) => {
                let parsed =
                    parse_card_document(rel_path.to_owned(), existing_raw.clone(), 0, false);
                let mut merged = Vec::new();
                let mut seen = BTreeSet::new();
                let old_inline: BTreeSet<String> = extract_inline_hashtags(&parsed.body)
                    .into_iter()
                    .map(|t| t.to_ascii_lowercase())
                    .collect();
                for topic in parsed.topics {
                    let lower = topic.to_ascii_lowercase();
                    if !old_inline.contains(&lower) && seen.insert(lower) {
                        merged.push(topic);
                    }
                }
                for topic in extract_inline_hashtags(body) {
                    if seen.insert(topic.to_ascii_lowercase()) {
                        merged.push(topic);
                    }
                }
                Some(merged)
            }
            (None, None) => None,
        };

        let updated_source = update_card_source(
            &existing_raw,
            new_body,
            new_color,
            updated_topics.as_deref(),
        );

        if is_open {
            self.replace_open_document_and_save(rel_path, updated_source, window, cx)?;
        } else {
            let full = files::project_path(&root, rel_path)?;
            let disk = files::read_document(&root, rel_path)?;
            let database = storage::history_path(Some(project_id.as_str()))?;
            let write = files::write_document(
                &full,
                &updated_source,
                &disk.revision,
                Some(files::HistoryWrite {
                    database: &database,
                    key: rel_path,
                    source: folio_history::Source::Save,
                }),
            )?;
            if let Some(warning) = write.warning {
                self.report(warning, cx);
            }
            if write.outcome.is_err() {
                return Err(io::Error::other("文件已在外部修改，请重试。"));
            }
            self.documents.record_local_write(&full);
            self.sync_markdown_links_from_text(rel_path, &updated_source, cx);
            self.mark_database_file_dirty(rel_path, cx);
            self.mark_graph_dirty(cx);
            self.schedule_rag_sync();
        }

        self.refresh_cards_data(cx);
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
        self.refresh_cards_data(cx);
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
        self.refresh_cards_data(cx);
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
