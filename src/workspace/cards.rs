//! Workspace coordination for the Card Wall ("灵感集") view and `.card.md` document lifecycle.

use super::Workspace;
use crate::cards::{
    CARD_CHAR_LIMIT, CardColor, CardDocument, CardWallEvent, CardWallPane, build_new_card_source,
    current_iso_timestamp, extract_inline_hashtags, generate_card_filename, measure_card_length,
    parse_card_document, update_card_source,
};
use crate::files::{self, FileKind, ProjectFile};
use crate::math::MathRenderer;
use crate::model::AppSettings;
use crate::storage;
use gpui_kit::*;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;
use std::time::UNIX_EPOCH;

pub(super) struct CardViews {
    pane: Entity<CardWallPane>,
    open: bool,
    dirty: bool,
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
        if self.cards.open {
            self.refresh_cards_data(cx);
        }
    }

    pub(super) fn reset_cards_after_project_switch(&mut self, cx: &mut Context<Self>) {
        self.cards.dirty = true;
        if self.cards.open {
            self.refresh_cards_data(cx);
        }
    }

    pub(super) fn refresh_cards_data(&mut self, cx: &mut Context<Self>) {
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

            cards.push(parse_card_document(
                file.path.clone(),
                raw,
                mtime,
                Vec::new(),
                dirty,
            ));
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
            CardWallEvent::CreateCard { body, color, tags } => {
                if let Err(error) = self.create_card_note(body, *color, tags, cx) {
                    self.report(error, cx);
                }
            }
            CardWallEvent::SaveCard {
                rel_path,
                body,
                color,
                tags,
            } => {
                if let Err(error) = self.update_card_note(
                    rel_path,
                    Some(body),
                    Some(*color),
                    Some(tags),
                    window,
                    cx,
                ) {
                    self.report(error, cx);
                }
            }
            CardWallEvent::UpdateTags { rel_path, tags } => {
                if let Err(error) =
                    self.update_card_note(rel_path, None, None, Some(tags), window, cx)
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
        tags: &[String],
        cx: &mut Context<Self>,
    ) -> io::Result<()> {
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
        let content = build_new_card_source(body, color, tags, &created_iso);
        let created = files::create_card_in(&root, Some(dir_rel), stem, &content)?;
        let full = files::project_path(&root, &created.path)?;

        self.tree.insert_folder(dir_rel);
        self.tree.insert_file(created.clone());
        self.documents.record_local_tree_path(&full);
        self.documents.record_local_write(&full);
        self.sync_markdown_links_from_text(&created.path, &content, cx);
        self.sync_tags_from_markdown_text(&created.path, &content, cx);
        self.mark_database_file_dirty(&created.path, cx);
        self.mark_graph_dirty(cx);
        self.schedule_rag_sync();
        self.refresh_cards_data(cx);
        cx.notify();
        Ok(())
    }

    fn update_card_note(
        &mut self,
        rel_path: &str,
        new_body: Option<&str>,
        new_color: Option<CardColor>,
        explicit_tags: Option<&[String]>,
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

        let updated_tags: Option<Vec<String>> = match (explicit_tags, new_body) {
            (Some(tags), Some(body)) => {
                let mut merged = Vec::new();
                let mut seen = BTreeSet::new();
                for tag in tags.iter().cloned().chain(extract_inline_hashtags(body)) {
                    let cleaned = tag.trim().trim_start_matches('#').trim().to_owned();
                    if !cleaned.is_empty() && seen.insert(cleaned.to_ascii_lowercase()) {
                        merged.push(cleaned);
                    }
                }
                Some(merged)
            }
            (Some(tags), None) => {
                let mut merged = Vec::new();
                let mut seen = BTreeSet::new();
                for tag in tags {
                    let cleaned = tag.trim().trim_start_matches('#').trim().to_owned();
                    if !cleaned.is_empty() && seen.insert(cleaned.to_ascii_lowercase()) {
                        merged.push(cleaned);
                    }
                }
                Some(merged)
            }
            (None, Some(body)) => {
                let parsed = parse_card_document(
                    rel_path.to_owned(),
                    existing_raw.clone(),
                    0,
                    Vec::new(),
                    false,
                );
                let mut merged = Vec::new();
                let mut seen = BTreeSet::new();
                let old_inline: BTreeSet<String> = extract_inline_hashtags(&parsed.body)
                    .into_iter()
                    .map(|t| t.to_ascii_lowercase())
                    .collect();
                for tag in parsed.tags {
                    let lower = tag.to_ascii_lowercase();
                    if !old_inline.contains(&lower) && seen.insert(lower) {
                        merged.push(tag);
                    }
                }
                for tag in extract_inline_hashtags(body) {
                    if seen.insert(tag.to_ascii_lowercase()) {
                        merged.push(tag);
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
            updated_tags.as_deref(),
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
            self.sync_tags_from_markdown_text(rel_path, &updated_source, cx);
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
