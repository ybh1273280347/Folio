//! Markdown link extraction, path-relocation rewriting, and SQLite backlink index.
//!
//! Uses `.folio/metadata.sqlite3` alongside `canvas_links` so Markdown cross-references
//! and asset links can be queried as backlinks and automatically refactored when files
//! or folders are renamed or moved inside the workspace.

use crate::files::{self, remap_project_path, remap_project_path_by};
use markdown::mdast::Node;
use rusqlite::{Connection, TransactionBehavior, params};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[derive(Debug, PartialEq, Eq)]
pub enum MarkdownLinkTarget {
    External(String),
    Local {
        path: PathBuf,
        anchor: Option<String>,
    },
    Invalid(String),
}

pub fn classify_markdown_link(
    source_file: &Path,
    workspace_root: Option<&Path>,
    raw_url: &str,
) -> MarkdownLinkTarget {
    classify_link_from_dir(source_file.parent().unwrap_or_else(|| Path::new(".")), workspace_root, raw_url)
}

pub(crate) fn classify_link_from_dir(
    directory: &Path,
    workspace_root: Option<&Path>,
    raw_url: &str,
) -> MarkdownLinkTarget {
    let raw = raw_url.trim();
    if raw.is_empty() {
        return MarkdownLinkTarget::Invalid(crate::i18n::workspace::ERR_EMPTY_LINK.get().to_owned());
    }
    if let Ok(parsed) = url::Url::parse(raw) {
        if parsed.scheme().eq_ignore_ascii_case("file") {
            return match parsed.to_file_path() {
                Ok(path) => MarkdownLinkTarget::Local {
                    path,
                    anchor: parsed.fragment().map(str::to_owned),
                },
                Err(()) => MarkdownLinkTarget::Invalid(
                    crate::i18n::workspace::err_resolve_local_link(raw),
                ),
            };
        }
        // Ignore 1-character schemes so Windows drive paths like `C:\...` stay local.
        if parsed.scheme().len() > 1 {
            return MarkdownLinkTarget::External(raw.to_owned());
        }
    }
    let (path_part, anchor) = match raw.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment.to_owned())),
        None => (raw, None),
    };
    let decoded = files::percent_decode(path_part);
    if decoded.is_empty() {
        return MarkdownLinkTarget::Invalid(crate::i18n::workspace::err_invalid_link(raw));
    }
    let candidate = if let Some(ws_rel) = decoded.strip_prefix('/')
        && !ws_rel.starts_with('/')
        && let Some(root) = workspace_root
    {
        let from_root = root.join(ws_rel);
        if from_root.exists() {
            from_root
        } else {
            directory.join(&decoded)
        }
    } else {
        let path = PathBuf::from(&decoded);
        if path.is_absolute() {
            path
        } else {
            directory.join(path)
        }
    };
    MarkdownLinkTarget::Local {
        path: candidate,
        anchor,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkdownLinkKind {
    Link,
    Image,
    Definition,
}

impl MarkdownLinkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Link => "link",
            Self::Image => "image",
            Self::Definition => "definition",
        }
    }

    fn from_str(value: &str) -> Self {
        match value {
            "image" => Self::Image,
            "definition" => Self::Definition,
            _ => Self::Link,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedMarkdownLink {
    pub target_path: String,
    pub anchor: Option<String>,
    pub label: String,
    pub line: usize,
    pub kind: MarkdownLinkKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownBacklink {
    pub source_path: String,
    pub target_path: String,
    pub anchor: Option<String>,
    pub label: String,
    pub line: usize,
    pub kind: MarkdownLinkKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PathStyle {
    RootRelative,
    DotRelative,
    Relative,
}

#[derive(Debug)]
struct LocatedLink {
    node_start: usize,
    dest_start: usize,
    dest_end: usize,
    angle_bracketed: bool,
    url: String,
    label: String,
    line: usize,
    kind: MarkdownLinkKind,
}

/// Resolve a project-local Markdown link or embed URL relative to `source_path`
/// into a normalized project-relative path (forward slashes, percent-decoded).
pub fn resolve_local_markdown_target(source_path: &str, url: &str) -> Option<String> {
    parse_local_target(&normalize_slash(source_path), url).map(|parsed| parsed.target_path)
}

pub(super) fn markdown_parse_options() -> markdown::ParseOptions {
    let mut opts = markdown::ParseOptions::gfm();
    opts.constructs.math_text = true;
    opts.constructs.math_flow = true;
    opts
}

/// Extracts all project-internal Markdown links, images, and link definitions from `text`.
pub fn extract_markdown_links(source_path: &str, text: &str) -> Vec<ExtractedMarkdownLink> {
    let source_path = normalize_slash(source_path);
    let mut out = Vec::new();
    for located in collect_located_links(text) {
        let Some(parsed) = parse_local_target(&source_path, &located.url) else {
            continue;
        };
        out.push(ExtractedMarkdownLink {
            target_path: parsed.target_path,
            anchor: parsed.anchor,
            label: located.label,
            line: located.line,
            kind: located.kind,
        });
    }
    out
}

/// Rewrites all affected project-internal links in `text` after a rename or move.
///
/// `old_source_path` is where the Markdown file lived before `moves`; `new_source_path` is
/// where it lives now. Returns `Some((updated_text, replaced_count))` only when at least one
/// link destination actually changed.
pub fn rewrite_markdown_links(
    text: &str,
    old_source_path: &str,
    new_source_path: &str,
    moves: &[(String, String)],
    is_folder: bool,
) -> Option<(String, usize)> {
    if moves.is_empty() {
        return None;
    }
    let old_source = normalize_slash(old_source_path);
    let new_source = normalize_slash(new_source_path);
    let source_dir_changed = parent_dir(&old_source) != parent_dir(&new_source);

    let located = collect_located_links(text);
    let mut edits: Vec<(usize, usize, String)> = Vec::new();

    for item in located {
        let Some(parsed) = parse_local_target(&old_source, &item.url) else {
            continue;
        };
        let remapped_target = remap_rel_path_compat(&parsed.target_path, moves, is_folder);
        let target_changed = remapped_target.is_some();
        if !target_changed && (!source_dir_changed || parsed.style == PathStyle::RootRelative) {
            continue;
        }
        let next_target = remapped_target.as_deref().unwrap_or(&parsed.target_path);
        // A co-moved relative target can still resolve correctly with its original spelling.
        if parse_local_target(&new_source, &item.url)
            .is_some_and(|current| current.target_path == next_target)
        {
            continue;
        }
        let next_path = match parsed.style {
            PathStyle::RootRelative => format!("/{next_target}"),
            PathStyle::DotRelative => {
                let rel = relative_path(parent_dir(&new_source), next_target);
                if rel.starts_with("../") || rel.starts_with("./") {
                    rel
                } else {
                    format!("./{rel}")
                }
            }
            PathStyle::Relative => relative_path(parent_dir(&new_source), next_target),
        };
        let formatted_path = encode_destination(&next_path, item.angle_bracketed, false);
        let replacement = match &parsed.anchor {
            Some(anchor) => format!(
                "{formatted_path}#{}",
                encode_destination(anchor, item.angle_bracketed, true)
            ),
            None => formatted_path,
        };
        edits.push((item.dest_start, item.dest_end, replacement));
        // When a `.card.md` note is converted to a regular `.md` note, degrade
        // block card embeds `![alt](old.card.md)` cleanly into standard links `[alt](new.md)`
        // instead of leaving broken image syntax pointing at a regular Markdown file.
        if item.kind == MarkdownLinkKind::Image
            && files::is_card_markdown_path(&parsed.target_path)
            && !files::is_card_markdown_path(next_target)
            && text.as_bytes().get(item.node_start) == Some(&b'!')
        {
            if item.label.trim().is_empty()
                && text.as_bytes().get(item.node_start..item.node_start + 3) == Some(b"![]")
            {
                let stem = std::path::Path::new(next_target)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(next_target);
                edits.push((item.node_start, item.node_start + 3, format!("[{stem}]")));
            } else {
                edits.push((item.node_start, item.node_start + 1, String::new()));
            }
        }
    }

    if edits.is_empty() {
        return None;
    }

    // AST destinations are disjoint, including images nested in link labels.
    // Copy the gaps once so large refactors do not repeatedly shift the rest of the file.
    edits.sort_unstable_by_key(|edit| edit.0);
    let replaced = edits.len();
    let mut updated = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end, replacement) in edits {
        updated.push_str(&text[cursor..start]);
        updated.push_str(&replacement);
        cursor = end;
    }
    updated.push_str(&text[cursor..]);
    Some((updated, replaced))
}

/// Inverse-maps a current path back to its pre-move path if it was part of `moves`.
pub fn reverse_remap_rel_path(
    current_path: &str,
    moves: &[(String, String)],
    is_folder: bool,
) -> Option<String> {
    remap_project_path_by(
        current_path,
        moves.iter().map(|(old, new)| (new.as_str(), old.as_str())),
        is_folder,
        path_eq,
    )
}

/// Markdown links prefer exact matches across the move list. On Windows an
/// authored link with different ASCII casing can still refer to the moved file.
pub fn remap_rel_path_compat(
    path: &str,
    moves: &[(String, String)],
    is_folder: bool,
) -> Option<String> {
    remap_project_path(path, moves, is_folder).or_else(|| {
        if cfg!(windows) {
            remap_project_path_by(
                path,
                moves.iter().map(|(old, new)| (old.as_str(), new.as_str())),
                is_folder,
                str::eq_ignore_ascii_case,
            )
        } else {
            None
        }
    })
}

fn path_eq(a: &str, b: &str) -> bool {
    #[cfg(windows)]
    {
        a.eq_ignore_ascii_case(b)
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn normalize_slash(path: &str) -> String {
    path.replace('\\', "/")
}

fn parent_dir(rel_path: &str) -> &str {
    match rel_path.rfind('/') {
        Some(idx) => &rel_path[..idx],
        None => "",
    }
}

struct ParsedLocalTarget {
    target_path: String,
    anchor: Option<String>,
    style: PathStyle,
}

/// Parses the semantic URL from the Markdown AST. The original destination span
/// is used only for editing, since its escapes and character references are syntax.
fn parse_local_target(source_path: &str, url: &str) -> Option<ParsedLocalTarget> {
    let raw = url.trim();
    if raw.is_empty() || raw.starts_with('#') || raw.starts_with("//") {
        return None;
    }
    if let Ok(parsed) = url::Url::parse(raw) {
        // Skip external schemes (`https://`, `mailto:`, `file://`, `data:`, etc.).
        if parsed.scheme().len() > 1 {
            return None;
        }
    }
    let (raw_path, anchor) = match raw.split_once('#') {
        Some((path, frag)) => (path, Some(frag.to_owned())),
        None => (raw, None),
    };
    let decoded = files::percent_decode(raw_path);
    if decoded.is_empty() {
        return None;
    }
    let normalized = decoded.replace('\\', "/");
    // Skip Windows drive-letter absolute paths like `C:/...`.
    let bytes = normalized.as_bytes();
    if normalized.starts_with("//")
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
    {
        return None;
    }

    let (style, resolved) = if let Some(ws_rel) = normalized.strip_prefix('/') {
        (PathStyle::RootRelative, normalize_lexical("", ws_rel)?)
    } else if normalized.starts_with("./") {
        (
            PathStyle::DotRelative,
            normalize_lexical(parent_dir(source_path), &normalized)?,
        )
    } else {
        (
            PathStyle::Relative,
            normalize_lexical(parent_dir(source_path), &normalized)?,
        )
    };
    Some(ParsedLocalTarget {
        target_path: resolved,
        anchor,
        style,
    })
}

/// Computes a standard Markdown link destination from `source_rel` to `target_rel`,
/// preserving readable UTF-8 paths while percent-encoding spaces and delimiters.
pub fn format_relative_link_url(
    source_rel: &str,
    target_rel: &str,
    anchor: Option<&str>,
) -> String {
    let source_norm = normalize_slash(source_rel);
    let target_norm = normalize_slash(target_rel);
    let rel = relative_path(parent_dir(&source_norm), &target_norm);
    let encoded = encode_destination(&rel, false, false);
    match format_heading_fragment(anchor.unwrap_or_default()) {
        Some(fragment) => format!("{encoded}{fragment}"),
        None => encoded,
    }
}

/// Formats a workspace root-relative Markdown link destination (`/dir/file.md`).
pub fn format_root_link_url(target_rel: &str) -> String {
    let norm = normalize_slash(target_rel);
    let trimmed = norm.trim_start_matches('/');
    format!("/{}", encode_destination(trimmed, false, false))
}

/// A completion starts from the literal heading title, including any percent signs.
pub fn format_heading_fragment(title: &str) -> Option<String> {
    let title = title.trim();
    (!title.is_empty()).then(|| format!("#{}", encode_destination(title, false, false)))
}

/// Parsed `[[query` or `![[query` quick-insert trigger at the end of a caret prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WikiLinkTrigger {
    pub token_len: usize,
    pub query: String,
    pub embed: bool,
}

/// Detects an active `[[query` or `![[query` trigger at the end of `prefix`.
pub fn extract_wikilink_trigger(prefix: &str) -> Option<WikiLinkTrigger> {
    let open_pos = prefix.rfind("[[")?;
    let query = &prefix[open_pos + 2..];
    if query.len() > 80 || query.contains("]]") || query.contains('\n') || query.contains('\r') {
        return None;
    }
    let before = &prefix[..open_pos];
    let embed = if let Some(before_bang) = before.strip_suffix('!') {
        let backslashes = before_bang
            .bytes()
            .rev()
            .take_while(|&b| b == b'\\')
            .count();
        backslashes % 2 == 0
    } else {
        false
    };
    let start = if embed { open_pos - 1 } else { open_pos };
    Some(WikiLinkTrigger {
        token_len: prefix.len() - start,
        query: query.to_owned(),
        embed,
    })
}

fn normalize_lexical(base_dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = base_dir
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    for part in rel.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

fn relative_path(from_dir: &str, target_path: &str) -> String {
    let from_parts: Vec<&str> = from_dir.split('/').filter(|p| !p.is_empty()).collect();
    let target_parts: Vec<&str> = target_path.split('/').filter(|p| !p.is_empty()).collect();

    let mut common = 0usize;
    while common < from_parts.len()
        && common < target_parts.len()
        && path_eq(from_parts[common], target_parts[common])
    {
        common += 1;
    }

    let mut result = Vec::new();
    for _ in common..from_parts.len() {
        result.push("..");
    }
    for part in &target_parts[common..] {
        result.push(*part);
    }
    if result.is_empty() {
        "./".to_owned()
    } else {
        result.join("/")
    }
}

fn encode_destination(path: &str, angle_bracketed: bool, preserve_percent_encoding: bool) -> String {
    let mut out = String::with_capacity(path.len());
    for ch in path.chars() {
        match ch {
            '%' if !preserve_percent_encoding => out.push_str("%25"),
            ' ' if !angle_bracketed => out.push_str("%20"),
            '(' if !angle_bracketed => out.push_str("%28"),
            ')' if !angle_bracketed => out.push_str("%29"),
            '\t' => out.push_str("%09"),
            '\r' => out.push_str("%0D"),
            '\n' => out.push_str("%0A"),
            '#' => out.push_str("%23"),
            '&' => out.push_str("%26"),
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '\\' => out.push_str("%5C"),
            _ => out.push(ch),
        }
    }
    out
}

fn collect_located_links(source: &str) -> Vec<LocatedLink> {
    let Ok(root) = gpui_kit::base::text::editor_host::parse_mdast(source, &markdown_parse_options()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    walk_ast(&root, source, 0, &mut out);
    out
}

fn walk_ast(node: &Node, source: &str, quote_depth: usize, out: &mut Vec<LocatedLink>) {
    let quote_depth = quote_depth + usize::from(matches!(node, Node::Blockquote(_)));
    match node {
        Node::Code(_) | Node::InlineCode(_) | Node::Math(_) | Node::InlineMath(_) => return,
        Node::Link(link) => {
            if let Some(pos) = &link.position
                && let Some(span) = locate_inline_link_dest(source, pos.start.offset, pos.end.offset, &link.children, quote_depth)
            {
                let label = extract_plain_text(node);
                out.push(LocatedLink {
                    node_start: pos.start.offset,
                    dest_start: span.start,
                    dest_end: span.end,
                    angle_bracketed: span.angle_bracketed,
                    url: link.url.clone(),
                    label,
                    line: pos.start.line,
                    kind: MarkdownLinkKind::Link,
                });
            }
            // Still walk children so `[![alt](img.png)](doc.md)` locates the inner image too.
            for child in &link.children {
                walk_ast(child, source, quote_depth, out);
            }
            return;
        }
        Node::Image(image) => {
            if let Some(pos) = &image.position
                && let Some(span) = locate_inline_image_dest(source, pos.start.offset, pos.end.offset, quote_depth)
            {
                out.push(LocatedLink {
                    node_start: pos.start.offset,
                    dest_start: span.start,
                    dest_end: span.end,
                    angle_bracketed: span.angle_bracketed,
                    url: image.url.clone(),
                    label: image.alt.clone(),
                    line: pos.start.line,
                    kind: MarkdownLinkKind::Image,
                });
            }
            return;
        }
        Node::Definition(def) => {
            if let Some(pos) = &def.position
                && let Some(span) = locate_definition_dest(source, pos.start.offset, pos.end.offset, quote_depth)
            {
                let label = def.label.clone().unwrap_or_else(|| def.identifier.clone());
                out.push(LocatedLink {
                    node_start: pos.start.offset,
                    dest_start: span.start,
                    dest_end: span.end,
                    angle_bracketed: span.angle_bracketed,
                    url: def.url.clone(),
                    label,
                    line: pos.start.line,
                    kind: MarkdownLinkKind::Definition,
                });
            }
            return;
        }
        _ => {}
    }

    if let Some(children) = node.children() {
        for child in children {
            walk_ast(child, source, quote_depth, out);
        }
    }
}

fn extract_plain_text(node: &Node) -> String {
    let mut buf = String::new();
    collect_plain_text(node, &mut buf);
    buf.trim().chars().take(80).collect()
}

fn collect_plain_text(node: &Node, out: &mut String) {
    match node {
        Node::Text(t) => out.push_str(&t.value),
        Node::InlineCode(c) => out.push_str(&c.value),
        Node::Image(img) => out.push_str(&img.alt),
        _ => {
            if let Some(children) = node.children() {
                for child in children {
                    collect_plain_text(child, out);
                }
            }
        }
    }
}

struct DestSpan {
    start: usize,
    end: usize,
    angle_bracketed: bool,
}

fn locate_inline_link_dest(
    source: &str,
    start: usize,
    end: usize,
    children: &[Node],
    quote_depth: usize,
) -> Option<DestSpan> {
    let bytes = source.as_bytes();
    if start >= end || end > bytes.len() || bytes[start] != b'[' {
        return None;
    }
    // Start scanning for the closing `]` after the last child node if present.
    let mut i = children
        .last()
        .and_then(|c| c.position())
        .map(|p| p.end.offset)
        .unwrap_or(start + 1)
        .max(start + 1);
    while i < end {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b']' {
            break;
        }
        i += 1;
    }
    if i + 1 >= end || bytes[i] != b']' || bytes[i + 1] != b'(' {
        return None;
    }
    parse_dest_span(source, i + 2, end, true, quote_depth)
}

fn locate_inline_image_dest(source: &str, start: usize, end: usize, quote_depth: usize) -> Option<DestSpan> {
    let bytes = source.as_bytes();
    if start + 2 >= end || end > bytes.len() || bytes[start] != b'!' || bytes[start + 1] != b'[' {
        return None;
    }
    let mut i = start + 2;
    let mut bracket_depth = 1usize;
    while i < end {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        match bytes[i] {
            b'[' => bracket_depth += 1,
            b']' => {
                bracket_depth -= 1;
                if bracket_depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    if i + 1 >= end || bytes[i] != b']' || bytes[i + 1] != b'(' {
        return None;
    }
    parse_dest_span(source, i + 2, end, true, quote_depth)
}

fn locate_definition_dest(source: &str, start: usize, end: usize, quote_depth: usize) -> Option<DestSpan> {
    let bytes = source.as_bytes();
    if start >= end || end > bytes.len() {
        return None;
    }
    let mut i = start;
    while i < end && bytes[i] != b'[' {
        i += 1;
    }
    if i >= end {
        return None;
    }
    i += 1;
    while i < end {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b']' {
            break;
        }
        i += 1;
    }
    if i + 1 >= end || bytes[i] != b']' || bytes[i + 1] != b':' {
        return None;
    }
    parse_dest_span(source, i + 2, end, false, quote_depth)
}

fn parse_dest_span(
    source: &str,
    mut i: usize,
    end: usize,
    inside_parens: bool,
    quote_depth: usize,
) -> Option<DestSpan> {
    let bytes = source.as_bytes();
    let mut quote_prefix = 0;
    while i < end {
        match bytes[i] {
            b'\r' | b'\n' => quote_prefix = quote_depth,
            b' ' | b'\t' => {}
            // Continuation lines retain their container prefix in the original source.
            b'>' if quote_prefix > 0 => quote_prefix -= 1,
            _ => break,
        }
        i += 1;
    }
    if i >= end {
        return None;
    }
    if bytes[i] == b'<' {
        let dest_start = i + 1;
        let mut j = dest_start;
        while j < end {
            if bytes[j] == b'\\' {
                j += 2;
                continue;
            }
            if bytes[j] == b'>' {
                return Some(DestSpan {
                    start: dest_start,
                    end: j,
                    angle_bracketed: true,
                });
            }
            if bytes[j] == b'\n' || bytes[j] == b'\r' {
                return None;
            }
            j += 1;
        }
        return None;
    }

    let dest_start = i;
    let mut j = i;
    let mut paren_depth = 0usize;
    while j < end {
        let b = bytes[j];
        if b == b'\\' && j + 1 < end {
            j += 2;
            continue;
        }
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            break;
        }
        if inside_parens {
            if b == b'(' {
                paren_depth += 1;
            } else if b == b')' {
                if paren_depth == 0 {
                    break;
                }
                paren_depth -= 1;
            }
        }
        j += 1;
    }
    if j <= dest_start {
        return None;
    }
    Some(DestSpan {
        start: dest_start,
        end: j,
        angle_bracketed: false,
    })
}

// ============================================================================
// SQLite Derived Index (`markdown_links` & `markdown_link_files`)
// ============================================================================

const LINK_INDEX_VERSION: i64 = 1;
const TARGET_COLLATION: &str = if cfg!(windows) { "NOCASE" } else { "BINARY" };

fn ensure_markdown_links_schema(conn: &mut Connection) -> Result<(), String> {
    conn.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS markdown_links (
            source_path TEXT NOT NULL,
            target_path TEXT NOT NULL,
            anchor      TEXT NOT NULL DEFAULT '',
            label       TEXT NOT NULL DEFAULT '',
            line        INTEGER NOT NULL DEFAULT 1,
            link_kind   TEXT NOT NULL DEFAULT 'link',
            trash_id    TEXT NOT NULL DEFAULT ''
        );
        CREATE INDEX IF NOT EXISTS idx_md_links_source ON markdown_links(source_path, trash_id);
        CREATE INDEX IF NOT EXISTS idx_md_links_target ON markdown_links(target_path COLLATE {TARGET_COLLATION}, trash_id);
        CREATE INDEX IF NOT EXISTS idx_md_links_trash ON markdown_links(trash_id);
        CREATE TABLE IF NOT EXISTS markdown_link_files (
            source_path TEXT PRIMARY KEY,
            mtime_ns    INTEGER NOT NULL,
            file_size   INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS markdown_link_index_version (version INTEGER PRIMARY KEY);",
    ))
    .map_err(|e| e.to_string())
}

fn with_links_db<T>(
    db_path: &Path,
    create: bool,
    op: impl FnOnce(&mut Connection) -> Result<T, String>,
) -> Result<Option<T>, String> {
    crate::storage::with_metadata_db(
        db_path,
        create,
        crate::storage::meta_schema::MARKDOWN_LINKS,
        ensure_markdown_links_schema,
        op,
    )
}

fn file_stamp(full_path: &Path) -> Option<(i64, i64)> {
    fs::metadata(full_path).ok().map(metadata_stamp)
}

pub(crate) fn metadata_stamp(meta: fs::Metadata) -> (i64, i64) {
    let size = meta.len() as i64;
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as i64);
    (mtime_ns, size)
}

/// Syncs links for a single saved Markdown file.
pub fn sync_markdown_links(
    db_path: &Path,
    source_path: &str,
    text: &str,
    disk_path: &Path,
) -> Result<(), String> {
    let normalized = normalize_slash(source_path);
    let links = extract_markdown_links(&normalized, text);
    let stamp = file_stamp(disk_path);
    with_links_db(db_path, !links.is_empty() || stamp.is_some(), |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        write_source_links(&tx, &normalized, &links, stamp)?;
        tx.commit().map_err(|e| e.to_string())
    })?;
    Ok(())
}

fn write_source_links(
    tx: &rusqlite::Transaction<'_>,
    source_path: &str,
    links: &[ExtractedMarkdownLink],
    stamp: Option<(i64, i64)>,
) -> Result<(), String> {
    tx.prepare_cached("DELETE FROM markdown_links WHERE source_path = ?1 AND trash_id = ''")
        .and_then(|mut stmt| stmt.execute([source_path]))
        .map_err(|e| e.to_string())?;
    if !links.is_empty() {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO markdown_links (source_path, target_path, anchor, label, line, link_kind, trash_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, '')",
            )
            .map_err(|e| e.to_string())?;
        for link in links {
            stmt.execute(params![
                source_path,
                link.target_path,
                link.anchor.as_deref().unwrap_or(""),
                link.label,
                link.line as i64,
                link.kind.as_str(),
            ])
            .map_err(|e| e.to_string())?;
        }
    }
    if let Some((mtime_ns, file_size)) = stamp {
        tx.prepare_cached(
            "INSERT INTO markdown_link_files (source_path, mtime_ns, file_size)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(source_path) DO UPDATE SET mtime_ns = excluded.mtime_ns, file_size = excluded.file_size",
        )
        .and_then(|mut stmt| stmt.execute(params![source_path, mtime_ns, file_size]))
        .map_err(|e| e.to_string())?;
    } else {
        tx.execute("DELETE FROM markdown_link_files WHERE source_path = ?1", [source_path])
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Incrementally synchronizes all `.md` files in a project using `(mtime_ns, file_size)` stamps.
pub fn sync_project_markdown_links(
    db_path: &Path,
    project_root: &Path,
    md_rel_paths: &[String],
) -> Result<(), String> {
    let stamps = md_rel_paths.iter().map(|path| {
        let rel = normalize_slash(path);
        let stamp = file_stamp(&project_root.join(&rel));
        (rel, stamp)
    }).collect();
    sync_project_markdown_stamps(db_path, project_root, &stamps).map(|_| ())
}

/// Returns whether the backlink view needs refreshing. A missing stamp still
/// denotes a listed source, so a metadata error cannot prune its cached rows.
pub(crate) fn sync_project_markdown_stamps(
    db_path: &Path,
    project_root: &Path,
    stamps: &BTreeMap<String, Option<(i64, i64)>>,
) -> Result<bool, String> {
    if stamps.is_empty() && !db_path.exists() {
        return Ok(false);
    }
    let Some((version_matches, cached, stale)) = with_links_db(db_path, !stamps.is_empty(), |conn| {
        // Stamps from older extraction rules cannot validate the current derived rows.
        let version_matches = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM markdown_link_index_version WHERE version = ?1)",
                [LINK_INDEX_VERSION],
                |row| row.get::<_, bool>(0),
            )
            .map_err(|e| e.to_string())?;
        let cached: BTreeMap<String, (i64, i64)> = {
            let mut stmt = conn
                .prepare_cached("SELECT source_path, mtime_ns, file_size FROM markdown_link_files")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        (row.get::<_, i64>(1)?, row.get::<_, i64>(2)?),
                    ))
                })
                .map_err(|e| e.to_string())?;
            rows.collect::<rusqlite::Result<_>>()
                .map_err(|e| e.to_string())?
        };
        let mut stale: BTreeSet<_> = cached
            .keys()
            .filter(|path| !stamps.contains_key(*path))
            .cloned()
            .collect();
        if !version_matches {
            // Early releases could write unstamped draft rows. Remove missing sources too.
            let mut stmt = conn
                .prepare("SELECT DISTINCT source_path FROM markdown_links WHERE trash_id = ''")
                .map_err(|e| e.to_string())?;
            let sources = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            for source in sources {
                let source = source.map_err(|e| e.to_string())?;
                if !stamps.contains_key(&source) {
                    stale.insert(source);
                }
            }
        }
        Ok((version_matches, cached, stale))
    })? else {
        return Ok(false);
    };

    // Perform filesystem reads and Markdown link extraction outside the DB lock.
    let mut to_update = Vec::new();
    let mut read_error = None;
    for (rel, &stamp) in stamps {
        let Some(stamp) = stamp else {
            continue;
        };
        if version_matches && cached.get(rel) == Some(&stamp) {
            continue;
        }
        let full = project_root.join(rel);
        match fs::read(&full) {
            Ok(bytes) => to_update.push((
                rel,
                extract_markdown_links(rel, &String::from_utf8_lossy(&bytes)),
                stamp,
            )),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                read_error.get_or_insert_with(|| format!("{}: {error}", full.display()));
            }
        }
    }

    if stale.is_empty() && to_update.is_empty() && version_matches {
        return read_error.map_or(Ok(false), Err);
    }

    // Bound time holding the shared metadata writer lock across batches.
    for batch in to_update.chunks(128) {
        with_links_db(db_path, true, |conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            for (rel, links, stamp) in batch {
                if file_stamp(&project_root.join(rel)) == Some(*stamp) {
                    write_source_links(&tx, rel, links, Some(*stamp))?;
                }
            }
            tx.commit().map_err(|e| e.to_string())
        })?;
    }
    let stale = stale.into_iter().collect::<Vec<_>>();
    for batch in stale.chunks(128) {
        with_links_db(db_path, false, |conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            for rel in batch {
                if project_root.join(rel).is_file() {
                    continue;
                }
                tx.execute(
                    "DELETE FROM markdown_links WHERE source_path = ?1 AND trash_id = ''",
                    [rel],
                )
                .map_err(|e| e.to_string())?;
                tx.execute("DELETE FROM markdown_link_files WHERE source_path = ?1", [rel])
                    .map_err(|e| e.to_string())?;
            }
            tx.commit().map_err(|e| e.to_string())
        })?;
    }
    if !version_matches && read_error.is_none() {
        with_links_db(db_path, true, |conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            tx.execute("DELETE FROM markdown_link_index_version", [])
                .map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT INTO markdown_link_index_version (version) VALUES (?1)",
                [LINK_INDEX_VERSION],
            )
            .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())
        })?;
    }
    read_error.map_or(Ok(true), Err)
}

