//! `EditorDocument` to canonical Markdown. Blocks are written here; inline
//! content goes through main's `MarkdownSource` with the editor's options
//! (`<mark>`, whitespace hoisting, escaping). Table cells use the same inline
//! path rather than `Paragraph::to_markdown`, which is lossy on main.

use super::{
    document::{AtomData, BlockContent, EditorDocument},
    id::BlockId,
    inline::{InlineAtom, InlineText},
    kind::{BlockKindData, FoldSyntax},
    footnote::{BACKREF_URL_PREFIX, REFERENCE_URL_PREFIX},
};
use crate::markdown_source::{
    MarkdownSource, MarkdownSourceOptions, markdown_destination, markdown_title,
};
use gpui_kit::base::text::editor_host::{ColumnAlign, TextMark};

pub(crate) fn editor_source_options() -> MarkdownSourceOptions {
    MarkdownSourceOptions {
        highlight_as_html: true,
        hoist_whitespace: true,
        escape_literals: true,
    }
}

pub(crate) fn join_blocks(doc: &EditorDocument, ids: &[BlockId]) -> String {
    if let Some((&first, rest)) = ids.split_first()
        && let Some(BlockKindData::FrontMatter { closing, .. }) = doc.kind(first)
    {
        let mut source = block(doc, first);
        if !rest.is_empty() {
            // The front matter already owns its original separator. Only add one
            // when editing introduces a body after an EOF closing fence.
            source.push_str(frontmatter_body_separator(closing));
            source.push_str(&join_blocks(doc, rest));
        }
        return source;
    }
    render_children(doc, ids)
        .into_iter()
        .map(|(_, text)| text)
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(crate) fn frontmatter_body_separator(closing: &str) -> &'static str {
    if closing.ends_with('\n') {
        ""
    } else if closing.contains('\n') {
        "\n"
    } else {
        "\n\n"
    }
}

/// Empty paragraphs are editing boundaries, especially at the end of a draft.
/// Preserve their separators so restoring then typing cannot join words.
fn render_children(doc: &EditorDocument, ids: &[BlockId]) -> Vec<(BlockId, String)> {
    ids.iter().map(|id| (*id, block(doc, *id))).collect()
}

