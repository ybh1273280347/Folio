//! Slash command catalog, [[ wikilink quick-insert candidates, execution, and menu popover.

use super::*;
use crate::ui::FolioTooltipExt as _;

#[derive(Clone, Copy)]
pub(super) struct SlashCommand {
    pub(super) id: &'static str,
    pub(super) title: &'static str,
    pub(super) hint: &'static str,
    pub(super) keywords: &'static [&'static str],
    pub(super) icon: IconName,
}

const SLASH_COMMANDS: &[SlashCommand] = &[
    SlashCommand {
        id: "text",
        title: "正文段落",
        hint: "T",
        keywords: &["text", "p", "paragraph", "zw", "zhengwen", "正文"],
        icon: IconName::Type,
    },
    SlashCommand {
        id: "h1",
        title: "一级标题",
        hint: "#",
        keywords: &["h1", "heading1", "title", "bt1", "一级标题", "标题"],
        icon: IconName::Heading1,
    },
    SlashCommand {
        id: "h2",
        title: "二级标题",
        hint: "##",
        keywords: &["h2", "heading2", "bt2", "二级标题", "标题"],
        icon: IconName::Heading2,
    },
    SlashCommand {
        id: "h3",
        title: "三级标题",
        hint: "###",
        keywords: &["h3", "heading3", "bt3", "三级标题", "标题"],
        icon: IconName::Heading3,
    },
    SlashCommand {
        id: "h4",
        title: "四级标题",
        hint: "####",
        keywords: &["h4", "heading4", "bt4", "四级标题", "标题"],
        icon: IconName::Heading4,
    },
    SlashCommand {
        id: "bullet",
        title: "无序列表",
        hint: "-",
        keywords: &["ul", "list", "bullet", "lb", "无序列表", "列表"],
        icon: IconName::List,
    },
    SlashCommand {
        id: "ordered",
        title: "有序列表",
        hint: "1.",
        keywords: &["ol", "ordered", "number", "yxlb", "有序列表"],
        icon: IconName::ListOrdered,
    },
    SlashCommand {
        id: "todo",
        title: "任务待办",
        hint: "[]",
        keywords: &["todo", "task", "check", "rw", "任务", "待办"],
        icon: IconName::ListTodo,
    },
    SlashCommand {
        id: "quote",
        title: "引用块",
        hint: ">",
        keywords: &["quote", "blockquote", "yy", "引用"],
        icon: IconName::TextQuote,
    },
    SlashCommand {
        id: "details",
        title: "可折叠区域",
        hint: "<details>",
        keywords: &["details", "fold", "collapse", "zhedie", "折叠", "可折叠区域"],
        icon: IconName::TextQuote,
    },
    SlashCommand {
        id: "code",
        title: "代码块",
        hint: "```",
        keywords: &["code", "codeblock", "dm", "代码"],
        icon: IconName::CodeXml,
    },
    SlashCommand {
        id: "table",
        title: "Markdown 表格 (3×3)",
        hint: "▦",
        keywords: &["table", "grid", "bg", "表格"],
        icon: IconName::Table2,
    },
    SlashCommand {
        id: "html-table",
        title: "HTML 表格 (3×3)",
        hint: "▦",
        keywords: &["html", "table", "grid", "表格", "复杂", "合并"],
        icon: IconName::Table2,
    },
    SlashCommand {
        id: "math",
        title: "数学公式块",
        hint: "$$",
        keywords: &["math", "latex", "formula", "gs", "公式", "数学"],
        icon: IconName::Sigma,
    },
    SlashCommand {
        id: "divider",
        title: "分割线",
        hint: "---",
        keywords: &["hr", "divider", "line", "fgx", "分割线"],
        icon: IconName::Minus,
    },
    SlashCommand {
        id: "columns2",
        title: "两栏布局",
        hint: "2栏",
        keywords: &["col", "cols", "column", "columns", "2col", "two", "fl", "fenlan", "两栏", "分栏", "多栏", "混排"],
        icon: IconName::Columns2,
    },
    SlashCommand {
        id: "columns3",
        title: "三栏布局",
        hint: "3栏",
        keywords: &["col", "cols", "column", "columns", "3col", "three", "sanlan", "三栏", "分栏", "多栏", "混排"],
        icon: IconName::Columns2,
    },
    SlashCommand {
        id: "link",
        title: "链接",
        hint: "[]()",
        keywords: &["link", "url", "href", "lj", "lianjie", "链接", "超链接"],
        icon: IconName::Link,
    },
    SlashCommand {
        id: "image",
        title: "插入本地图片",
        hint: "IMG",
        keywords: &["img", "image", "pic", "tp", "图片"],
        icon: IconName::Image,
    },
    SlashCommand {
        id: "card",
        title: "嵌入卡片笔记",
        hint: "![[",
        keywords: &[
            "card", "sticky", "note", "kp", "kapian", "bq", "bianqian", "sx", "suixiang",
            "卡片", "便签", "随想", "灵感",
        ],
        icon: IconName::StickyNote,
    },
    SlashCommand {
        id: "new-card",
        title: "新建卡片笔记",
        hint: "NEW",
        keywords: &[
            "newcard", "new", "card", "sticky", "xjkp", "xinjiankapian",
            "新建卡片", "新建便签", "写卡片", "记灵感",
        ],
        icon: IconName::StickyNote,
    },
    SlashCommand {
        id: "bookmark",
        title: "网页书签",
        hint: "URL",
        keywords: &["bookmark", "web", "link", "card", "sq", "shuqian", "网页", "书签"],
        icon: IconName::Bookmark,
    },
    SlashCommand {
        id: "tweet",
        title: "X 推文",
        hint: "X",
        keywords: &["x", "tweet", "twitter", "post", "embed", "推文", "推特"],
        icon: IconName::Globe,
    },
    SlashCommand {
        id: "emoji",
        title: "表情符号",
        hint: ":",
        keywords: &["emoji", "emote", "smile", "bq", "表情", "符号"],
        icon: IconName::Sparkles,
    },
];

