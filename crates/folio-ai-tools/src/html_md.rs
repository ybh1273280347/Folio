//! Lightweight HTML main-content extraction and Markdown converter.
//!
//! Handles charset decoding (`encoding_rs`), `<title>`, `<main>`/`<article>` focus,
//! headings, paragraphs, fenced code blocks (preserving language & indentation),
//! resolved links, nested lists, blockquotes, and complex HTML tables (`colspan`/`rowspan`).

use encoding_rs::Encoding;
use std::collections::HashMap;
use url::Url;

pub struct ExtractedHtml {
    pub title: String,
    pub markdown: String,
}

#[derive(Debug)]
enum NodeKind {
    Document,
    Element {
        tag: String,
        attrs: HashMap<String, String>,
    },
    Text(String),
}

#[derive(Debug)]
struct Node {
    kind: NodeKind,
    children: Vec<usize>,
}

struct Dom {
    nodes: Vec<Node>,
}

impl Dom {
    fn new() -> Self {
        Self {
            nodes: vec![Node {
                kind: NodeKind::Document,
                children: Vec::new(),
            }],
        }
    }

    fn push(&mut self, parent: usize, kind: NodeKind) -> usize {
        let id = self.nodes.len();
        self.nodes.push(Node {
            kind,
            children: Vec::new(),
        });
        self.nodes[parent].children.push(id);
        id
    }

    fn tag_of(&self, id: usize) -> Option<&str> {
        match &self.nodes[id].kind {
            NodeKind::Element { tag, .. } => Some(tag.as_str()),
            _ => None,
        }
    }

    fn attr_of(&self, id: usize, name: &str) -> Option<&str> {
        match &self.nodes[id].kind {
            NodeKind::Element { attrs, .. } => attrs.get(name).map(String::as_str),
            _ => None,
        }
    }
}

fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_raw_text_tag(tag: &str) -> bool {
    matches!(tag, "script" | "style" | "noscript" | "template")
}