pub fn remove_markdown_links(db_path: &Path, source_path: &str) -> Result<(), String> {
    let normalized = normalize_slash(source_path);
    with_links_db(db_path, false, |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM markdown_links WHERE source_path = ?1 AND trash_id = ''",
            [&normalized],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM markdown_link_files WHERE source_path = ?1",
            [&normalized],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    })?;
    Ok(())
}

pub fn trash_markdown_links(db_path: &Path, source_path: &str, trash_id: &str) -> Result<(), String> {
    let normalized = normalize_slash(source_path);
    with_links_db(db_path, false, |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        tx.execute(
            "UPDATE markdown_links SET trash_id = ?1 WHERE source_path = ?2 AND trash_id = ''",
            params![trash_id, normalized],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM markdown_link_files WHERE source_path = ?1",
            [&normalized],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    })?;
    Ok(())
}

pub fn restore_markdown_links(
    db_path: &Path,
    trash_id: &str,
    target_rel_path: &str,
    target_file: &Path,
) -> Result<(), String> {
    // Relative targets follow the restored file's actual directory and payload.
    let source = normalize_slash(target_rel_path);
    let stamp = file_stamp(target_file);
    let bytes = fs::read(target_file).map_err(|e| e.to_string())?;
    let links = extract_markdown_links(&source, &String::from_utf8_lossy(&bytes));
    with_links_db(db_path, true, |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM markdown_links WHERE trash_id = ?1", [trash_id])
            .map_err(|e| e.to_string())?;
        write_source_links(&tx, &source, &links, stamp)?;
        tx.commit().map_err(|e| e.to_string())
    })?;
    Ok(())
}