pub(super) fn extract_slash_query(prefix: &str) -> Option<(usize, String)> {
    let slash_pos = prefix.rfind('/')?;
    if slash_pos > 0 {
        let prev = prefix[..slash_pos].chars().next_back()?;
        if !prev.is_whitespace() {
            return None;
        }
    }
    let query = &prefix[slash_pos + 1..];
    if query.len() > 24 || query.chars().any(char::is_whitespace) {
        return None;
    }
    Some((query.len() + 1, query.to_lowercase()))
}

fn slash_command_title(cmd: &SlashCommand) -> String {
    if let Some(name) = cmd.id.strip_prefix("emoji:") {
        return match crate::i18n::locale() {
            crate::i18n::Locale::ZhCn => cmd.title.to_owned(),
            crate::i18n::Locale::En => name.replace('_', " "),
        };
    }
    match cmd.id {
        "text" => crate::i18n::markdown::SLASH_TEXT.get().to_owned(),
        "h1" => crate::i18n::markdown::SLASH_H1.get().to_owned(),
        "h2" => crate::i18n::markdown::SLASH_H2.get().to_owned(),
        "h3" => crate::i18n::markdown::SLASH_H3.get().to_owned(),
        "h4" => crate::i18n::markdown::SLASH_H4.get().to_owned(),
        "bullet" => crate::i18n::markdown::SLASH_BULLET.get().to_owned(),
        "ordered" => crate::i18n::markdown::SLASH_ORDERED.get().to_owned(),
        "todo" => crate::i18n::markdown::SLASH_TODO.get().to_owned(),
        "quote" => crate::i18n::markdown::SLASH_QUOTE.get().to_owned(),
        "details" => crate::i18n::markdown::SLASH_DETAILS.get().to_owned(),
        "code" => crate::i18n::markdown::SLASH_CODE.get().to_owned(),
        "table" => crate::i18n::markdown::SLASH_TABLE.get().to_owned(),
        "html-table" => crate::i18n::markdown::SLASH_HTML_TABLE.get().to_owned(),
        "math" => crate::i18n::markdown::SLASH_MATH.get().to_owned(),
        "divider" => crate::i18n::markdown::SLASH_DIVIDER.get().to_owned(),
        "columns2" => crate::i18n::markdown::SLASH_COLUMNS_2.get().to_owned(),
        "columns3" => crate::i18n::markdown::SLASH_COLUMNS_3.get().to_owned(),
        "link" => crate::i18n::markdown::SLASH_LINK.get().to_owned(),
        "image" => crate::i18n::markdown::SLASH_IMAGE.get().to_owned(),
        "card" => crate::i18n::markdown::SLASH_CARD.get().to_owned(),
        "new-card" => crate::i18n::markdown::SLASH_NEW_CARD.get().to_owned(),
        "bookmark" => crate::i18n::markdown::SLASH_BOOKMARK.get().to_owned(),
        "tweet" => crate::i18n::markdown::SLASH_TWEET.get().to_owned(),
        "emoji" => crate::i18n::markdown::SLASH_EMOJI.get().to_owned(),
        _ => cmd.title.to_owned(),
    }
}

const MAX_SLASH_RECENT: usize = 4;
static SLASH_RECENT: std::sync::OnceLock<std::sync::Mutex<Vec<String>>> = std::sync::OnceLock::new();

fn is_media_slash_command(id: &str) -> bool {
    matches!(id, "image" | "card" | "new-card" | "bookmark" | "tweet")
}

fn slash_recent_path() -> Option<PathBuf> {
    Some(crate::storage::data_directory().ok()?.join("slash-recent.json"))
}

fn slash_recent_ids() -> Vec<String> {
    let lock = SLASH_RECENT.get_or_init(|| {
        let loaded = slash_recent_path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice::<Vec<String>>(&bytes).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|id| SLASH_COMMANDS.iter().any(|c| c.id == id))
            .take(MAX_SLASH_RECENT)
            .collect();
        std::sync::Mutex::new(loaded)
    });
    lock.lock().expect("slash recent lock").clone()
}

fn record_slash_recent(cmd_id: &str) {
    if cmd_id.starts_with("emoji:") || !SLASH_COMMANDS.iter().any(|c| c.id == cmd_id) {
        return;
    }
    let _ = slash_recent_ids();
    if let Some(lock) = SLASH_RECENT.get() {
        let mut guard = lock.lock().expect("slash recent lock");
        guard.retain(|id| id != cmd_id);
        guard.insert(0, cmd_id.to_owned());
        guard.truncate(MAX_SLASH_RECENT);
        if let Some(path) = slash_recent_path()
            && let Ok(bytes) = serde_json::to_vec(&*guard)
        {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(path, bytes);
        }
    }
}