fn decode_html_bytes(bytes: &[u8], content_type: &str) -> String {
    // 1. Check charset in Content-Type header.
    if let Some(charset) = extract_charset(content_type) {
        if let Some(enc) = Encoding::for_label(charset.as_bytes()) {
            let (cow, _, _) = enc.decode(bytes);
            return cow.into_owned();
        }
    }
    // 2. Check BOM.
    if let Some((enc, bom_len)) = Encoding::for_bom(bytes) {
        let (cow, _, _) = enc.decode(&bytes[bom_len..]);
        return cow.into_owned();
    }
    // 3. Sniff `<meta charset="...">` in first 4 KiB.
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
    if let Some(pos) = head.to_ascii_lowercase().find("charset=") {
        let rest = &head[pos + 8..];
        let cleaned = rest.trim_start_matches(['"', '\'', ' ']);
        let end = cleaned
            .find(|c: char| matches!(c, '"' | '\'' | ';' | '>' | ' ' | '\t' | '\r' | '\n'))
            .unwrap_or(cleaned.len());
        if let Some(enc) = Encoding::for_label(cleaned[..end].trim().as_bytes()) {
            let (cow, _, _) = enc.decode(bytes);
            return cow.into_owned();
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn extract_charset(content_type: &str) -> Option<&str> {
    let lower = content_type.to_ascii_lowercase();
    let idx = lower.find("charset=")?;
    let rest = content_type[idx + 8..].trim();
    let cleaned = rest.trim_start_matches(['"', '\'']);
    let end = cleaned
        .find(|c: char| matches!(c, '"' | '\'' | ';' | ' '))
        .unwrap_or(cleaned.len());
    let val = cleaned[..end].trim();
    (!val.is_empty()).then_some(val)
}

fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(semi_rel) = input[i + 1..].find(';') {
                if semi_rel > 0 && semi_rel <= 12 {
                    let entity = &input[i + 1..i + 1 + semi_rel];
                    if let Some(decoded) = resolve_entity(entity) {
                        out.push_str(&decoded);
                        i += semi_rel + 2;
                        continue;
                    }
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn resolve_entity(entity: &str) -> Option<String> {
    if let Some(hex) = entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")) {
        let code = u32::from_str_radix(hex, 16).ok()?;
        return char::from_u32(code).map(|c| c.to_string());
    }
    if let Some(dec) = entity.strip_prefix('#') {
        let code = dec.parse::<u32>().ok()?;
        return char::from_u32(code).map(|c| c.to_string());
    }
    let s = match entity {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" | "#39" => "'",
        "nbsp" => " ",
        "mdash" => "—",
        "ndash" => "–",
        "hellip" => "…",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "laquo" => "«",
        "raquo" => "»",
        "ldquo" => "“",
        "rdquo" => "”",
        "lsquo" => "‘",
        "rsquo" => "’",
        "middot" => "·",
        "times" => "×",
        "rarr" => "→",
        "larr" => "←",
        _ => return None,
    };
    Some(s.to_owned())
}

fn parse_attributes(raw: &str) -> HashMap<String, String> {
    let mut attrs = HashMap::new();
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let name = raw[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let val_start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                let val = decode_entities(&raw[val_start..i]);
                if i < bytes.len() {
                    i += 1;
                }
                if !name.is_empty() {
                    attrs.insert(name, val);
                }
            } else {
                let val_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                let val = decode_entities(&raw[val_start..i]);
                if !name.is_empty() {
                    attrs.insert(name, val);
                }
            }
        } else if !name.is_empty() {
            attrs.insert(name, String::new());
        }
    }
    attrs
}

fn parse_html(html: &str) -> Dom {
    let mut dom = Dom::new();
    let mut stack: Vec<usize> = vec![0];
    let bytes = html.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if let Some(lt_rel) = html[i..].find('<') {
            if lt_rel > 0 {
                let text = decode_entities(&html[i..i + lt_rel]);
                if !text.is_empty() {
                    dom.push(*stack.last().unwrap(), NodeKind::Text(text));
                }
                i += lt_rel;
            }
            // Comment `<!-- ... -->`
            if html[i..].starts_with("<!--") {
                if let Some(end_rel) = html[i + 4..].find("-->") {
                    i += 4 + end_rel + 3;
                } else {
                    break;
                }
                continue;
            }
            // Doctype / declaration `<!...>` or processing instruction `<?...>`
            if html[i..].starts_with("<!") || html[i..].starts_with("<?") {
                if let Some(gt_rel) = html[i..].find('>') {
                    i += gt_rel + 1;
                } else {
                    break;
                }
                continue;
            }
            // Find closing `>` respecting quoted attributes.
            let mut j = i + 1;
            let mut quote: Option<u8> = None;
            while j < bytes.len() {
                let b = bytes[j];
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                } else if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    break;
                }
                j += 1;
            }
            if j >= bytes.len() {
                break;
            }
            let inner = html[i + 1..j].trim();
            i = j + 1;

            if inner.is_empty() {
                continue;
            }
            if let Some(rest) = inner.strip_prefix('/') {
                let close_tag = rest
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if let Some(pos) = stack
                    .iter()
                    .rposition(|&nid| dom.tag_of(nid) == Some(close_tag.as_str()))
                {
                    if pos > 0 {
                        stack.truncate(pos);
                    }
                }
                continue;
            }

            let self_closing = inner.ends_with('/');
            let trimmed_inner = inner.trim_end_matches('/').trim();
            let split_at = trimmed_inner
                .find(|c: char| c.is_whitespace())
                .unwrap_or(trimmed_inner.len());
            let tag = trimmed_inner[..split_at].to_ascii_lowercase();
            if tag.is_empty() || !tag.bytes().next().unwrap().is_ascii_alphabetic() {
                continue;
            }
            let attr_str = trimmed_inner[split_at..].trim();
            let attrs = parse_attributes(attr_str);

            // Auto-close implicit peers (`<p>`, `<li>`, `<tr>`, `<td>`, `<th>`).
            auto_close_implicit(&dom, &mut stack, &tag);

            let node_id = dom.push(
                *stack.last().unwrap(),
                NodeKind::Element {
                    tag: tag.clone(),
                    attrs,
                },
            );

            if is_raw_text_tag(&tag) && !self_closing {
                let end_needle = format!("</{tag}");
                let lower_tail = html[i..].to_ascii_lowercase();
                if let Some(end_pos) = lower_tail.find(&end_needle) {
                    let after = i + end_pos;
                    if let Some(gt) = html[after..].find('>') {
                        i = after + gt + 1;
                    } else {
                        i = bytes.len();
                    }
                } else {
                    i = bytes.len();
                }
                continue;
            }

            if !self_closing && !is_void_tag(&tag) {
                stack.push(node_id);
            }
        } else {
            let text = decode_entities(&html[i..]);
            if !text.is_empty() {
                dom.push(*stack.last().unwrap(), NodeKind::Text(text));
            }
            break;
        }
    }

    dom
}