pub fn purge_trashed_markdown_links(db_path: &Path, trash_id: &str) -> Result<(), String> {
    with_links_db(db_path, false, |conn| {
        conn.prepare_cached("DELETE FROM markdown_links WHERE trash_id = ?1")
            .and_then(|mut stmt| stmt.execute([trash_id]))
            .map_err(|e| e.to_string())?;
        Ok(())
    })?;
    Ok(())
}

/// Returns all active Markdown files that reference any path affected by `moves`.
pub fn sources_referencing_moves(
    db_path: &Path,
    moves: &[(String, String)],
    is_folder: bool,
) -> Result<Vec<String>, String> {
    if moves.is_empty() {
        return Ok(Vec::new());
    }
    let res = with_links_db(db_path, false, |conn| {
        let mut exact = conn
            .prepare_cached(&format!(
                "SELECT DISTINCT source_path FROM markdown_links
                 WHERE target_path = ?1 COLLATE {TARGET_COLLATION} AND trash_id = ''",
            ))
            .map_err(|e| e.to_string())?;
        let mut descendants = conn
            .prepare_cached(&format!(
                "SELECT DISTINCT source_path FROM markdown_links
                 WHERE target_path COLLATE {TARGET_COLLATION} >= ?1
                   AND target_path COLLATE {TARGET_COLLATION} < ?2 AND trash_id = ''",
            ))
            .map_err(|e| e.to_string())?;
        let mut matched = BTreeSet::new();
        for (old, _) in moves {
            let old = normalize_slash(old);
            let rows = exact
                .query_map([&old], |row| row.get(0))
                .map_err(|e| e.to_string())?;
            for row in rows {
                matched.insert(row.map_err(|e| e.to_string())?);
            }
            if is_folder {
                // '/' and '0' are adjacent, so the indexed range contains only this folder's children.
                let rows = descendants
                    .query_map([format!("{old}/"), format!("{old}0")], |row| row.get(0))
                    .map_err(|e| e.to_string())?;
                for row in rows {
                    matched.insert(row.map_err(|e| e.to_string())?);
                }
            }
        }
        Ok(matched.into_iter().collect())
    })?;
    Ok(res.unwrap_or_default())
}

