//! Pure YAML Front Matter parsing, lossless line mutations, and field type conversions.

use crate::{FrontMatterValue, PropertySchema, PropertyType, parse_finite_number};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrontMatterEntry {
    pub key: String,
    pub value: FrontMatterValue,
}

fn split_key_value(line: &str) -> Option<(&str, &str)> {
    if line.starts_with([' ', '\t', '#', '-']) {
        return None;
    }
    let bytes = line.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match b {
            b'\\' if in_double => escaped = true,
            b'\'' if in_single && bytes.get(idx + 1) == Some(&b'\'') => escaped = true,
            b'\'' if in_single || idx == 0 => in_single = !in_single,
            b'"' if in_double || idx == 0 => in_double = !in_double,
            b':' if !in_single && !in_double => {
                let next = bytes.get(idx + 1).copied();
                if next.is_none() || matches!(next, Some(b' ' | b'\t')) {
                    let key = &line[..idx];
                    if !key.trim().is_empty() {
                        return Some((key, &line[idx + 1..]));
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn unquote(raw: &str) -> &str {
    let s = raw.trim();
    if s.len() >= 2
        && ((s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')))
    {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn scalar_text(raw: &str) -> String {
    let raw = raw.trim();
    if raw.starts_with('"')
        && let Ok(value) = serde_json::from_str::<String>(raw)
    {
        return value;
    }
    if raw.starts_with('\'') && raw.ends_with('\'') {
        return unquote(raw).replace("''", "'");
    }
    unquote(raw).to_owned()
}

/// Split a trailing comment, keeping its preceding whitespace for source edits.
fn split_yaml_comment(raw: &str) -> (&str, &str) {
    let mut quote = None;
    let mut escaped = false;
    let mut previous = b' ';
    for (index, byte) in raw.bytes().enumerate() {
        if escaped {
            escaped = false;
        } else if let Some(delimiter) = quote {
            if byte == delimiter {
                quote = None;
            } else if delimiter == b'"' && byte == b'\\' {
                escaped = true;
            }
        } else if byte == b'#' && previous.is_ascii_whitespace() {
            let start = raw[..index].trim_end_matches([' ', '\t']).len();
            return (raw[..start].trim(), &raw[start..]);
        } else if matches!(byte, b'\'' | b'"')
            && (previous.is_ascii_whitespace() || matches!(previous, b'[' | b','))
        {
            quote = Some(byte);
        }
        previous = byte;
    }
    (raw.trim(), "")
}

fn parse_flow_list(raw: &str) -> Option<Vec<String>> {
    let trimmed = raw.trim();
    if !(trimmed.starts_with('[') && trimmed.ends_with(']')) {
        return None;
    }
    let inner = trimmed[1..trimmed.len() - 1].trim();
    if inner.is_empty() {
        return Some(Vec::new());
    }
    let mut items = Vec::new();
    let mut start = 0;
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in inner.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '\'' if in_single && inner[idx + 1..].starts_with('\'') => escaped = true,
            '\'' if !in_double && (in_single || inner[start..idx].trim().is_empty()) => {
                in_single = !in_single;
            }
            '"' if !in_single && (in_double || inner[start..idx].trim().is_empty()) => {
                in_double = !in_double;
            }
            '[' | ']' | '{' | '}' if !in_single && !in_double => return None,
            ',' if !in_single && !in_double => {
                if !is_simple_list_item(inner[start..idx].trim()) {
                    return None;
                }
                let part = scalar_text(&inner[start..idx]);
                if !part.trim().is_empty() {
                    items.push(part);
                }
                start = idx + 1;
            }
            _ => {}
        }
    }
    if in_single || in_double || !is_simple_list_item(inner[start..].trim()) {
        return None;
    }
    let tail = scalar_text(&inner[start..]);
    if !tail.trim().is_empty() {
        items.push(tail);
    }
    Some(items)
}

fn is_simple_list_item(item: &str) -> bool {
    !item.starts_with(['[', '{', '*', '&', '!', '|', '>']) && split_key_value(item).is_none()
}

/// Lightweight display parser for top-level YAML Front Matter fields.
pub fn parse_entries(yaml: &str) -> Vec<FrontMatterEntry> {
    let lines: Vec<&str> = yaml.lines().collect();
    let mut entries = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        // Top-level keys start at column 0.
        if line.starts_with([' ', '\t']) {
            i += 1;
            continue;
        }
        let Some((key, val)) = split_key_value(line) else {
            i += 1;
            continue;
        };
        let key = scalar_text(key);
        let (val, _) = split_yaml_comment(val);
        i += 1;

        // Block scalar (`|`, `>`, `|-`, `>-`, `|+`, `>+`)
        if matches!(val, "|" | ">" | "|-" | ">-" | "|+" | ">+") {
            let folded = val.starts_with('>');
            let mut block_lines = Vec::new();
            let mut base_indent: Option<usize> = None;
            while i < lines.len() {
                let next = lines[i];
                if next.trim().is_empty() {
                    block_lines.push("");
                    i += 1;
                    continue;
                }
                let indent = next
                    .bytes()
                    .take_while(|b| *b == b' ' || *b == b'\t')
                    .count();
                if indent == 0 {
                    break;
                }
                let min_indent = *base_indent.get_or_insert(indent);
                let cut = indent.min(min_indent);
                block_lines.push(&next[cut..]);
                i += 1;
            }
            while block_lines.last().is_some_and(|l| l.is_empty()) {
                block_lines.pop();
            }
            let joined = if folded {
                block_lines.join(" ").trim().to_owned()
            } else {
                block_lines.join("\n")
            };
            entries.push(FrontMatterEntry {
                key,
                value: FrontMatterValue::Text(joined),
            });
            continue;
        }

        // Empty inline value: may be followed by an indented block list or nested map.
        if val.is_empty() {
            let mut sub_lines = Vec::new();
            while i < lines.len() {
                let next = lines[i];
                if next.trim().is_empty() || next.trim_start().starts_with('#') {
                    sub_lines.push(next);
                    i += 1;
                    continue;
                }
                let starts_indented = next.starts_with([' ', '\t']);
                let starts_dash = next.starts_with("- ") || next.trim() == "-";
                if !starts_indented && !starts_dash {
                    break;
                }
                sub_lines.push(next);
                i += 1;
            }
            let non_empty: Vec<&str> = sub_lines
                .iter()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .collect();
            if non_empty.is_empty() {
                entries.push(FrontMatterEntry {
                    key,
                    value: FrontMatterValue::Text(String::new()),
                });
            } else if non_empty.iter().all(|line| {
                *line == "-"
                    || line
                        .strip_prefix("- ")
                        .is_some_and(|item| is_simple_list_item(split_yaml_comment(item).0))
            }) {
                let items: Vec<_> = non_empty
                    .into_iter()
                    .filter_map(|l| {
                        let item =
                            scalar_text(split_yaml_comment(l.strip_prefix("- ").unwrap_or("")).0);
                        (!item.trim().is_empty()).then_some(item)
                    })
                    .collect();
                entries.push(FrontMatterEntry {
                    key,
                    value: FrontMatterValue::List(items.into()),
                });
            } else {
                let min_indent = sub_lines
                    .iter()
                    .filter(|l| !l.trim().is_empty())
                    .map(|l| l.bytes().take_while(|b| *b == b' ' || *b == b'\t').count())
                    .min()
                    .unwrap_or(0);
                let raw = sub_lines
                    .into_iter()
                    .map(|l| {
                        let trimmed = l.trim_end();
                        if trimmed.len() >= min_indent {
                            &trimmed[min_indent..]
                        } else {
                            trimmed
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
                    .trim_matches('\n')
                    .to_owned();
                entries.push(FrontMatterEntry {
                    key,
                    value: FrontMatterValue::Raw(raw),
                });
            }
            continue;
        }

        if let Some(items) = parse_flow_list(val) {
            entries.push(FrontMatterEntry {
                key,
                value: FrontMatterValue::List(items.into()),
            });
            continue;
        }
        if val.starts_with(['[', '{', '*', '&', '!']) {
            entries.push(FrontMatterEntry {
                key,
                value: FrontMatterValue::Raw(val.to_owned()),
            });
            continue;
        }

        if val.eq_ignore_ascii_case("true") {
            entries.push(FrontMatterEntry {
                key,
                value: FrontMatterValue::Bool(true),
            });
            continue;
        }
        if val.eq_ignore_ascii_case("false") {
            entries.push(FrontMatterEntry {
                key,
                value: FrontMatterValue::Bool(false),
            });
            continue;
        }

        // Plain or quoted scalar (collect any indented continuation lines)
        let mut text = scalar_text(val);
        while i < lines.len() {
            let next = lines[i];
            if next.starts_with([' ', '\t'])
                && !next.trim().is_empty()
                && !next.trim_start().starts_with('#')
            {
                text.push(' ');
                text.push_str(next.trim());
                i += 1;
            } else {
                break;
            }
        }
        entries.push(FrontMatterEntry {
            key,
            value: FrontMatterValue::Text(text),
        });
    }

    entries
}

/// Flip a top-level boolean field in-place inside a YAML Front Matter body,
/// preserving comments, ordering, and all other lines untouched.
pub fn toggle_bool_in_yaml(yaml: &str, target_key: &str, next: bool) -> String {
    let replacement = if next { "true" } else { "false" };
    let mut offset = 0;
    for line in yaml.split_inclusive('\n') {
        if let Some((key, raw)) = split_key_value(line.trim_end_matches(['\r', '\n']))
            && scalar_text(key) == target_key
        {
            let (value, _) = split_yaml_comment(raw);
            if value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false") {
                let start = offset + key.len() + 1 + raw.len() - raw.trim_start().len();
                let mut updated = yaml.to_owned();
                updated.replace_range(start..start + value.len(), replacement);
                return updated;
            }
            break;
        }
        offset += line.len();
    }
    yaml.to_owned()
}

fn find_key_line_span(lines: &[&str], target_key: &str) -> Option<(usize, usize, bool)> {
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some((key, raw)) = split_key_value(line)
            && scalar_text(key) == target_key
        {
            let (val, _) = split_yaml_comment(raw);
            let start = i;
            let mut end = i + 1;
            let mut is_block_list = false;
            if val.is_empty() || matches!(val, "|" | ">" | "|-" | ">-" | "|+" | ">+") {
                while end < lines.len() {
                    let next = lines[end];
                    if next.trim().is_empty()
                        || (val.is_empty() && next.trim_start().starts_with('#'))
                    {
                        end += 1;
                        continue;
                    }
                    let indented = next.starts_with([' ', '\t']);
                    let dash = next.starts_with("- ") || next.trim() == "-";
                    if indented || dash {
                        if dash || next.trim_start().starts_with("- ") {
                            is_block_list = true;
                        }
                        end += 1;
                    } else {
                        break;
                    }
                }
                while end > start + 1
                    && (lines[end - 1].trim().is_empty()
                        || (val.is_empty() && lines[end - 1].trim_start().starts_with('#')))
                {
                    end -= 1;
                }
            } else {
                while end < lines.len() {
                    let next = lines[end];
                    if next.starts_with([' ', '\t'])
                        && !next.trim().is_empty()
                        && !next.trim_start().starts_with('#')
                    {
                        end += 1;
                    } else {
                        break;
                    }
                }
            }
            return Some((start, end, is_block_list));
        }
        i += 1;
    }
    None
}

pub fn yaml_line_ending(yaml: &str) -> &'static str {
    if yaml
        .split_inclusive('\n')
        .next()
        .is_some_and(|line| line.ends_with("\r\n"))
    {
        "\r\n"
    } else {
        "\n"
    }
}

/// Splice only the edited field. Existing CRLF, blank lines and indentation
/// outside the selected line range remain byte-for-byte intact.
fn replace_yaml_lines(yaml: &str, start: usize, end: usize, replacement: &str) -> String {
    let mut lines = yaml.split_inclusive('\n');
    let from: usize = lines.by_ref().take(start).map(str::len).sum();
    let to = from + lines.take(end - start).map(str::len).sum::<usize>();
    let removed = &yaml[from..to];
    let mut result = yaml.to_owned();
    if replacement.is_empty() {
        // Deleting the last field should not leave an extra empty line before the fence.
        let from = if to == yaml.len() && !removed.ends_with('\n') {
            let previous = &yaml[..from];
            previous
                .strip_suffix("\r\n")
                .or_else(|| previous.strip_suffix('\n'))
                .unwrap_or(previous)
                .len()
        } else {
            from
        };
        result.replace_range(from..to, "");
    } else {
        let removed = removed
            .strip_suffix("\r\n")
            .or_else(|| removed.strip_suffix('\n'))
            .unwrap_or(removed);
        result.replace_range(from..from + removed.len(), replacement);
    }
    result
}

fn format_yaml_scalar(value: &str, previous: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.eq_ignore_ascii_case("true")
        || trimmed.eq_ignore_ascii_case("false")
        || parse_flow_list(trimmed).is_some()
    {
        return trimmed.to_owned();
    }
    if previous.len() >= 2
        && previous.starts_with('\'')
        && previous.ends_with('\'')
        && !trimmed.chars().any(char::is_control)
    {
        return format!("'{}'", trimmed.replace('\'', "''"));
    }
    let needs_quote = (previous.len() >= 2 && previous.starts_with('"') && previous.ends_with('"'))
        || trimmed.starts_with([
            '-', '?', ':', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`', '[', '{',
        ])
        || trimmed.contains(": ")
        || trimmed.contains(" #")
        || trimmed.chars().any(char::is_control);
    if needs_quote {
        serde_json::to_string(trimmed).expect("string can be JSON-quoted")
    } else {
        trimmed.to_owned()
    }
}

pub fn set_text_value_in_yaml(yaml: &str, target_key: &str, new_val: &str) -> String {
    let lines: Vec<&str> = yaml.lines().collect();
    let Some((start, end, _)) = find_key_line_span(&lines, target_key) else {
        return yaml.to_owned();
    };
    let (key_prefix, raw) = split_key_value(lines[start]).expect("field span begins at its key");
    let (previous, comment) = split_yaml_comment(raw);
    let formatted = format_yaml_scalar(new_val, previous);
    let replacement = if formatted.is_empty() {
        format!("{key_prefix}:{comment}")
    } else {
        format!("{key_prefix}: {formatted}{comment}")
    };
    replace_yaml_lines(yaml, start, end, &replacement)
}

pub fn rename_key_in_yaml(yaml: &str, old_key: &str, new_key: &str) -> String {
    let new_key = new_key.trim();
    if new_key.is_empty() || new_key == old_key {
        return yaml.to_owned();
    }
    let lines: Vec<&str> = yaml.lines().collect();
    let Some((start, _, _)) = find_key_line_span(&lines, old_key) else {
        return yaml.to_owned();
    };
    if find_key_line_span(&lines, new_key).is_some() {
        return yaml.to_owned();
    }
    let (key_prefix, raw) = split_key_value(lines[start]).expect("field span begins at its key");
    let spacing = &key_prefix[key_prefix.trim_end().len()..];
    let new_key = format_yaml_tag_item(new_key);
    replace_yaml_lines(yaml, start, start + 1, &format!("{new_key}{spacing}:{raw}"))
}

pub fn remove_key_in_yaml(yaml: &str, target_key: &str) -> String {
    let lines: Vec<&str> = yaml.lines().collect();
    let Some((start, end, _)) = find_key_line_span(&lines, target_key) else {
        return yaml.to_owned();
    };
    replace_yaml_lines(yaml, start, end, "")
}

pub fn set_list_in_yaml(yaml: &str, target_key: &str, items: &[String]) -> String {
    let lines: Vec<&str> = yaml.lines().collect();
    let Some((start, end, block_style)) = find_key_line_span(&lines, target_key) else {
        return yaml.to_owned();
    };
    let (key_prefix, raw) = split_key_value(lines[start]).expect("field span begins at its key");
    let (_, comment) = split_yaml_comment(raw);
    let newline = yaml_line_ending(yaml);
    let mut out = Vec::with_capacity(items.len() + 1);
    if items.is_empty() {
        out.push(format!("{key_prefix}: []{comment}"));
    } else if block_style {
        out.push(format!("{key_prefix}:{comment}"));
        for item in items {
            out.push(format!("  - {}", format_yaml_tag_item(item)));
        }
    } else {
        let formatted: Vec<String> = items.iter().map(|s| format_yaml_tag_item(s)).collect();
        out.push(format!("{key_prefix}: [{}]{comment}", formatted.join(", ")));
    }
    if block_style {
        // Keep standalone comments and any comments attached to replaced items.
        for line in &lines[start + 1..end] {
            let (value, comment) = split_yaml_comment(line);
            if value.is_empty() {
                out.push((*line).to_owned());
            } else if !comment.is_empty() {
                let indent = line.len() - line.trim_start().len();
                out.push(format!("{}{}", &line[..indent], comment.trim_start()));
            }
        }
    }
    replace_yaml_lines(yaml, start, end, &out.join(newline))
}

pub fn convert_field_to_property_type_in_yaml(
    yaml: &str,
    target_key: &str,
    target: PropertyType,
) -> String {
    let current = parse_entries(yaml)
        .into_iter()
        .find(|e| e.key == target_key)
        .map(|e| e.value);
    match target {
        PropertyType::Bool => {
            let next = match current {
                Some(FrontMatterValue::Bool(b)) => b,
                Some(FrontMatterValue::Text(t)) => t.eq_ignore_ascii_case("true"),
                _ => false,
            };
            set_text_value_in_yaml(yaml, target_key, if next { "true" } else { "false" })
        }
        PropertyType::MultiSelect => {
            let items = current
                .as_ref()
                .map(FrontMatterValue::as_multi_select)
                .unwrap_or_default();
            set_list_in_yaml(yaml, target_key, &items)
        }
        PropertyType::Text
        | PropertyType::Select
        | PropertyType::Url
        | PropertyType::Number
        | PropertyType::Date => {
            let text = match current {
                Some(FrontMatterValue::Text(t)) => t,
                Some(FrontMatterValue::List(items)) => items.join(", "),
                Some(FrontMatterValue::Bool(b)) => b.to_string(),
                Some(FrontMatterValue::Raw(r)) => r.replace('\n', " "),
                None => String::new(),
            };
            let lines: Vec<&str> = yaml.lines().collect();
            let Some((start, end, _)) = find_key_line_span(&lines, target_key) else {
                return yaml.to_owned();
            };
            let (key_prefix, raw) =
                split_key_value(lines[start]).expect("field span begins at its key");
            let (_, comment) = split_yaml_comment(raw);
            let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
            let replacement = if text.is_empty() {
                format!("{key_prefix}:")
            } else if text.eq_ignore_ascii_case("true")
                || text.eq_ignore_ascii_case("false")
                || parse_flow_list(&text).is_some()
            {
                format!("{key_prefix}: \"{escaped}\"")
            } else {
                format!("{key_prefix}: {}", format_yaml_scalar(&text, ""))
            };
            let text_yaml =
                replace_yaml_lines(yaml, start, end, &format!("{replacement}{comment}"));
            if !matches!(target, PropertyType::Number | PropertyType::Date) {
                return text_yaml;
            }
            let current = parse_entries(&text_yaml)
                .into_iter()
                .find(|e| e.key == target_key)
                .and_then(|e| match e.value {
                    FrontMatterValue::Text(t) => Some(t),
                    _ => None,
                })
                .unwrap_or_default();
            let valid = match target {
                PropertyType::Number => current.trim().parse::<f64>().is_ok(),
                PropertyType::Date => looks_like_iso_date(current.trim()),
                _ => unreachable!(),
            };
            if current.trim().is_empty() || valid {
                text_yaml
            } else {
                set_text_value_in_yaml(&text_yaml, target_key, "")
            }
        }
    }
}

pub fn looks_like_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 10
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
}

pub fn resolve_entry_property_type(
    entry: &FrontMatterEntry,
    schema: Option<&PropertySchema>,
) -> Option<PropertyType> {
    if entry.key.eq_ignore_ascii_case("tags") {
        return None;
    }
    if matches!(entry.value, FrontMatterValue::Raw(_)) {
        return None;
    }
    if let Some(schema) = schema {
        return Some(schema.ty);
    }
    Some(match &entry.value {
        FrontMatterValue::Bool(_) => PropertyType::Bool,
        FrontMatterValue::List(_) => PropertyType::MultiSelect,
        FrontMatterValue::Text(raw) => {
            let t = raw.trim();
            if t.starts_with("http://") || t.starts_with("https://") {
                PropertyType::Url
            } else if looks_like_iso_date(t) {
                PropertyType::Date
            } else if parse_finite_number(t).is_some() {
                PropertyType::Number
            } else {
                PropertyType::Text
            }
        }
        FrontMatterValue::Raw(_) => return None,
    })
}

pub fn append_key_in_yaml(yaml: &str, key: &str, as_list: bool) -> String {
    let key = key.trim();
    if key.is_empty() || find_key_line_span(&yaml.lines().collect::<Vec<_>>(), key).is_some() {
        return yaml.to_owned();
    }
    let key = format_yaml_tag_item(key);
    let line = if as_list {
        format!("{key}: []")
    } else {
        format!("{key}: ")
    };
    if yaml.is_empty() {
        line
    } else if yaml.ends_with('\n') {
        format!("{yaml}{line}")
    } else {
        format!("{yaml}{}{line}", yaml_line_ending(yaml))
    }
}

fn format_yaml_tag_item(tag: &str) -> String {
    let needs_quote = tag.is_empty()
        || tag.starts_with([
            ' ', '\t', '-', '?', ':', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`', '[',
            '{',
        ])
        || tag.ends_with([' ', '\t'])
        || tag.contains([',', '[', ']', '{', '}', '#', '\'', '"'])
        || tag.chars().any(char::is_control)
        || tag.contains(": ")
        || matches!(
            tag.to_ascii_lowercase().as_str(),
            "true" | "false" | "null" | "~"
        );
    if needs_quote {
        serde_json::to_string(tag).expect("string can be JSON-quoted")
    } else {
        tag.to_owned()
    }
}

pub fn is_empty_frontmatter_value(value: &FrontMatterValue) -> bool {
    match value {
        FrontMatterValue::Text(text) => text.trim().is_empty(),
        FrontMatterValue::List(items) => items.is_empty(),
        FrontMatterValue::Bool(_) => false,
        FrontMatterValue::Raw(raw) => raw.trim().is_empty(),
    }
}

pub fn format_yaml_entry(key: &str, value: &FrontMatterValue) -> String {
    let formatted_key = format_yaml_tag_item(key);
    match value {
        FrontMatterValue::Bool(b) => {
            format!("{formatted_key}: {}", if *b { "true" } else { "false" })
        }
        FrontMatterValue::List(items) => {
            let formatted: Vec<_> = items
                .iter()
                .map(|item| format_yaml_tag_item(item))
                .collect();
            format!("{formatted_key}: [{}]", formatted.join(", "))
        }
        FrontMatterValue::Text(text) => {
            let formatted = format_yaml_scalar(text, "");
            if formatted.is_empty() {
                format!("{formatted_key}:")
            } else {
                format!("{formatted_key}: {formatted}")
            }
        }
        FrontMatterValue::Raw(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                format!("{formatted_key}:")
            } else {
                format!("{formatted_key}: {trimmed}")
            }
        }
    }
}

pub fn set_property_in_yaml(
    yaml: &str,
    key: &str,
    value: &FrontMatterValue,
    newline: &str,
) -> Option<String> {
    let entries = parse_entries(yaml);
    let updated = if let Some(entry) = entries.iter().find(|entry| entry.key == key) {
        match value {
            FrontMatterValue::Bool(next) => {
                if matches!(entry.value, FrontMatterValue::Bool(curr) if curr == *next) {
                    return None;
                }
                let toggled = toggle_bool_in_yaml(yaml, key, *next);
                if toggled != yaml {
                    toggled
                } else {
                    set_text_value_in_yaml(yaml, key, if *next { "true" } else { "false" })
                }
            }
            FrontMatterValue::List(items) => set_list_in_yaml(yaml, key, items),
            FrontMatterValue::Text(text) | FrontMatterValue::Raw(text) => {
                set_text_value_in_yaml(yaml, key, text)
            }
        }
    } else {
        if is_empty_frontmatter_value(value) {
            return None;
        }
        let line = format_yaml_entry(key, value);
        if yaml.is_empty() {
            line
        } else {
            format!("{yaml}{newline}{line}")
        }
    };
    (updated != yaml).then_some(updated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_quoted_scalars_preserves_style_without_quoting_type_changes() {
        let yaml = "status: 'Reading'  # keep\r\ntitle: \"Note\"";
        let updated = set_text_value_in_yaml(yaml, "status", "Editor's copy");
        let updated = set_text_value_in_yaml(&updated, "title", "A \"quote\"");
        assert_eq!(
            updated,
            "status: 'Editor''s copy'  # keep\r\ntitle: \"A \\\"quote\\\"\""
        );
        assert_eq!(
            parse_entries(&updated)[0].value,
            FrontMatterValue::Text("Editor's copy".into())
        );
        assert_eq!(
            convert_field_to_property_type_in_yaml(yaml, "status", PropertyType::Bool),
            "status: false  # keep\r\ntitle: \"Note\""
        );
    }

    #[test]
    fn toggle_quoted_key_preserves_crlf_and_comment() {
        let yaml = "\"出版: 正式\":  false  # 保留\r\ntitle: 明天\r\n";
        assert_eq!(
            toggle_bool_in_yaml(yaml, "出版: 正式", true),
            "\"出版: 正式\":  true  # 保留\r\ntitle: 明天\r\n"
        );
    }

    #[test]
    fn inline_yaml_row_mutations_preserve_other_fields() {
        let yaml = "name: folio\npublished: false\ntags: [Rust, GPUI]";
        assert_eq!(
            set_text_value_in_yaml(yaml, "name", "folio-next"),
            "name: folio-next\npublished: false\ntags: [Rust, GPUI]"
        );
        assert_eq!(
            rename_key_in_yaml(yaml, "name", "title"),
            "title: folio\npublished: false\ntags: [Rust, GPUI]"
        );
        assert_eq!(
            convert_field_to_property_type_in_yaml(yaml, "published", PropertyType::Text),
            "name: folio\npublished: \"false\"\ntags: [Rust, GPUI]"
        );
        assert_eq!(
            remove_key_in_yaml(yaml, "published"),
            "name: folio\ntags: [Rust, GPUI]"
        );
        assert_eq!(
            append_key_in_yaml(yaml, "aliases", true),
            "name: folio\npublished: false\ntags: [Rust, GPUI]\naliases: []"
        );
    }

    #[test]
    fn converts_yaml_fields_across_all_seven_property_types() {
        let yaml = "status: 待读\nrating: 4.5\ndue: 2026-12-06\ndone: false\ntopics: [LLM, Rust]";
        assert_eq!(
            convert_field_to_property_type_in_yaml(yaml, "status", PropertyType::MultiSelect),
            "status: [待读]\nrating: 4.5\ndue: 2026-12-06\ndone: false\ntopics: [LLM, Rust]"
        );
        assert_eq!(
            convert_field_to_property_type_in_yaml(yaml, "done", PropertyType::Text),
            "status: 待读\nrating: 4.5\ndue: 2026-12-06\ndone: \"false\"\ntopics: [LLM, Rust]"
        );
        assert_eq!(
            convert_field_to_property_type_in_yaml(yaml, "status", PropertyType::Number),
            "status:\nrating: 4.5\ndue: 2026-12-06\ndone: false\ntopics: [LLM, Rust]"
        );
        assert_eq!(
            convert_field_to_property_type_in_yaml(yaml, "rating", PropertyType::Number),
            yaml
        );
        assert_eq!(
            convert_field_to_property_type_in_yaml(yaml, "due", PropertyType::Date),
            yaml
        );
        assert_eq!(
            convert_field_to_property_type_in_yaml(yaml, "topics", PropertyType::Select),
            "status: 待读\nrating: 4.5\ndue: 2026-12-06\ndone: false\ntopics: LLM, Rust"
        );
    }
}