fn auto_close_implicit(dom: &Dom, stack: &mut Vec<usize>, next_tag: &str) {
    let closes: &[&str] = match next_tag {
        "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "div" | "section" | "article"
        | "main" | "ul" | "ol" | "table" | "pre" | "blockquote" | "hr" => &["p"],
        "li" => &["li"],
        "td" | "th" => &["td", "th"],
        "tr" => &["td", "th", "tr"],
        _ => return,
    };
    while stack.len() > 1 {
        let top = *stack.last().unwrap();
        if let Some(t) = dom.tag_of(top) {
            if closes.contains(&t) {
                stack.pop();
                continue;
            }
        }
        break;
    }
}

fn find_first_tag(dom: &Dom, id: usize, wanted: &str) -> Option<usize> {
    if dom.tag_of(id) == Some(wanted) {
        return Some(id);
    }
    for &child in &dom.nodes[id].children {
        if let Some(found) = find_first_tag(dom, child, wanted) {
            return Some(found);
        }
    }
    None
}

fn collect_plain_text(dom: &Dom, id: usize, out: &mut String) {
    match &dom.nodes[id].kind {
        NodeKind::Text(t) => out.push_str(t),
        NodeKind::Element { tag, .. } if is_ignored_content_tag(tag) => return,
        _ => {}
    }
    for &child in &dom.nodes[id].children {
        collect_plain_text(dom, child, out);
    }
}

fn is_ignored_content_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script"
            | "style"
            | "noscript"
            | "template"
            | "svg"
            | "nav"
            | "header"
            | "footer"
            | "aside"
            | "button"
            | "form"
            | "iframe"
    )
}

fn collapse_ws(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

fn resolve_href(base_url: Option<&Url>, href: &str) -> String {
    let trimmed = href.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('#')
        || trimmed.starts_with("javascript:")
        || trimmed.starts_with("mailto:")
    {
        return trimmed.to_owned();
    }
    if let Some(base) = base_url {
        if let Ok(joined) = base.join(trimmed) {
            return joined.to_string();
        }
    }
    trimmed.to_owned()
}

struct RenderCtx<'a> {
    dom: &'a Dom,
    base_url: Option<Url>,
    out: String,
    list_depth: usize,
}

impl<'a> RenderCtx<'a> {
    fn ensure_blank_line(&mut self) {
        let trimmed_len = self.out.trim_end_matches([' ', '\t']).len();
        self.out.truncate(trimmed_len);
        if self.out.is_empty() {
            return;
        }
        if !self.out.ends_with('\n') {
            self.out.push_str("\n\n");
        } else if !self.out.ends_with("\n\n") {
            self.out.push('\n');
        }
    }

    fn ensure_newline(&mut self) {
        if !self.out.is_empty() && !self.out.ends_with('\n') {
            self.out.push('\n');
        }
    }

    fn render_children(&mut self, id: usize) {
        for &child in &self.dom.nodes[id].children {
            self.render_node(child);
        }
    }

    fn render_inline_string(&self, id: usize) -> String {
        let mut sub = RenderCtx {
            dom: self.dom,
            base_url: self.base_url.clone(),
            out: String::new(),
            list_depth: self.list_depth,
        };
        sub.render_children(id);
        sub.out
    }