/// Drops old source keys before the workspace re-indexes moved files at their new locations.
pub fn remove_relocated_sources(
    db_path: &Path,
    moves: &[(String, String)],
    is_folder: bool,
) -> Result<(), String> {
    if moves.is_empty() {
        return Ok(());
    }
    with_links_db(db_path, false, |conn| {
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;

        for (old, _) in moves {
            let old = normalize_slash(old);
            let lower = is_folder.then(|| format!("{old}/"));
            let upper = is_folder.then(|| format!("{old}0"));
            tx.execute(
                "DELETE FROM markdown_links WHERE trash_id = ''
                 AND (source_path = ?1 OR (source_path >= ?2 AND source_path < ?3))",
                params![old, lower, upper],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "DELETE FROM markdown_link_files
                 WHERE source_path = ?1 OR (source_path >= ?2 AND source_path < ?3)",
                params![old, lower, upper],
            )
            .map_err(|e| e.to_string())?;
        }

        tx.commit().map_err(|e| e.to_string())
    })?;
    Ok(())
}

/// Stream source, target, label, line, and kind from the caller's graph snapshot.
pub(crate) fn visit_active_links(
    conn: &Connection,
    mut visit: impl FnMut(String, String, String, usize, MarkdownLinkKind),
) -> rusqlite::Result<()> {
    if !crate::storage::metadata_has_table(conn, "markdown_links")? {
        return Ok(());
    }
    let mut stmt = conn.prepare(
        "SELECT source_path, target_path, label, line, link_kind FROM markdown_links WHERE trash_id = ''",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let kind: String = row.get(4)?;
        visit(
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get::<_, i64>(3)?.max(1) as usize,
            MarkdownLinkKind::from_str(&kind),
        );
    }
    Ok(())
}