pub(crate) fn block(doc: &EditorDocument, id: BlockId) -> String {
    let Some(entry) = doc.get(id) else {
        return String::new();
    };
    let children = doc.children(id);
    let rendered = match (&entry.kind, &entry.content) {
        (BlockKindData::Root, _) => root_source(doc, children),
        (BlockKindData::Paragraph, BlockContent::Inline(inline)) => inline_markdown(inline),
        (BlockKindData::Heading { level }, BlockContent::Inline(inline)) => {
            let text = inline_markdown(inline);
            format!(
                "{} {}",
                "#".repeat(*level as usize),
                text.replace('\n', " ")
            )
        }
        (BlockKindData::Blockquote, _) => join_blocks(doc, children)
            .lines()
            .map(|line| {
                if line.is_empty() {
                    ">".to_string()
                } else {
                    format!("> {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        (BlockKindData::Alert { name }, _) => {
            let body = join_blocks(doc, children);
            let mut result = format!("> [!{}]", name.to_ascii_uppercase());
            for line in body.lines() {
                result.push('\n');
                result.push('>');
                if !line.is_empty() {
                    result.push(' ');
                    result.push_str(line);
                }
            }
            result
        }
        (BlockKindData::Fold { syntax, initially_open }, _) => {
            let title = children.first().map(|id| block(doc, *id)).unwrap_or_default();
            let body = join_blocks(doc, children.get(1..).unwrap_or_default());
            match syntax {
                FoldSyntax::Details { opening, summary_opening } => {
                    if body.is_empty() {
                        format!("{opening}\n{summary_opening}{title}</summary>\n</details>")
                    } else {
                        format!("{opening}\n{summary_opening}{title}</summary>\n\n{body}\n\n</details>")
                    }
                }
                FoldSyntax::Alert { name } => {
                    let marker = if *initially_open { '+' } else { '-' };
                    let mut result = format!("> [!{}]{marker}", name.to_ascii_uppercase());
                    if !title.is_empty() {
                        result.push(' ');
                        result.push_str(&title.replace('\n', " "));
                    }
                    for line in body.lines() {
                        result.push('\n');
                        result.push('>');
                        if !line.is_empty() {
                            result.push(' ');
                            result.push_str(line);
                        }
                    }
                    result
                }
            }
        }
        (BlockKindData::Columns, _) => {
            let rendered_cols: Vec<String> = children.iter().map(|c| block(doc, *c)).collect();
            let inner = rendered_cols.join("\n\n");
            let outer_colons = (max_leading_colon_run(&inner) + 1).max(4);
            let fence = ":".repeat(outer_colons);
            if inner.is_empty() {
                format!("{fence} {{.columns}}\n{fence}")
            } else {
                format!("{fence} {{.columns}}\n\n{inner}\n\n{fence}")
            }
        }
        (BlockKindData::Column { width }, _) => {
            let body = join_blocks(doc, children);
            let colons = (max_leading_colon_run(&body) + 1).max(3);
            let fence = ":".repeat(colons);
            let width_attr = format_column_width(*width);
            if body.is_empty() {
                format!("{fence} {{.column width=\"{width_attr}\"}}\n{fence}")
            } else {
                format!("{fence} {{.column width=\"{width_attr}\"}}\n\n{body}\n\n{fence}")
            }
        }
        (BlockKindData::FootnoteSection, _) => join_blocks(doc, children),
        (BlockKindData::Footnote { identifier }, _) => {
            let body = join_blocks(doc, children);
            let mut lines = body.lines();
            let first = lines.next().unwrap_or_default();
            let mut result = format!("[^{identifier}]:");
            if !first.is_empty() {
                result.push(' ');
                result.push_str(first);
            }
            for line in lines {
                result.push('\n');
                if !line.is_empty() {
                    result.push_str("    ");
                    result.push_str(line);
                }
            }
            result
        }
        (BlockKindData::List { ordered, start }, _) => {
            let loose = children.iter().any(|item| {
                matches!(
                    doc.kind(*item),
                    Some(BlockKindData::ListItem { spread: true, .. })
                )
            });
            // Bare empty items also retain a caret/editing boundary.
            let mut items = Vec::with_capacity(children.len());
            for (ix, &item) in children.iter().enumerate() {
                if *ordered {
                    let marker = format!("{}. ", start.unwrap_or(1) as usize + ix);
                    // Render with the actual marker width so continuation
                    // indentation remains correct for multi-digit lists.
                    items.push(list_item(doc, item, &marker));
                } else {
                    items.push(list_item(doc, item, "- "));
                }
            }
            items.join(if loose { "\n\n" } else { "\n" })
        }
        (BlockKindData::ListItem { .. }, _) => list_item(doc, id, "- "),
        (BlockKindData::CodeBlock { lang, meta }, BlockContent::Plain(code)) => {
            // The final line ending below terminates the fence body. All
            // line endings already in `code` are semantic content.
            let mut info = lang.as_deref().unwrap_or_default().to_owned();
            if let Some(meta) = meta {
                info.push(' ');
                info.push_str(meta);
            }
            let delimiter = if info.contains('`') { '~' } else { '`' };
            let longest = code
                .split(|c| c != delimiter)
                .map(str::len)
                .max()
                .unwrap_or(0);
            let fence = delimiter.to_string().repeat(longest.max(2) + 1);
            format!("{fence}{info}\n{code}\n{fence}")
        }
        (BlockKindData::FrontMatter { opening, yaml_ending, closing }, BlockContent::Plain(yaml)) => {
            let ending = if yaml_ending.is_empty() && !yaml.is_empty() {
                if opening.ends_with("\r\n") { "\r\n" } else { "\n" }
            } else {
                yaml_ending.as_ref()
            };
            format!("{opening}{yaml}{ending}{closing}")
        }
        (BlockKindData::HtmlTable(source), _) => super::html_table_model::write(doc, id, source),
        (BlockKindData::Table { aligns }, _) => {
            let mut lines = Vec::new();
            for (row_ix, row) in children.iter().enumerate() {
                let cells: Vec<String> = doc
                    .children(*row)
                    .iter()
                    .map(|cell| match doc.inline(*cell) {
                        // A soft line break in a cell is `<br>` (D13).
                        Some(inline) => inline_markdown(inline)
                            .replace("\\\n", "<br>")
                            .replace('\n', "<br>")
                            .trim()
                            .to_string(),
                        None => String::new(),
                    })
                    .collect();
                let width = cells.len();
                lines.push(format!("| {} |", cells.join(" | ")));
                if row_ix == 0 {
                    let delimiters: Vec<&str> = (0..width)
                        .map(|ix| match aligns.get(ix).copied().unwrap_or_default() {
                            ColumnAlign::None => "---",
                            ColumnAlign::Left => ":---",
                            ColumnAlign::Center => ":---:",
                            ColumnAlign::Right => "---:",
                        })
                        .collect();
                    lines.push(format!("| {} |", delimiters.join(" | ")));
                }
            }
            lines.join("\n")
        }
        (BlockKindData::HorizontalRule, _) => "---".to_string(),
        // Documented lossiness: a Markdown hard break is an inline concern on
        // main; only the HTML `<br>` block form survives.
        (BlockKindData::Break { html }, _) => {
            if *html {
                "<br>".to_string()
            } else {
                String::new()
            }
        }
        (
            BlockKindData::Definition {
                identifier,
                url,
                title,
            },
            _,
        ) => match title {
            Some(title) => format!(
                "[{identifier}]: {} {}",
                markdown_destination(url),
                markdown_title(title)
            ),
            None => format!("[{identifier}]: {}", markdown_destination(url)),
        },
        (BlockKindData::Custom, BlockContent::Atom(AtomData::Custom(node))) => {
            custom_markdown(node)
        }
        // Documented lossiness: `Unknown` has no source to write back.
        _ => String::new(),
    };
    if !matches!(
        entry.kind,
        BlockKindData::Root
            | BlockKindData::ListItem { .. }
            | BlockKindData::FrontMatter { .. }
            | BlockKindData::FootnoteSection
            | BlockKindData::Footnote { .. }
            | BlockKindData::Column { .. }
    ) && let Some(comment) = entry.style.format_comment()
    {
        return format!("{comment}\n{rendered}");
    }
    rendered
}

fn format_column_width(width: u16) -> String {
    if width % 10 == 0 {
        format!("{}%", width / 10)
    } else {
        format!("{}.{}%", width / 10, width % 10)
    }
}

fn max_leading_colon_run(text: &str) -> usize {
    text.lines()
        .map(|line| {
            let trimmed = line.trim_start_matches(' ');
            if line.len() - trimmed.len() <= 3 && trimmed.starts_with(":::") {
                trimmed.bytes().take_while(|&b| b == b':').count()
            } else {
                0
            }
        })
        .max()
        .unwrap_or(0)
}

fn root_source(doc: &EditorDocument, children: &[BlockId]) -> String {
    let mut source = join_blocks(doc, children);
    for raw in &doc.unreferenced_footnotes {
        if !source.is_empty() {
            source.push_str("\n\n");
        }
        source.push_str(raw);
    }
    source
}

/// A list item with continuation lines indented by the marker width.
fn list_item(doc: &EditorDocument, item: BlockId, marker: &str) -> String {
    let (checked, spread) = match doc.kind(item) {
        Some(BlockKindData::ListItem { checked, spread }) => (*checked, *spread),
        _ => (None, false),
    };
    let children = doc.children(item);
    let mut body = String::new();
    // A leading empty subparagraph would terminate a bare list marker and
    // spill the actual body outside the item. Normalize only that prefix;
    // trailing edit boundaries and nonempty terminal spaces remain intact.
    let children = render_children(doc, children)
        .into_iter()
        .skip_while(|(_, text)| text.is_empty())
        .collect::<Vec<_>>();
    for (ix, (child, text)) in children.iter().enumerate() {
        if ix > 0 {
            let prev_is_list = matches!(
                doc.kind(children[ix - 1].0),
                Some(BlockKindData::List { .. })
            );
            let is_list = matches!(doc.kind(*child), Some(BlockKindData::List { .. }));
            // A bare nested marker cannot interrupt a paragraph; without a
            // blank line it becomes literal body text on restore.
            let bare_nested = is_list
                && doc.children(*child).first().is_some_and(|item| {
                    doc.children(*item).iter().all(|leaf| {
                        matches!(doc.kind(*leaf), Some(BlockKindData::Paragraph))
                            && doc
                                .inline(*leaf)
                                .is_some_and(|inline| inline.text().trim().is_empty())
                    })
                });
            // Two paragraphs in a row need a blank line, or they merge.
            body.push_str(
                if spread || bare_nested || (!is_list && !prev_is_list) || prev_is_list {
                    "\n\n"
                } else {
                    "\n"
                },
            );
        }
        body.push_str(text);
    }
    let checkbox = match checked {
        Some(true) => "[x] ",
        Some(false) => "[ ] ",
        None => "",
    };
    let styled_body = if let Some(comment) = doc.block_style(item).format_comment() {
        if checked.is_none() {
            if body.is_empty() {
                comment
            } else {
                format!("{comment}\n{body}")
            }
        } else if let Some((first, rest)) = body.split_once('\n') {
            format!("{checkbox}{first}\n{comment}\n{rest}")
        } else {
            format!("{checkbox}{body}\n{comment}")
        }
    } else {
        format!("{checkbox}{body}")
    };
    let indent = " ".repeat(marker.len());
    let mut out = String::new();
    for (ix, line) in styled_body.split('\n').enumerate() {
        if ix == 0 {
            out.push_str(marker);
            out.push_str(line);
        } else {
            out.push('\n');
            if !line.is_empty() {
                out.push_str(&indent);
                out.push_str(line);
            }
        }
    }
    out.trim_end_matches('\n').to_string()
}

// Inline content goes through `MarkdownSource`, then line starts that
// would read as block syntax are escaped.

pub(crate) fn inline_markdown(inline: &InlineText) -> String {
    inline_fragment(inline, true)
}

pub(crate) fn inline_fragment(inline: &InlineText, line_start: bool) -> String {
    let mut source = MarkdownSource::with_options(editor_source_options());
    for (range, marks, atom) in inline.pieces() {
        if let Some(link) = &marks.link {
            if link.url.starts_with(REFERENCE_URL_PREFIX)
                && let Some(identifier) = &link.identifier
            {
                source.push_marked(&format!("[^{identifier}]"), &TextMark::default());
                continue;
            }
            if link.url.starts_with(BACKREF_URL_PREFIX) {
                continue;
            }
        }
        match atom {
            Some(InlineAtom::Custom(node)) => source.push_marked(&custom_markdown(node), marks),
            Some(InlineAtom::Image(image)) if image.width.is_some() || image.height.is_some() => {
                // Markdown destinations carry no dimensions. Use the existing HTML
                // image syntax so the same size is available after reopening.
                let mut html = format!("<img src=\"{}\"", image_attribute(&image.url));
                for (name, value) in [("alt", &image.alt), ("title", &image.title)] {
                    if let Some(value) = value {
                        html.push_str(&format!(" {name}=\"{}\"", image_attribute(value)));
                    }
                }
                for (name, value) in [("width", image.width), ("height", image.height)] {
                    if let Some(value) = value {
                        html.push_str(&format!(" {name}=\"{value}\""));
                    }
                }
                html.push_str(" />");
                source.push_marked(&html, marks);
            }
            Some(InlineAtom::Image(image)) => {
                let alt = image.alt.as_deref().unwrap_or_default();
                let markdown = match &image.title {
                    Some(title) => format!(
                        "![{alt}]({} {})",
                        markdown_destination(&image.url.to_string()),
                        markdown_title(title)
                    ),
                    None => format!("![{alt}]({})", markdown_destination(&image.url.to_string())),
                };
                source.push_marked(&markdown, marks)
            }
            None => source.push_literal(&inline.text()[range], marks),
        }
    }
    // Markdown drops a paragraph's edge whitespace; leaving it in would shift
    // the content column of a list item.
    let mut finished = source.finish();
    if !line_start {
        return finished;
    }
    if !finished.contains('\n') {
        if let Some(offset) = line_start_escape_offset(&finished) {
            finished.insert(offset, '\\');
        }
        return finished;
    }
    finished
        .split('\n')
        .map(escape_line_start)
        .collect::<Vec<_>>()
        .join("\n")
}

fn line_start_escape_offset(line: &str) -> Option<usize> {
    let trimmed = line.trim_start();
    let leading = line.len() - trimmed.len();
    if trimmed.starts_with(['#', '-', '+', '=']) {
        return Some(leading);
    }
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    (digits > 0 && matches!(trimmed.as_bytes().get(digits), Some(b'.' | b')')))
        .then_some(leading + digits)
}

fn image_attribute(value: &str) -> String {
    value.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('|', "&#124;")
        .replace('\n', "&#10;")
        .replace('\r', "&#13;")
}

fn escape_line_start(line: &str) -> String {
    let mut escaped = line.to_owned();
    if let Some(offset) = line_start_escape_offset(line) {
        escaped.insert(offset, '\\');
    }
    escaped
}

/// The Markdown a custom node round-trips as: its own Markdown when it has
/// one, else its text.
fn custom_markdown(node: &gpui_kit::base::text::MarkdownNode) -> String {
    if node.as_markdown().is_empty() {
        node.as_text().to_string()
    } else {
        node.as_markdown().to_string()
    }
}