    fn render_node(&mut self, id: usize) {
        match &self.dom.nodes[id].kind {
            NodeKind::Document => self.render_children(id),
            NodeKind::Text(t) => {
                let collapsed = collapse_ws(t);
                if collapsed == " " && (self.out.is_empty() || self.out.ends_with(['\n', ' '])) {
                    return;
                }
                self.out.push_str(&collapsed);
            }
            NodeKind::Element { tag, attrs } => {
                if is_ignored_content_tag(tag) {
                    return;
                }
                match tag.as_str() {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        let level = tag.as_bytes()[1] - b'0';
                        let inner = self.render_inline_string(id).trim().to_owned();
                        if !inner.is_empty() {
                            self.ensure_blank_line();
                            for _ in 0..level {
                                self.out.push('#');
                            }
                            self.out.push(' ');
                            self.out.push_str(&inner);
                            self.out.push_str("\n\n");
                        }
                    }
                    "p" => {
                        let inner = self.render_inline_string(id).trim().to_owned();
                        if !inner.is_empty() {
                            self.ensure_blank_line();
                            self.out.push_str(&inner);
                            self.out.push_str("\n\n");
                        }
                    }
                    "br" => self.out.push('\n'),
                    "hr" => {
                        self.ensure_blank_line();
                        self.out.push_str("---\n\n");
                    }
                    "strong" | "b" => {
                        let inner = self.render_inline_string(id).trim().to_owned();
                        if !inner.is_empty() {
                            self.out.push_str("**");
                            self.out.push_str(&inner);
                            self.out.push_str("**");
                        }
                    }
                    "em" | "i" => {
                        let inner = self.render_inline_string(id).trim().to_owned();
                        if !inner.is_empty() {
                            self.out.push('*');
                            self.out.push_str(&inner);
                            self.out.push('*');
                        }
                    }
                    "code" => {
                        let mut raw = String::new();
                        collect_plain_text(self.dom, id, &mut raw);
                        let trimmed = raw.trim();
                        if !trimmed.is_empty() {
                            let ticks = if trimmed.contains('`') { "``" } else { "`" };
                            self.out.push_str(ticks);
                            self.out.push_str(trimmed);
                            self.out.push_str(ticks);
                        }
                    }
                    "pre" => {
                        let lang = self.extract_code_lang(id);
                        let mut code = String::new();
                        collect_raw_text(self.dom, id, &mut code);
                        let trimmed = code.trim_matches('\n');
                        if !trimmed.is_empty() {
                            self.ensure_blank_line();
                            let fence = if trimmed.contains("```") { "````" } else { "```" };
                            self.out.push_str(fence);
                            self.out.push_str(&lang);
                            self.out.push('\n');
                            self.out.push_str(trimmed);
                            self.out.push('\n');
                            self.out.push_str(fence);
                            self.out.push_str("\n\n");
                        }
                    }
                    "blockquote" => {
                        let inner = self.render_inline_string(id).trim().to_owned();
                        if !inner.is_empty() {
                            self.ensure_blank_line();
                            for line in inner.lines() {
                                self.out.push_str("> ");
                                self.out.push_str(line);
                                self.out.push('\n');
                            }
                            self.out.push('\n');
                        }
                    }
                    "a" => {
                        let label = self.render_inline_string(id).trim().to_owned();
                        let href = attrs
                            .get("href")
                            .map(|h| resolve_href(self.base_url.as_ref(), h))
                            .unwrap_or_default();
                        if !label.is_empty() && !href.is_empty() && !href.starts_with("javascript:")
                        {
                            self.out.push('[');
                            self.out.push_str(&label);
                            self.out.push_str("](");
                            self.out.push_str(&href);
                            self.out.push(')');
                        } else if !label.is_empty() {
                            self.out.push_str(&label);
                        }
                    }
                    "img" => {
                        let alt = attrs.get("alt").map(String::as_str).unwrap_or("").trim();
                        let src = attrs
                            .get("src")
                            .map(|s| resolve_href(self.base_url.as_ref(), s))
                            .unwrap_or_default();
                        if !alt.is_empty() && !src.is_empty() {
                            self.out.push_str(&format!("![{alt}]({src})"));
                        }
                    }
                    "ul" | "ol" => {
                        let ordered = tag == "ol";
                        if self.list_depth == 0 {
                            self.ensure_blank_line();
                        } else {
                            self.ensure_newline();
                        }
                        self.list_depth += 1;
                        let mut item_no = 1usize;
                        for &child in &self.dom.nodes[id].children {
                            if self.dom.tag_of(child) == Some("li") {
                                let indent = "  ".repeat(self.list_depth.saturating_sub(1));
                                let marker = if ordered {
                                    let m = format!("{item_no}. ");
                                    item_no += 1;
                                    m
                                } else {
                                    "- ".to_owned()
                                };
                                let inner = self.render_inline_string(child).trim().to_owned();
                                if !inner.is_empty() {
                                    self.ensure_newline();
                                    let mut lines = inner.lines();
                                    if let Some(first) = lines.next() {
                                        self.out.push_str(&indent);
                                        self.out.push_str(&marker);
                                        self.out.push_str(first);
                                        self.out.push('\n');
                                    }
                                    for rest in lines {
                                        self.out.push_str(&indent);
                                        self.out.push_str("  ");
                                        self.out.push_str(rest);
                                        self.out.push('\n');
                                    }
                                }
                            }
                        }
                        self.list_depth -= 1;
                        if self.list_depth == 0 {
                            self.out.push('\n');
                        }
                    }
                    "table" => {
                        let md_table = self.render_table(id);
                        if !md_table.is_empty() {
                            self.ensure_blank_line();
                            self.out.push_str(&md_table);
                            self.out.push_str("\n\n");
                        }
                    }
                    "div" | "section" | "article" | "main" | "figure" | "figcaption" | "dl"
                    | "dt" | "dd" => {
                        self.ensure_newline();
                        self.render_children(id);
                        self.ensure_newline();
                    }
                    _ => self.render_children(id),
                }
            }
        }
    }

    fn extract_code_lang(&self, pre_id: usize) -> String {
        let mut check_ids = vec![pre_id];
        for &c in &self.dom.nodes[pre_id].children {
            if self.dom.tag_of(c) == Some("code") {
                check_ids.push(c);
            }
        }
        for nid in check_ids {
            if let Some(class) = self.dom.attr_of(nid, "class") {
                for tok in class.split_whitespace() {
                    if let Some(lang) = tok
                        .strip_prefix("language-")
                        .or_else(|| tok.strip_prefix("lang-"))
                    {
                        if !lang.is_empty() {
                            return lang.to_owned();
                        }
                    }
                }
            }
        }
        String::new()
    }

    /// Render an HTML table to GFM Markdown, expanding `colspan` and `rowspan` cleanly.
    fn render_table(&self, table_id: usize) -> String {
        let mut tr_ids = Vec::new();
        collect_table_rows(self.dom, table_id, &mut tr_ids);
        if tr_ids.is_empty() {
            return String::new();
        }

        // Build 2D grid resolving colspan & rowspan.
        let mut grid: Vec<Vec<Option<String>>> = Vec::new();
        let mut max_cols = 0usize;

        for (row_idx, &tr_id) in tr_ids.iter().enumerate() {
            if grid.len() <= row_idx {
                grid.push(Vec::new());
            }
            let mut col_idx = 0usize;
            for &cell_id in &self.dom.nodes[tr_id].children {
                if !matches!(self.dom.tag_of(cell_id), Some("td" | "th")) {
                    continue;
                }
                while col_idx < grid[row_idx].len() && grid[row_idx][col_idx].is_some() {
                    col_idx += 1;
                }
                let colspan = self
                    .dom
                    .attr_of(cell_id, "colspan")
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, 32);
                let rowspan = self
                    .dom
                    .attr_of(cell_id, "rowspan")
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, 32);

                let text = self
                    .render_inline_string(cell_id)
                    .replace('\n', " ")
                    .replace('|', "\\|")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");

                for r in row_idx..row_idx + rowspan {
                    while grid.len() <= r {
                        grid.push(Vec::new());
                    }
                    let needed = col_idx + colspan;
                    if grid[r].len() < needed {
                        grid[r].resize(needed, None);
                    }
                    for c in col_idx..col_idx + colspan {
                        if grid[r][c].is_none() {
                            grid[r][c] = Some(if r == row_idx && c == col_idx {
                                text.clone()
                            } else {
                                String::new()
                            });
                        }
                    }
                }
                col_idx += colspan;
                max_cols = max_cols.max(col_idx);
            }
        }

        if max_cols == 0 || grid.is_empty() {
            return String::new();
        }

        let mut lines = Vec::with_capacity(grid.len() + 1);
        for (idx, row) in grid.iter().enumerate() {
            let mut cells = Vec::with_capacity(max_cols);
            for c in 0..max_cols {
                cells.push(row.get(c).and_then(Option::as_deref).unwrap_or(""));
            }
            lines.push(format!("| {} |", cells.join(" | ")));
            if idx == 0 {
                let sep = vec!["---"; max_cols].join(" | ");
                lines.push(format!("| {sep} |"));
            }
        }
        lines.join("\n")
    }
}