/// Queries all active Markdown backlinks pointing to `target_path` (excluding self-links).
pub fn backlinks_for(db_path: &Path, target_path: &str) -> Result<Vec<MarkdownBacklink>, String> {
    let normalized = normalize_slash(target_path);
    let res = with_links_db(db_path, false, |conn| {
        let query = format!(
            "SELECT source_path, target_path, anchor, label, line, link_kind
             FROM markdown_links
             WHERE target_path = ?1 COLLATE {TARGET_COLLATION} AND trash_id = ''
             ORDER BY source_path, line"
        );
        let mut stmt = conn.prepare_cached(&query).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([&normalized], |row| {
                let anchor_raw: String = row.get(2)?;
                let kind_raw: String = row.get(5)?;
                Ok(MarkdownBacklink {
                    source_path: row.get(0)?,
                    target_path: row.get(1)?,
                    anchor: (!anchor_raw.is_empty()).then_some(anchor_raw),
                    label: row.get(3)?,
                    line: row.get::<_, i64>(4)?.max(1) as usize,
                    kind: MarkdownLinkKind::from_str(&kind_raw),
                })
            })
            .map_err(|e| e.to_string())?;
        let mut links = rows
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        links.retain(|link| !path_eq(&link.source_path, &normalized));
        Ok(links)
    })?;
    Ok(res.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_links_images_and_definitions_while_skipping_code_and_math() {
        let doc = r#"# Overview

See [Intro](./intro.md#背景) and ![Arch](../assets/arch%20v1.png "diagram").
Nested: [![Thumb](img/t.png)](guide.md).
Ref: [Spec][spec]

Inline code `[not](a.md)` and math $[x](a.md)$.

```markdown
[fenced](a.md)
![fenced-img](img/t.png)
```

$$
[block-math](a.md)
$$

External: [web](https://example.com/a.md), [mail](mailto:a@b.com), [local](#Overview).

[spec]: <../specs/my spec.md#section-1> "Specification"
"#;

        let links = extract_markdown_links("notes/overview.md", doc);
        let targets: Vec<(&str, Option<&str>, MarkdownLinkKind)> = links
            .iter()
            .map(|l| (l.target_path.as_str(), l.anchor.as_deref(), l.kind))
            .collect();
        assert_eq!(
            targets,
            vec![
                ("notes/intro.md", Some("背景"), MarkdownLinkKind::Link),
                ("assets/arch v1.png", None, MarkdownLinkKind::Image),
                ("notes/guide.md", None, MarkdownLinkKind::Link),
                ("notes/img/t.png", None, MarkdownLinkKind::Image),
                ("specs/my spec.md", Some("section-1"), MarkdownLinkKind::Definition),
            ]
        );
    }

    #[test]
    fn rewrites_inbound_links_preserving_anchors_titles_and_styles() {
        let doc = concat!(
            "Read [Intro](./intro.md#快速%20开始 \"title\") and [Root](/notes/intro.md#sec).\n",
            "Also ![Pic](<../img/my pic.png>) and [ref][r].\n\n",
            "[r]: ./intro.md\n",
        );

        let moves = vec![
            ("notes/intro.md".to_owned(), "docs/getting started.md".to_owned()),
            ("img/my pic.png".to_owned(), "assets/pic v2.png".to_owned()),
        ];
        let (updated, count) =
            rewrite_markdown_links(doc, "notes/index.md", "notes/index.md", &moves, false)
                .expect("should rewrite");

        assert_eq!(count, 4);
        assert_eq!(
            updated,
            concat!(
                "Read [Intro](../docs/getting%20started.md#快速%20开始 \"title\") and [Root](/docs/getting%20started.md#sec).\n",
                "Also ![Pic](<../assets/pic v2.png>) and [ref][r].\n\n",
                "[r]: ../docs/getting%20started.md\n",
            )
        );
    }

    #[test]
    fn rewrites_outbound_links_when_source_moves_across_directories() {
        let doc = concat!(
            "Sibling [B](b.md), dot [C](./c.md), up ![Logo](../assets/logo.png), root [R](/README.md).\n",
            "[Folder](deep), [Project root](..).\n",
        );
        let moves = vec![("notes/a.md".to_owned(), "notes/deep/a.md".to_owned())];
        let (updated, count) =
            rewrite_markdown_links(doc, "notes/a.md", "notes/deep/a.md", &moves, false)
                .expect("should rewrite outbound relative paths");

        assert_eq!(count, 5);
        assert_eq!(
            updated,
            concat!(
                "Sibling [B](../b.md), dot [C](../c.md), up ![Logo](../../assets/logo.png), root [R](/README.md).\n",
                "[Folder](./), [Project root](../..).\n"
            )
        );
    }

    #[test]
    fn folder_move_keeps_internal_sibling_links_unchanged_and_updates_external_links() {
        let doc = "Internal [B](b.md) and external [Root](../README.md) and root-rel [Self](/docs/b.md), [Other](/docs-old/b.md).\n";
        let moves = vec![("docs".to_owned(), "archive/docs".to_owned())];
        let (updated, count) = rewrite_markdown_links(
            doc,
            "docs/a.md",
            "archive/docs/a.md",
            &moves,
            true,
        )
        .expect("should update external and root-relative links");

        assert_eq!(count, 2);
        assert_eq!(
            updated,
            "Internal [B](b.md) and external [Root](../../README.md) and root-rel [Self](/archive/docs/b.md), [Other](/docs-old/b.md).\n"
        );

        let only_internal = "Only [B](b.md) and ![Img](./img.png).\n";
        assert!(
            rewrite_markdown_links(
                only_internal,
                "docs/a.md",
                "archive/docs/a.md",
                &moves,
                true,
            )
            .is_none()
        );
    }

    #[test]
    fn multi_file_move_keeps_co_moved_sibling_links_intact() {
        let doc = "Co-moved [B](b.md) and stayed [C](c.md).\n";
        let moves = vec![
            ("a.md".to_owned(), "sub/a.md".to_owned()),
            ("b.md".to_owned(), "sub/b.md".to_owned()),
        ];
        let (updated, count) =
            rewrite_markdown_links(doc, "a.md", "sub/a.md", &moves, false).unwrap();
        assert_eq!(count, 1);
        assert_eq!(updated, "Co-moved [B](b.md) and stayed [C](../c.md).\n");
    }

    #[test]
    fn rewrites_quoted_link_destinations_without_changing_container_prefix() {
        let doc = "> > [A](\r\n> > <a&amp;b.md#100%25>)\r\n";
        let moves = [("a&b.md".to_owned(), "100%20#完成.md".to_owned())];
        let (updated, count) = rewrite_markdown_links(doc, "index.md", "index.md", &moves, false)
            .unwrap();
        assert_eq!(count, 1);
        assert_eq!(updated, "> > [A](\r\n> > <100%2520%23完成.md#100%25>)\r\n");
        let links = extract_markdown_links("index.md", &updated);
        assert_eq!(links[0].target_path, "100%20#完成.md");
        assert_eq!(links[0].anchor.as_deref(), Some("100%25"));
    }

    #[test]
    fn delayed_scan_preserves_a_newer_save_and_a_new_source() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let db = root.join("metadata.sqlite3");
        let source = root.join("a.md");
        fs::write(&source, "[old](old.md)").unwrap();
        let scan = BTreeMap::from([("a.md".to_owned(), file_stamp(&source))]);
        fs::write(&source, "[saved](saved.md)").unwrap();
        sync_markdown_links(&db, "a.md", "[saved](saved.md)", &source).unwrap();
        let new = root.join("b.md");
        fs::write(&new, "[saved](saved.md)").unwrap();
        sync_markdown_links(&db, "b.md", "[saved](saved.md)", &new).unwrap();
        sync_project_markdown_stamps(&db, root, &scan).unwrap();
        assert_eq!(backlinks_for(&db, "saved.md").unwrap().len(), 2);
        let fresh = BTreeMap::from([
            ("a.md".to_owned(), file_stamp(&source)),
            ("b.md".to_owned(), file_stamp(&new)),
        ]);
        assert!(!sync_project_markdown_stamps(&db, root, &fresh).unwrap());
    }

    #[test]
    fn sqlite_index_sync_backlinks_relocate_and_trash_roundtrip() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let db = root.join(".folio").join("metadata.sqlite3");

        fs::create_dir_all(root.join("notes")).unwrap();
        let a_path = root.join("notes/a.md");
        let b_path = root.join("notes/b.md");
        fs::write(&a_path, "# A\nSee [B](b.md#结论) and [Self](a.md).\n").unwrap();
        fs::write(&b_path, "# B\n").unwrap();

        // Simulate a legacy index that stamped an unsaved draft as the current file.
        sync_markdown_links(&db, "notes/a.md", "[Draft](draft.md)", &a_path).unwrap();
        sync_project_markdown_links(
            &db,
            root,
            &["notes/a.md".to_owned(), "notes/b.md".to_owned()],
        )
        .unwrap();
        assert!(backlinks_for(&db, "notes/draft.md").unwrap().is_empty());

        let backlinks = backlinks_for(&db, "notes/b.md").unwrap();
        assert_eq!(backlinks.len(), 1);
        assert_eq!(backlinks[0].source_path, "notes/a.md");
        assert_eq!(backlinks[0].anchor.as_deref(), Some("结论"));
        assert_eq!(backlinks[0].label, "B");
        assert_eq!(backlinks[0].line, 2);

        // Self-links are excluded from backlinks.
        assert!(backlinks_for(&db, "notes/a.md").unwrap().is_empty());

        // Finding sources referencing a moved target.
        let affected = sources_referencing_moves(
            &db,
            &[("notes/b.md".to_owned(), "notes/b-new.md".to_owned())],
            false,
        )
        .unwrap();
        assert_eq!(affected, vec!["notes/a.md".to_owned()]);

        // Trash hides links; restore brings them back.
        trash_markdown_links(&db, "notes/a.md", "trash-1").unwrap();
        assert!(backlinks_for(&db, "notes/b.md").unwrap().is_empty());

        fs::create_dir_all(root.join("docs")).unwrap();
        let restored = root.join("docs/a-restored.md");
        fs::copy(&a_path, &restored).unwrap();
        restore_markdown_links(&db, "trash-1", "docs/a-restored.md", &restored).unwrap();
        assert!(backlinks_for(&db, "notes/b.md").unwrap().is_empty());
        let after_restore = backlinks_for(&db, "docs/b.md").unwrap();
        assert_eq!(after_restore.len(), 1);
        assert_eq!(after_restore[0].source_path, "docs/a-restored.md");

        // Renaming the source to a non-Markdown file removes its outgoing links.
        remove_relocated_sources(
            &db,
            &[("docs/a-restored.md".to_owned(), "docs/a.txt".to_owned())],
            false,
        )
        .unwrap();
        assert!(backlinks_for(&db, "docs/b.md").unwrap().is_empty());

        // Trash + purge permanently removes records.
        sync_markdown_links(&db, "notes/a.md", "[B](b.md)", &a_path).unwrap();
        trash_markdown_links(&db, "notes/a.md", "trash-2").unwrap();
        purge_trashed_markdown_links(&db, "trash-2").unwrap();
        assert!(backlinks_for(&db, "notes/b.md").unwrap().is_empty());
    }

    #[test]
    fn wikilink_query_and_url_formatting() {
        assert_eq!(
            extract_wikilink_trigger("参考[[设计文档#架构"),
            Some(WikiLinkTrigger {
                token_len: "[[设计文档#架构".len(),
                query: "设计文档#架构".to_owned(),
                embed: false,
            })
        );
        assert_eq!(
            extract_wikilink_trigger("配图![[fig/arch"),
            Some(WikiLinkTrigger {
                token_len: "![[fig/arch".len(),
                query: "fig/arch".to_owned(),
                embed: true,
            })
        );
        assert_eq!(
            extract_wikilink_trigger("转义\\![[fig"),
            Some(WikiLinkTrigger {
                token_len: "[[fig".len(),
                query: "fig".to_owned(),
                embed: false,
            })
        );
        assert_eq!(
            extract_wikilink_trigger("双斜杠\\\\![[fig"),
            Some(WikiLinkTrigger {
                token_len: "![[fig".len(),
                query: "fig".to_owned(),
                embed: true,
            })
        );
        assert_eq!(extract_wikilink_trigger("已完成[[a]]后续"), None);
        assert_eq!(
            format_relative_link_url("notes/sub/a.md", "docs/my guide.md", Some("快速开始")),
            "../../docs/my%20guide.md#快速开始"
        );
        assert_eq!(
            format_heading_fragment("完成 100%20"),
            Some("#完成%20100%2520".to_owned())
        );
    }

    #[test]
    fn completion_roundtrips_a_literal_file_name_and_heading_in_one_undo() {
        let mut editor = markdown_editor::BlockEditorModel::from_markdown(
            "参考 [[引导",
            gpui_kit::base::text::MarkdownExtensions::default(),
        )
        .unwrap();
        editor.select_end().unwrap();
        let mut capture = editor.capture_suffix("[[引导".len()).unwrap();
        let url = format_relative_link_url("notes/a.md", "docs/100%20#完成.md", Some("完成 50%"));
        editor.replace_captured_with_link(&mut capture, "引导", &url).unwrap();
        let links = extract_markdown_links("notes/a.md", &editor.source());
        assert_eq!(links[0].target_path, "docs/100%20#完成.md");
        assert_eq!(files::percent_decode(links[0].anchor.as_deref().unwrap()), "完成 50%");
        assert!(editor.undo());
        assert_eq!(editor.caret_prefix(), Some("参考 [[引导"));
    }

    #[test]
    fn embed_wikilink_completion_inserts_image_and_undoes_in_one_step() {
        let mut editor = markdown_editor::BlockEditorModel::from_markdown(
            "![[架构",
            gpui_kit::base::text::MarkdownExtensions::default(),
        )
        .unwrap();
        editor.select_end().unwrap();
        let trigger = extract_wikilink_trigger(editor.caret_prefix().unwrap()).unwrap();
        assert!(trigger.embed);
        let mut capture = editor.capture_suffix(trigger.token_len).unwrap();
        let url = format_relative_link_url("notes/a.md", "assets/架构 v1.drawio.svg", None);
        editor
            .replace_captured_with_markdown(&mut capture, &format!("![架构 v1.drawio]({url})"))
            .unwrap();
        let links = extract_markdown_links("notes/a.md", &editor.source());
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, MarkdownLinkKind::Image);
        assert_eq!(links[0].target_path, "assets/架构 v1.drawio.svg");
        assert!(editor.undo());
        assert_eq!(editor.caret_prefix(), Some("![[架构"));
    }

    #[test]
    fn converting_card_to_markdown_degrades_card_embeds_to_standard_links() {
        let src = "见下方卡片：\n\n![Agent Loop](../Cards/idea.card.md)\n\n![](../Cards/idea.card.md)\n";
        let moves = vec![("Cards/idea.card.md".to_owned(), "Cards/idea.md".to_owned())];
        let (updated, _) =
            rewrite_markdown_links(src, "notes/design.md", "notes/design.md", &moves, false)
                .expect("card conversion should rewrite embeds");
        assert!(
            updated.contains("[Agent Loop](../Cards/idea.md)"),
            "labeled card embed should degrade to standard link, got:\n{updated}"
        );
        assert!(
            updated.contains("[idea](../Cards/idea.md)"),
            "empty-alt card embed should degrade with filename stem, got:\n{updated}"
        );
        assert!(!updated.contains("!["));
    }
}