fn filter_slash_commands(query: &str) -> (Vec<&'static SlashCommand>, usize, usize) {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        let recent_ids = slash_recent_ids();
        let mut out: Vec<&'static SlashCommand> = Vec::new();
        for id in &recent_ids {
            if let Some(cmd) = SLASH_COMMANDS.iter().find(|c| c.id == id) {
                out.push(cmd);
            }
        }
        let recent_count = out.len();
        let mut basic_count = 0;
        for cmd in SLASH_COMMANDS.iter().filter(|c| !is_media_slash_command(c.id)) {
            out.push(cmd);
            basic_count += 1;
        }
        for cmd in SLASH_COMMANDS.iter().filter(|c| is_media_slash_command(c.id)) {
            out.push(cmd);
        }
        return (out, recent_count, basic_count);
    }
    let filtered = SLASH_COMMANDS
        .iter()
        .filter(|cmd| {
            cmd.title.to_lowercase().contains(&q)
                || slash_command_title(cmd).to_lowercase().contains(&q)
                || cmd.id.contains(&q)
                || cmd.keywords.iter().any(|k| k.contains(&q))
        })
        .collect();
    (filtered, 0, 0)
}

/// Both menus share token replacement, keyboard navigation and caret anchoring.
/// The leading colon is kept in the display query to distinguish emoji search.
fn quick_insert_items(prefix: &str) -> Option<(usize, String, Vec<&'static SlashCommand>, usize, usize)> {
    if let Some((len, query)) = emoji::query(prefix) {
        let items = emoji::ITEMS.iter().filter(|item| {
            query.is_empty() || item.title.contains(&query)
                || item.keywords.iter().any(|word| word.contains(&query))
        }).collect();
        return Some((len, format!(":{query}"), items, 0, 0));
    }
    let (len, query) = extract_slash_query(prefix)?;
    let (items, recent_count, basic_count) = filter_slash_commands(&query);
    Some((len, query, items, recent_count, basic_count))
}

#[derive(Clone, Debug)]
pub(super) struct WikiLinkCandidate {
    pub(super) title: String,
    pub(super) subtitle: String,
    pub(super) target_rel: String,
    pub(super) anchor: Option<String>,
    pub(super) icon: IconName,
    pub(super) is_image: bool,
    pub(super) is_card: bool,
}

impl WikiLinkCandidate {
    pub(super) fn is_embeddable(&self) -> bool {
        self.is_image || self.is_card
    }
}

pub(super) type ProjectFiles = Box<dyn for<'a> Fn(&'a App) -> &'a [ProjectFile]>;

pub(super) enum QuickInsertMenu {
    Slash {
        token_len: usize,
        query: String,
        items: Vec<&'static SlashCommand>,
        recent_count: usize,
        basic_count: usize,
    },
    WikiLink {
        token_len: usize,
        query: String,
        embed: bool,
        cards_only: bool,
        items: Vec<WikiLinkCandidate>,
    },
}

impl QuickInsertMenu {
    pub(super) fn len(&self) -> usize {
        match self {
            Self::Slash { items, .. } => items.len(),
            Self::WikiLink { items, .. } => items.len(),
        }
    }

}

fn wikilink_file_icon(rel_path: &str) -> IconName {
    if crate::files::is_card_markdown_path(rel_path) {
        IconName::StickyNote
    } else if crate::files::is_markdown(rel_path) {
        IconName::FileText
    } else if crate::files::is_canvas(rel_path) {
        IconName::ListTree
    } else if crate::files::is_embeddable_image(rel_path) {
        IconName::Image
    } else {
        IconName::FileCode
    }
}

fn format_wikilink_embed_markdown(
    target_rel: &str,
    fallback_title: &str,
    url: &str,
    prefer_title: bool,
) -> String {
    let raw_alt = if prefer_title && !fallback_title.trim().is_empty() {
        fallback_title
    } else {
        std::path::Path::new(target_rel)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(fallback_title)
    };
    let mut alt = String::with_capacity(raw_alt.len());
    for ch in raw_alt.chars() {
        match ch {
            '[' | ']' => {
                alt.push('\\');
                alt.push(ch);
            }
            '\r' | '\n' => alt.push(' '),
            other => alt.push(other),
        }
    }
    format!("![{alt}]({url})")
}

impl MarkdownPane {
    pub(super) fn wikilink_candidates(
        &self,
        query: &str,
        embed: bool,
        cards_only: bool,
        cx: &App,
    ) -> Vec<WikiLinkCandidate> {
        let current_rel = self.current_rel_path().unwrap_or_default();
        if !embed
            && let Some((file_part, heading_part)) = query.split_once('#')
        {
            let file_q = file_part.trim();
            let heading_q = heading_part.trim().to_lowercase();
            if file_q.is_empty() {
                return self
                    .headings
                    .iter()
                    .filter(|h| {
                        !h.title.trim().is_empty() && (heading_q.is_empty()
                            || h.display_title.to_lowercase().contains(&heading_q)
                            || h.title.to_lowercase().contains(&heading_q))
                    })
                    .take(20)
                    .map(|h| WikiLinkCandidate {
                        title: h.display_title.clone(),
                        subtitle: format!(
                            "{} · H{}",
                            crate::i18n::markdown::WIKILINK_CURRENT_DOC_BADGE.get(),
                            h.level
                        ),
                        target_rel: current_rel.clone(),
                        anchor: Some(h.title.clone()),
                        icon: IconName::Heading,
                        is_image: false,
                        is_card: false,
                    })
                    .collect();
            }

            let Some(root) = self.project_root.as_ref() else {
                return Vec::new();
            };
            let file_q_lower = file_q.to_lowercase();
            let best_md = (self.project_files)(cx)
                .iter()
                .map(|file| &file.path)
                .filter(|p| crate::files::is_markdown(p))
                .filter_map(|rel| {
                    let stem = std::path::Path::new(rel)
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    let rel_lower = rel.to_lowercase();
                    let score = if stem == file_q_lower || rel_lower == file_q_lower {
                        0u8
                    } else if stem.starts_with(&file_q_lower) {
                        1
                    } else if stem.contains(&file_q_lower) {
                        2
                    } else if rel_lower.contains(&file_q_lower) {
                        3
                    } else {
                        return None;
                    };
                    Some((score, rel))
                })
                .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.len().cmp(&b.1.len())));