fn collect_raw_text(dom: &Dom, id: usize, out: &mut String) {
    match &dom.nodes[id].kind {
        NodeKind::Text(t) => out.push_str(t),
        NodeKind::Element { tag, .. } if tag == "br" => out.push('\n'),
        _ => {}
    }
    for &child in &dom.nodes[id].children {
        collect_raw_text(dom, child, out);
    }
}

fn collect_table_rows(dom: &Dom, id: usize, out: &mut Vec<usize>) {
    for &child in &dom.nodes[id].children {
        match dom.tag_of(child) {
            Some("tr") => out.push(child),
            Some("thead" | "tbody" | "tfoot") => collect_table_rows(dom, child, out),
            _ => {}
        }
    }
}

pub fn html_bytes_to_markdown(bytes: &[u8], content_type: &str, final_url: &str) -> ExtractedHtml {
    let html = decode_html_bytes(bytes, content_type);
    let dom = parse_html(&html);

    let title = find_first_tag(&dom, 0, "title")
        .map(|tid| {
            let mut s = String::new();
            collect_plain_text(&dom, tid, &mut s);
            collapse_ws(&s).trim().to_owned()
        })
        .unwrap_or_default();

    // Main content selection matching `main_content_only=True`: prefer `<main>` or `<article>`, else `<body>`, else root.
    let target = find_first_tag(&dom, 0, "main")
        .or_else(|| find_first_tag(&dom, 0, "article"))
        .or_else(|| find_first_tag(&dom, 0, "body"))
        .unwrap_or(0);

    let mut ctx = RenderCtx {
        dom: &dom,
        base_url: Url::parse(final_url).ok(),
        out: String::new(),
        list_depth: 0,
    };
    ctx.render_children(target);

    // Collapse excessive blank lines.
    let mut cleaned = String::with_capacity(ctx.out.len());
    let mut blank_run = 0usize;
    for line in ctx.out.trim().lines() {
        let trimmed_end = line.trim_end();
        if trimmed_end.is_empty() {
            blank_run += 1;
            if blank_run <= 1 {
                cleaned.push('\n');
            }
        } else {
            blank_run = 0;
            cleaned.push_str(trimmed_end);
            cleaned.push('\n');
        }
    }

    ExtractedHtml {
        title,
        markdown: cleaned.trim().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_main_content_code_links_and_complex_tables() {
        let html = r#"
        <html>
          <head><title>Folio Test Page</title></head>
          <body>
            <nav><a href="/home">Nav Noise</a></nav>
            <main>
              <article>
                <h1>Main Title</h1>
                <p>See <a href="/docs/guide.html">Guide</a> and <code>a &lt; b</code>.</p>
                <pre><code class="language-rust">fn main() {
    println!("hello &amp; world");
}</code></pre>
                <table>
                  <thead>
                    <tr><th rowspan="2">Metric</th><th colspan="2">Latency</th></tr>
                    <tr><th>Node</th><th>Rust</th></tr>
                  </thead>
                  <tbody>
                    <tr><td>batch_search</td><td>451ms</td><td>12ms</td></tr>
                  </tbody>
                </table>
              </article>
            </main>
            <footer>Footer Noise</footer>
          </body>
        </html>
        "#;
        let extracted = html_bytes_to_markdown(
            html.as_bytes(),
            "text/html; charset=utf-8",
            "https://example.com/blog/post",
        );
        assert_eq!(extracted.title, "Folio Test Page");
        assert!(extracted.markdown.contains("# Main Title"));
        assert!(extracted.markdown.contains("[Guide](https://example.com/docs/guide.html)"));
        assert!(extracted.markdown.contains("`a < b`"));
        assert!(extracted.markdown.contains("```rust\nfn main() {\n    println!(\"hello & world\");\n}\n```"));
        assert!(extracted.markdown.contains("| Metric | Latency |  |"));
        assert!(extracted.markdown.contains("| batch_search | 451ms | 12ms |"));
        assert!(!extracted.markdown.contains("Nav Noise"));
        assert!(!extracted.markdown.contains("Footer Noise"));
    }
}