            let Some((_, target_rel)) = best_md else {
                return Vec::new();
            };
            let full = root.join(target_rel);
            let stem = std::path::Path::new(target_rel)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| target_rel.clone());
            let Ok(meta) = std::fs::metadata(&full) else {
                return Vec::new();
            };
            let Ok(modified) = meta.modified() else {
                return Vec::new();
            };
            let mut cache = self.wiki_heading_cache.borrow_mut();
            if cache.as_ref().is_none_or(|(path, time, size, _)| {
                *path != full || *time != modified || *size != meta.len()
            }) {
                let Ok(bytes) = std::fs::read(&full) else {
                    return Vec::new();
                };
                // Use the same titles that the destination editor can navigate to.
                let headings = Self::outline_headings(&String::from_utf8_lossy(&bytes));
                *cache = Some((full, modified, meta.len(), headings));
            }
            return cache.as_ref().unwrap().3.iter()
                .filter(|h| !h.title.trim().is_empty() && (heading_q.is_empty()
                    || h.display_title.to_lowercase().contains(&heading_q)
                    || h.title.to_lowercase().contains(&heading_q)))
                .take(20)
                .map(|h| WikiLinkCandidate {
                    title: h.display_title.clone(),
                    subtitle: format!("{stem} · H{}", h.level),
                    target_rel: target_rel.clone(),
                    anchor: Some(h.title.clone()),
                    icon: IconName::Heading,
                    is_image: false,
                    is_card: false,
                })
                .collect();
        }

        if self.project_root.is_none() {
            return Vec::new();
        }
        let q = query.trim().to_lowercase();
        let mut scored: Vec<_> = (self.project_files)(cx)
            .iter()
            .map(|file| file.path.as_str())
            .filter(|rel| {
                #[cfg(windows)]
                {
                    !rel.eq_ignore_ascii_case(&current_rel)
                }
                #[cfg(not(windows))]
                {
                    *rel != current_rel
                }
            })
            .filter_map(|rel| {
                let is_image = crate::files::is_embeddable_image(rel);
                let is_card = crate::files::is_card_markdown_path(rel);
                if embed && cards_only && !is_card {
                    return None;
                }
                if embed && !is_image && !is_card {
                    return None;
                }
                let is_md = crate::files::is_markdown(rel);
                let path = std::path::Path::new(rel);
                let file_name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(rel);
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(file_name);
                let card_doc = is_card.then(|| self.resolve_card_doc(rel, cx)).flatten();
                let display_title = if let Some(doc) = &card_doc {
                    crate::cards::card_preview_title(&doc.body, stem.strip_suffix(".card").unwrap_or(stem))
                } else if is_card {
                    stem.strip_suffix(".card").unwrap_or(stem).to_owned()
                } else if is_md {
                    stem.to_owned()
                } else {
                    file_name.to_owned()
                };
                let title_lower = display_title.to_lowercase();
                let stem_lower = stem.to_lowercase();
                let name_lower = file_name.to_lowercase();
                let rel_lower = rel.to_lowercase();
                let topics_match = card_doc.as_ref().is_some_and(|doc| {
                    doc.topics
                        .iter()
                        .any(|t| t.to_lowercase().contains(&q))
                });

                let match_rank = if q.is_empty() {
                    0u8
                } else if title_lower == q || stem_lower == q || name_lower == q {
                    0
                } else if title_lower.starts_with(&q)
                    || stem_lower.starts_with(&q)
                    || name_lower.starts_with(&q)
                {
                    1
                } else if title_lower.contains(&q)
                    || stem_lower.contains(&q)
                    || name_lower.contains(&q)
                    || topics_match
                {
                    2
                } else if rel_lower.contains(&q) {
                    3
                } else {
                    return None;
                };
                Some((
                    match_rank,
                    !(is_md || is_card),
                    rel_lower,
                    rel,
                    display_title,
                    is_image,
                    is_card,
                ))
            })
            .collect();

        scored.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
        });
        scored
            .into_iter()
            .take(20)
            .map(|(_, _, _, rel, title, is_image, is_card)| {
                let path = std::path::Path::new(rel);
                let parent = path
                    .parent()
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .unwrap_or_default();
                let subtitle = if is_card {
                    if parent.is_empty() {
                        crate::i18n::cards::EMBED_BADGE.get().to_owned()
                    } else {
                        format!("{} · {parent}", crate::i18n::cards::EMBED_BADGE.get())
                    }
                } else if parent.is_empty() {
                    path
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|e| format!(".{e}"))
                        .unwrap_or_default()
                } else {
                    parent
                };
                WikiLinkCandidate {
                    title,
                    subtitle,
                    target_rel: rel.to_owned(),
                    anchor: None,
                    icon: wikilink_file_icon(rel),
                    is_image,
                    is_card,
                }
            })
            .collect()
    }

    pub(super) fn quick_insert_menu(&self, prefix: &str, cx: &App) -> Option<QuickInsertMenu> {
        if let Some(trigger) = crate::markdown::links::extract_wikilink_trigger(prefix) {
            let cards_only = trigger.embed && self.card_embed_only;
            // Rendering and keyboard navigation reuse the same ranking for a query.
            // Expiration lets an open menu pick up changes to other files.
            let mut cache = self.wiki_menu_cache.borrow_mut();
            if cache.as_ref().is_none_or(
                |(cached_embed, cached_cards_only, cached_query, time, _)| {
                    *cached_embed != trigger.embed
                        || *cached_cards_only != cards_only
                        || *cached_query != trigger.query
                        || time.elapsed() >= std::time::Duration::from_secs(2)
                },
            ) {
                *cache = Some((
                    trigger.embed,
                    cards_only,
                    trigger.query.clone(),
                    std::time::Instant::now(),
                    self.wikilink_candidates(&trigger.query, trigger.embed, cards_only, cx),
                ));
            }
            let items = &cache.as_ref().unwrap().4;
            if !items.is_empty() || cards_only {
                return Some(QuickInsertMenu::WikiLink {
                    token_len: trigger.token_len,
                    query: trigger.query,
                    embed: trigger.embed,
                    cards_only,
                    items: items.clone(),
                });
            }
            return None;
        }
        let (token_len, query, items, recent_count, basic_count) = quick_insert_items(prefix)?;
        if items.is_empty() {
            return None;
        }
        Some(QuickInsertMenu::Slash {
            token_len,
            query,
            items,
            recent_count,
            basic_count,
        })
    }

    pub(super) fn active_quick_insert_menu(&self, cx: &App) -> Option<QuickInsertMenu> {
        if self.source {
            return None;
        }
        let editor = self.visual_editor.read(cx);
        if editor.is_readonly()
            || editor.is_composing()
            || editor.block_kind_at_caret() == Some(BlockKind::CodeBlock)
            || editor.selection_window_bounds().is_some()
        {
            return None;
        }
        let prefix = editor.caret_prefix()?;
        if self.dismissed_slash_prefix.as_deref() == Some(prefix) {
            return None;
        }
        self.quick_insert_menu(prefix, cx)
    }

    pub(super) fn execute_wikilink_insert(
        &mut self,
        candidate: &WikiLinkCandidate,
        mut range: CapturedRange,
        embed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.source {
            return;
        }
        self.card_embed_only = false;
        let current_rel = self.current_rel_path().unwrap_or_default();
        let is_same_file = {
            #[cfg(windows)]
            {
                current_rel.eq_ignore_ascii_case(&candidate.target_rel)
            }
            #[cfg(not(windows))]
            {
                current_rel == candidate.target_rel
            }
        };
        let url = if is_same_file
            && let Some(fragment) = candidate.anchor.as_deref()
                .and_then(crate::markdown::links::format_heading_fragment)
        {
            fragment
        } else {
            crate::markdown::links::format_relative_link_url(
                &current_rel,
                &candidate.target_rel,
                candidate.anchor.as_deref(),
            )
        };
        if embed && candidate.is_embeddable() {
            let markdown = format_wikilink_embed_markdown(
                &candidate.target_rel,
                &candidate.title,
                &url,
                candidate.is_card,
            );
            self.visual_editor.update(cx, |editor, cx| {
                if editor
                    .replace_captured_with_markdown(&mut range, &markdown, cx)
                    .is_ok()
                {
                    editor.focus(window, cx);
                }
            });
        } else {
            self.visual_editor.update(cx, |editor, cx| {
                if editor
                    .replace_captured_with_link(&mut range, &candidate.title, &url, cx)
                    .is_ok()
                {
                    editor.focus(window, cx);
                }
            });
        }
        cx.notify();
    }

    pub(super) fn scroll_slash_item_into_view(&self, index: usize) {
        let item_h = 38.0;
        let viewport_h = 320.0;
        let top_y = index as f32 * item_h;
        let bottom_y = top_y + item_h;
        let current_scroll = f32::from(-self.slash_scroll.offset().y).max(0.0);

        if top_y < current_scroll {
            let target = top_y.max(0.0);
            self.slash_scroll.set_offset(point(px(0.), px(-target)));
        } else if bottom_y > current_scroll + viewport_h {
            let target = bottom_y - viewport_h + 4.0;
            self.slash_scroll.set_offset(point(px(0.), px(-target)));
        }
    }

    pub(super) fn execute_slash_command(
        &mut self,
        cmd_id: &str,
        token_len: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let replacement = if cmd_id == "emoji" {
            Some(":")
        } else if cmd_id == "card" {
            self.card_embed_only = true;
            self.wiki_menu_cache.get_mut().take();
            Some("![[")
        } else {
            emoji::ITEMS.iter().find(|item| item.id == cmd_id).map(|item| item.hint)
        };
        if let Some(replacement) = replacement {
            // Replace the search token in one edit: Undo restores it, and UTF-8
            // byte lengths stay aligned even for Chinese queries and joined emoji.
            self.visual_editor.update(cx, |editor, cx| {
                if let Ok(mut range) = editor.capture_suffix(token_len) {
                    let _ = editor.replace_captured(&mut range, replacement, cx);
                }
                editor.focus(window, cx);
            });
            cx.notify();
            return;
        }
        let fallback_bounds = (cmd_id == "link")
            .then(|| self.visual_editor.read(cx).caret_window_bounds())
            .flatten();
        self.visual_editor.update(cx, |editor, cx| {
            if let Ok(mut range) = editor.capture_suffix(token_len) {
                let _ = editor.replace_captured(&mut range, "", cx);
            }
        });
        record_slash_recent(cmd_id);
        match cmd_id {
            "text" => self.run_command(EditorCommand::TurnInto(BlockTurnTarget::Paragraph), cx),
            "h1" => self.run_command(
                EditorCommand::TurnInto(BlockTurnTarget::Heading { level: 1 }),
                cx,
            ),
            "h2" => self.run_command(
                EditorCommand::TurnInto(BlockTurnTarget::Heading { level: 2 }),
                cx,
            ),
            "h3" => self.run_command(
                EditorCommand::TurnInto(BlockTurnTarget::Heading { level: 3 }),
                cx,
            ),
            "h4" => self.run_command(
                EditorCommand::TurnInto(BlockTurnTarget::Heading { level: 4 }),
                cx,
            ),
            "bullet" => self.run_command(EditorCommand::TurnInto(BlockTurnTarget::BulletList), cx),
            "ordered" => self.run_command(EditorCommand::TurnInto(BlockTurnTarget::OrderedList), cx),
            "todo" => self.run_command(EditorCommand::TurnInto(BlockTurnTarget::TaskList), cx),
            "quote" => self.run_command(EditorCommand::TurnInto(BlockTurnTarget::Blockquote), cx),
            "code" => self.run_command(EditorCommand::TurnInto(BlockTurnTarget::CodeBlock), cx),
            "table" => self.run_command(EditorCommand::InsertTable { rows: 3, cols: 3 }, cx),
            "html-table" => self.run_command(EditorCommand::InsertHtmlTable { rows: 3, cols: 3 }, cx),
            "divider" => self.run_command(
                EditorCommand::InsertBlock(BlockKind::HorizontalRule),
                cx,
            ),
            "columns2" => {
                self.visual_editor.update(cx, |editor, cx| {
                    editor.insert_columns(2, cx);
                    editor.focus(window, cx);
                });
            }
            "columns3" => {
                self.visual_editor.update(cx, |editor, cx| {
                    editor.insert_columns(3, cx);
                    editor.focus(window, cx);
                });
            }
            "details" => {
                self.visual_editor.update(cx, |editor, cx| {
                    editor.replace_selected_markdown(crate::i18n::markdown::DETAILS_TEMPLATE.get(), cx);
                    editor.focus(window, cx);
                });
            }
            "math" => {
                self.visual_editor.update(cx, |editor, cx| {
                    editor.replace_selected_markdown("$$\n\\int_a^b f(x)\\,dx\n$$", cx);
                    editor.focus(window, cx);
                });
            }
            "link" => {
                // Defer opening until after replace_captured's SelectionChanged flushes,
                // otherwise SelectionChanged sees !has_selection and clears link_edit.
                let weak_pane = cx.weak_entity();
                window.defer(cx, move |window, cx| {
                    if let Some(pane) = weak_pane.upgrade() {
                        pane.update(cx, |pane, cx| {
                            pane.open_link_edit_at_caret(fallback_bounds, window, cx);
                        });
                    }
                });
                return;
            }
            "image" => self.insert_image(window, cx),
            "new-card" => {
                self.card_embed_only = false;
                cx.emit(MarkdownEvent::CreateCardEmbed {
                    initial_text: String::new(),
                });
                return;
            }
            "bookmark" => {
                self.open_bookmark_popover(window, cx);
                return;
            }
            "tweet" => {
                self.open_tweet_popover(window, cx);
                return;
            }
            _ => {}
        }
        let visual_editor = self.visual_editor.clone();
        window.defer(cx, move |window, cx| {
            visual_editor.update(cx, |editor, cx| editor.focus(window, cx));
        });
        cx.notify();
    }


    pub(super) fn render_slash_menu(
        &self,
        pane_origin: Point<Pixels>,
        pane_size: Size<Pixels>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.active_quick_insert_menu(cx)?;
        let caret = self.visual_editor.read(cx).caret_window_bounds()?;
        let item_count = menu.len();
        let active_ix = self.slash_index.min(item_count.saturating_sub(1));
        let palette = crate::theme::palette();
        let text_fg = gpui_kit::rgb(palette.text);
        let muted_fg = gpui_kit::rgb(palette.muted);
        let hover_bg = gpui_kit::rgb(palette.hover);
        let pressed_bg = gpui_kit::rgb(palette.pressed);
        let selection_bg = gpui_kit::rgb(palette.selection);
        let divider_bg = palette.divider();

        let is_wikilink = matches!(menu, QuickInsertMenu::WikiLink { .. });
        let create_card_footer: Option<(usize, String)> = match &menu {
            QuickInsertMenu::WikiLink {
                token_len,
                query,
                embed: true,
                ..
            } => Some((*token_len, query.clone())),
            _ => None,
        };
        let menu_w = if is_wikilink { px(336.) } else { px(288.) };
        let rel_x = (caret.origin.x - pane_origin.x)
            .max(SPACING.inset_surface)
            .min(
                (pane_size.width - menu_w - SPACING.inset_surface)
                    .max(SPACING.inset_surface),
            );
        let below_y = caret.bottom() - pane_origin.y + SPACING.stack_tight;

        let (header_label, rows): (Option<String>, Vec<AnyElement>) = match menu {
            QuickInsertMenu::Slash {
                token_len,
                query,
                items,
                recent_count,
                basic_count,
            } => {
                let is_grouped = query.is_empty();
                let header = if let Some(q) = query.strip_prefix(':') {
                    (!q.is_empty()).then(|| crate::i18n::markdown::emoji_header_query(q))
                } else if query.is_empty() {
                    None
                } else {
                    Some(crate::i18n::markdown::slash_header_query(&query))
                };
                let mut rows: Vec<AnyElement> = Vec::with_capacity(items.len() + 6);
                let section_label = move |label: &'static str| -> AnyElement {
                    div()
                        .px(SPACING.inset)
                        .pt(SPACING.inline_tight)
                        .pb(SPACING.inline_tight)
                        .text_size(px(11.))
                        .text_color(muted_fg)
                        .child(label)
                        .into_any_element()
                };
                let section_divider = move || -> AnyElement {
                    div()
                        .my(SPACING.inline_tight)
                        .mx(SPACING.inline)
                        .h(px(1.))
                        .bg(divider_bg)
                        .into_any_element()
                };
                for (ix, cmd) in items.into_iter().enumerate() {
                    if is_grouped {
                        if recent_count > 0 && ix == 0 {
                            rows.push(section_label(crate::i18n::markdown::SLASH_SECTION_RECENT.get()));
                        }
                        if ix == recent_count {
                            if recent_count > 0 {
                                rows.push(section_divider());
                            }
                            rows.push(section_label(crate::i18n::markdown::SLASH_SECTION_BASIC.get()));
                        }
                        if ix == recent_count + basic_count {
                            rows.push(section_divider());
                            rows.push(section_label(crate::i18n::markdown::SLASH_SECTION_MEDIA.get()));
                        }
                    }
                    let cmd_id = cmd.id;
                    let selected = ix == active_ix;
                    rows.push(
                        div()
                            .id(SharedString::from(format!("slash-item-{ix}-{cmd_id}")))
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(SPACING.inset)
                            .h(px(36.))
                            .rounded(RADIUS.control)
                            .cursor_pointer()
                            .when(selected, |s| {
                                s.bg(selection_bg).active(move |a| a.bg(pressed_bg))
                            })
                            .when(!selected, |s| {
                                s.hover(move |h| h.bg(hover_bg))
                                    .active(move |a| a.bg(pressed_bg))
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .child(
                                        div()
                                            .w(px(20.))
                                            .h(px(20.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(if selected { text_fg } else { muted_fg })
                                            .child(if cmd.id.starts_with("emoji:") {
                                                div()
                                                    .font_family("Segoe UI Emoji")
                                                    .text_size(px(16.))
                                                    .child(cmd.hint)
                                                    .into_any_element()
                                            } else if cmd.id == "emoji" {
                                                svg()
                                                    .path("icons/folio-smile.svg")
                                                    .w(px(15.))
                                                    .h(px(15.))
                                                    .text_color(if selected { text_fg } else { muted_fg })
                                                    .into_any_element()
                                            } else if cmd.id == "tweet" {
                                                svg()
                                                    .path("icons/folio-x.svg")
                                                    .w(px(14.))
                                                    .h(px(14.))
                                                    .text_color(if selected { text_fg } else { muted_fg })
                                                    .into_any_element()
                                            } else {
                                                crate::ui::icon(cmd.icon)
                                                    .w(px(15.))
                                                    .h(px(15.))
                                                    .into_any_element()
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .text_color(text_fg)
                                            .child(slash_command_title(cmd)),
                                    ),
                            )
                            .when_some(
                                cmd.id
                                    .strip_prefix("emoji:")
                                    .or_else(|| (!cmd.hint.is_empty()).then_some(cmd.hint)),
                                |row, badge| {
                                    row.child(
                                        div()
                                            .text_size(px(11.))
                                            .font_family("Consolas")
                                            .min_w(px(24.))
                                            .px(SPACING.inset_compact)
                                            .py(SPACING.inline_tight)
                                            .rounded_full()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .bg(if selected { pressed_bg } else { hover_bg })
                                            .text_color(if selected { text_fg } else { muted_fg })
                                            .child(badge),
                                    )
                                },
                            )
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.execute_slash_command(cmd_id, token_len, window, cx);
                            }))
                            .into_any_element(),
                    );
                }
                (header, rows)
            }
            QuickInsertMenu::WikiLink {
                token_len,
                query,
                embed,
                cards_only,
                items,
            } => {
                let range = self.visual_editor.read(cx).capture_suffix(token_len).ok()?;
                let header = if embed {
                    Some(crate::i18n::markdown::wikilink_embed_header_query(&query, cards_only))
                } else {
                    (!query.is_empty())
                        .then(|| crate::i18n::markdown::wikilink_header_query(&query))
                };
                let rows = items
                    .into_iter()
                    .enumerate()
                    .map(|(ix, item)| {
                        let selected = ix == active_ix;
                        let candidate = item.clone();
                        let alt_candidate = item.clone();
                        let range = range.clone();
                        let alt_range = range.clone();
                        let is_embeddable = item.is_embeddable();
                        let default_embed = embed && is_embeddable;
                        let alt_embed = !default_embed;
                        let alt_icon = if alt_embed {
                            if item.is_card {
                                IconName::StickyNote
                            } else {
                                IconName::Image
                            }
                        } else {
                            IconName::Link
                        };
                        let alt_tooltip = if alt_embed {
                            if item.is_card {
                                crate::i18n::cards::WIKILINK_EMBED_CARD_TOOLTIP.get()
                            } else {
                                crate::i18n::markdown::WIKILINK_EMBED_IMAGE_TOOLTIP.get()
                            }
                        } else {
                            crate::i18n::markdown::WIKILINK_INSERT_LINK_TOOLTIP.get()
                        };
                        div()
                            .id(("wikilink-item", ix))
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .px(SPACING.inset)
                            .h(px(36.))
                            .rounded(RADIUS.control)
                            .cursor_pointer()
                            .when(selected, |s| {
                                s.bg(selection_bg).active(move |a| a.bg(pressed_bg))
                            })
                            .when(!selected, |s| {
                                s.hover(move |h| h.bg(hover_bg))
                                    .active(move |a| a.bg(pressed_bg))
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .w(px(18.))
                                            .h(px(18.))
                                            .flex_shrink_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(if selected { text_fg } else { muted_fg })
                                            .child(
                                                crate::ui::icon(item.icon)
                                                    .w(px(14.))
                                                    .h(px(14.)),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_size(px(13.))
                                            .text_color(text_fg)
                                            .child(item.title),
                                    ),
                            )
                            .when(!item.subtitle.is_empty(), |row| {
                                row.child(
                                    div()
                                        .max_w(px(120.))
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .text_size(px(11.))
                                        .px(SPACING.inset_compact)
                                        .py(SPACING.inline_tight)
                                        .rounded(RADIUS.chip)
                                        .bg(if selected { pressed_bg } else { hover_bg })
                                        .text_color(if selected { text_fg } else { muted_fg })
                                        .child(item.subtitle),
                                )
                            })
                            .when(is_embeddable, |row| {
                                row.child(
                                    div()
                                        .id(("wikilink-alt-action", ix))
                                        .w(px(24.))
                                        .h(px(24.))
                                        .flex_shrink_0()
                                        .rounded(RADIUS.control)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(if selected { text_fg } else { muted_fg })
                                        .hover(move |h| h.bg(pressed_bg).text_color(text_fg))
                                        .folio_tooltip("md-wikilink-alt", alt_tooltip)
                                        .child(
                                            crate::ui::icon(alt_icon)
                                                .w(px(13.))
                                                .h(px(13.)),
                                        )
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                            cx.stop_propagation()
                                        })
                                        .on_click(cx.listener(move |pane, _, window, cx| {
                                            cx.stop_propagation();
                                            pane.execute_wikilink_insert(
                                                &alt_candidate,
                                                alt_range.clone(),
                                                alt_embed,
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                            })
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |pane, _, window, cx| {
                                pane.execute_wikilink_insert(
                                    &candidate,
                                    range.clone(),
                                    default_embed,
                                    window,
                                    cx,
                                );
                            }))
                            .into_any_element()
                    })
                    .collect();
                (header, rows)
            }
        };

        let header_h = if header_label.is_none() { 12. } else { 42. };
        let footer_h = if create_card_footer.is_some() { 42. } else { 0. };
        let menu_h = px((item_count.min(8) as f32) * 38. + header_h + footer_h);
        let rel_y = if below_y + menu_h > pane_size.height && caret.origin.y - pane_origin.y > menu_h
        {
            caret.origin.y - pane_origin.y - menu_h - SPACING.stack_tight
        } else {
            below_y
        };
        let accent_fg = gpui_kit::rgb(palette.accent);

        let slash_card = crate::ui::popover_card("md-slash-menu")
            .w(menu_w)
            // 4px popover padding keeps inner menu rows concentric: 12 - 4 = 8.
            .p(SPACING.inline_tight)
            .rounded(RADIUS.card)
            .flex()
            .flex_col()
            .gap(SPACING.inline_tight)
            .on_hover(cx.listener(|pane, hovered: &bool, _, _| {
                pane.slash_menu_hovered = *hovered;
            }))
            .when_some(header_label, |el, label| {
                el.child(
                    div()
                        .px(SPACING.inset)
                        .pt(SPACING.inline_tight)
                        .pb(SPACING.inline)
                        .border_b_1()
                        .border_color(divider_bg)
                        .text_size(px(11.))
                        .text_color(muted_fg)
                        .child(label),
                )
            })
            .when(!rows.is_empty(), |el| {
                el.child(
                    div()
                        .relative()
                        .w_full()
                        .child(
                            div()
                                .id("slash-menu-items")
                                .max_h(px(320.))
                                .pr(SPACING.stack_tight)
                                .overflow_y_scroll()
                                .track_scroll(&self.slash_scroll)
                                .on_scroll(cx.listener(|_, _: &ScrollEvent, _, cx| {
                                    cx.stop_propagation();
                                }))
                                .flex()
                                .flex_col()
                                .gap(SPACING.inline_tight)
                                .children(rows),
                        )
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .child(crate::ui::scrollbar_vertical_popover(&self.slash_scroll)),
                        ),
                )
            })
            .when_some(create_card_footer, |el, (token_len, query)| {
                let label = if query.trim().is_empty() {
                    crate::i18n::markdown::WIKILINK_NEW_CARD_ACTION
                        .get()
                        .to_owned()
                } else {
                    format!(
                        "{}: \"{}\"",
                        crate::i18n::markdown::WIKILINK_NEW_CARD_ACTION.get(),
                        query.trim()
                    )
                };
                el.child(
                    div()
                        .pt(SPACING.inline_tight)
                        .when(item_count > 0, |d| d.border_t_1().border_color(divider_bg))
                        .child(
                            div()
                                .id("wikilink-create-card-action")
                                .flex()
                                .items_center()
                                .gap(SPACING.inline)
                                .px(SPACING.inset)
                                .h(px(34.))
                                .rounded(RADIUS.control)
                                .cursor_pointer()
                                .text_color(accent_fg)
                                .hover(move |h| h.bg(hover_bg))
                                .active(move |a| a.bg(pressed_bg))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |pane, _, _, cx| {
                                    pane.card_embed_only = false;
                                    pane.visual_editor.update(cx, |editor, cx| {
                                        if let Ok(mut range) = editor.capture_suffix(token_len) {
                                            let _ = editor.replace_captured(&mut range, "", cx);
                                        }
                                    });
                                    cx.emit(MarkdownEvent::CreateCardEmbed {
                                        initial_text: query.trim().to_owned(),
                                    });
                                }))
                                .child(crate::ui::icon(IconName::Plus).w(px(14.)).h(px(14.)))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(label),
                                ),
                        ),
                )
            });

        Some(
            deferred(
                div()
                    .absolute()
                    .left(rel_x)
                    .top(rel_y)
                    .child(crate::ui::popover_enter(
                        slash_card,
                        "md-slash-menu-pop",
                        crate::ui::PopoverDirection::Down,
                    )),
            )
            .into_any_element(),
        )
    }
}
