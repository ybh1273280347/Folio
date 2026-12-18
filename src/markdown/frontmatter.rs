//! Lossless YAML Front Matter extraction, display parsing, and reassembly.

use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    rc::Rc,
    sync::Arc,
};

use chrono::{Datelike, Local, NaiveDate};
use folio_ui::DropdownSearchField;
use gpui_kit::{
    Anchor, Bounds, ClickEvent, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle,
    SharedString, anchored, canvas, deferred, point,
};
use markdown_editor::split_frontmatter;

use crate::database::model::{PropertySchema, PropertyType};
use crate::ui::{RADIUS, SPACING};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FrontMatterValue {
    Text(String),
    Bool(bool),
    List(Arc<[String]>),
    Raw(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FrontMatterEntry {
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
    if raw.starts_with('"') && let Ok(value) = serde_json::from_str::<String>(raw) {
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
    !item.starts_with(['[', '{', '*', '&', '!', '|', '>'])
        && split_key_value(item).is_none()
}

/// Lightweight display parser for top-level YAML Front Matter fields.
pub(crate) fn parse_entries(yaml: &str) -> Vec<FrontMatterEntry> {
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
                let indent = next.bytes().take_while(|b| *b == b' ' || *b == b'\t').count();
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
                    || line.strip_prefix("- ").is_some_and(|item| {
                        is_simple_list_item(split_yaml_comment(item).0)
                    })
            })
            {
                let items: Vec<_> = non_empty
                    .into_iter()
                    .filter_map(|l| {
                        let item = scalar_text(split_yaml_comment(l.strip_prefix("- ").unwrap_or("")).0);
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
            if next.starts_with([' ', '\t']) && !next.trim().is_empty() && !next.trim_start().starts_with('#') {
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
pub(crate) fn toggle_bool_in_yaml(yaml: &str, target_key: &str, next: bool) -> String {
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

pub(crate) type TagColorLookup =
    Arc<dyn Fn(&str, &gpui_kit::App) -> Option<(u32, u32)> + Send + Sync>;
pub(crate) type TagPicker =
    Arc<dyn Fn(&mut gpui_kit::Window, &mut gpui_kit::App) + Send + Sync>;

#[derive(Clone)]
pub(crate) struct PropertySchemaBridge {
    pub list: Arc<
        dyn Fn(&gpui_kit::App) -> Vec<crate::database::model::PropertySchema> + Send + Sync,
    >,
    pub upsert: Arc<
        dyn Fn(crate::database::model::PropertySchema, &mut gpui_kit::App) + Send + Sync,
    >,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldType {
    Text,
    List,
    Bool,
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

fn yaml_line_ending(yaml: &str) -> &'static str {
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

fn format_yaml_scalar(value: &str) -> String {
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
    let needs_quote = trimmed.starts_with(['-', '?', ':', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`', '[', '{'])
        || trimmed.contains(": ")
        || trimmed.contains(" #")
        || trimmed.chars().any(char::is_control);
    if needs_quote {
        serde_json::to_string(trimmed).expect("string can be JSON-quoted")
    } else {
        trimmed.to_owned()
    }
}

pub(crate) fn set_text_value_in_yaml(yaml: &str, target_key: &str, new_val: &str) -> String {
    let lines: Vec<&str> = yaml.lines().collect();
    let Some((start, end, _)) = find_key_line_span(&lines, target_key) else {
        return yaml.to_owned();
    };
    let (key_prefix, raw) = split_key_value(lines[start]).expect("field span begins at its key");
    let (_, comment) = split_yaml_comment(raw);
    let formatted = format_yaml_scalar(new_val);
    let replacement = if formatted.is_empty() {
        format!("{key_prefix}:{comment}")
    } else {
        format!("{key_prefix}: {formatted}{comment}")
    };
    replace_yaml_lines(yaml, start, end, &replacement)
}

pub(crate) fn rename_key_in_yaml(yaml: &str, old_key: &str, new_key: &str) -> String {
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

pub(crate) fn remove_key_in_yaml(yaml: &str, target_key: &str) -> String {
    let lines: Vec<&str> = yaml.lines().collect();
    let Some((start, end, _)) = find_key_line_span(&lines, target_key) else {
        return yaml.to_owned();
    };
    replace_yaml_lines(yaml, start, end, "")
}

pub(crate) fn set_list_in_yaml(yaml: &str, target_key: &str, items: &[String]) -> String {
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

pub(crate) fn convert_field_type_in_yaml(
    yaml: &str,
    target_key: &str,
    target: FieldType,
) -> String {
    let current = parse_entries(yaml)
        .into_iter()
        .find(|e| e.key == target_key)
        .map(|e| e.value);
    match target {
        FieldType::Bool => {
            let next = match current {
                Some(FrontMatterValue::Bool(b)) => b,
                Some(FrontMatterValue::Text(t)) => t.eq_ignore_ascii_case("true"),
                _ => false,
            };
            set_text_value_in_yaml(yaml, target_key, if next { "true" } else { "false" })
        }
        FieldType::List => {
            let items = match current {
                Some(FrontMatterValue::List(items)) => items.to_vec(),
                Some(FrontMatterValue::Text(t)) if !t.trim().is_empty() => t
                    .split(',')
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect(),
                Some(FrontMatterValue::Bool(b)) => vec![b.to_string()],
                _ => Vec::new(),
            };
            set_list_in_yaml(yaml, target_key, &items)
        }
        FieldType::Text => {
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
            let (key_prefix, raw) = split_key_value(lines[start]).expect("field span begins at its key");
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
                format!("{key_prefix}: {}", format_yaml_scalar(&text))
            };
            replace_yaml_lines(yaml, start, end, &format!("{replacement}{comment}"))
        }
    }
}

pub(crate) fn convert_field_to_property_type_in_yaml(
    yaml: &str,
    target_key: &str,
    target: PropertyType,
) -> String {
    match target {
        PropertyType::Bool => convert_field_type_in_yaml(yaml, target_key, FieldType::Bool),
        PropertyType::MultiSelect => convert_field_type_in_yaml(yaml, target_key, FieldType::List),
        PropertyType::Text | PropertyType::Select | PropertyType::Url => {
            convert_field_type_in_yaml(yaml, target_key, FieldType::Text)
        }
        PropertyType::Number => {
            let text_yaml = convert_field_type_in_yaml(yaml, target_key, FieldType::Text);
            let current = parse_entries(&text_yaml)
                .into_iter()
                .find(|e| e.key == target_key)
                .and_then(|e| match e.value {
                    FrontMatterValue::Text(t) => Some(t),
                    _ => None,
                })
                .unwrap_or_default();
            if current.trim().parse::<f64>().is_ok() || current.trim().is_empty() {
                text_yaml
            } else {
                set_text_value_in_yaml(&text_yaml, target_key, "")
            }
        }
        PropertyType::Date => {
            let text_yaml = convert_field_type_in_yaml(yaml, target_key, FieldType::Text);
            let current = parse_entries(&text_yaml)
                .into_iter()
                .find(|e| e.key == target_key)
                .and_then(|e| match e.value {
                    FrontMatterValue::Text(t) => Some(t),
                    _ => None,
                })
                .unwrap_or_default();
            if current.trim().is_empty() || looks_like_iso_date(current.trim()) {
                text_yaml
            } else {
                set_text_value_in_yaml(&text_yaml, target_key, "")
            }
        }
    }
}

fn looks_like_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 10
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
}

fn resolve_entry_property_type(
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
            } else if !t.is_empty() && t.parse::<f64>().is_ok_and(f64::is_finite) {
                PropertyType::Number
            } else {
                PropertyType::Text
            }
        }
        FrontMatterValue::Raw(_) => return None,
    })
}

fn days_in_ym(year: i32, month: u32) -> u32 {
    let (next_y, next_m) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let start = NaiveDate::from_ymd_opt(year, month, 1).unwrap();
    let end = NaiveDate::from_ymd_opt(next_y, next_m, 1).unwrap();
    (end - start).num_days().max(28) as u32
}

pub(crate) fn append_key_in_yaml(yaml: &str, key: &str, as_list: bool) -> String {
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum InlineTarget {
    Key(String),
    TextValue(String),
    AddListItem(String),
    NewRowKey,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum FmPopover {
    TypeMenu(String),
    SelectPicker { key: String, multi: bool },
    DatePicker { key: String, year: i32, month: u32 },
}

struct FrontMatterInlineState {
    editing: Option<InlineTarget>,
    popover: Option<FmPopover>,
    popover_anchor: Option<Point<Pixels>>,
    popover_trigger_key: Option<SharedString>,
    popover_seq: usize,
    anchors: Rc<RefCell<HashMap<SharedString, Bounds<Pixels>>>>,
    input: gpui_kit::Entity<gpui_kit::component::input::InputState>,
    picker_input: gpui_kit::Entity<gpui_kit::component::input::InputState>,
    yaml_snapshot: SharedString,
    parsed_yaml: Option<(SharedString, Arc<[FrontMatterEntry]>)>,
    block: markdown_editor::BlockId,
    editor: gpui_kit::WeakEntity<markdown_editor::BlockEditorState>,
    pick_tags: TagPicker,
    schema_bridge: Option<PropertySchemaBridge>,
    _sub: gpui_kit::Subscription,
    _picker_sub: gpui_kit::Subscription,
}

impl FrontMatterInlineState {
    fn new(
        block: markdown_editor::BlockId,
        editor: gpui_kit::WeakEntity<markdown_editor::BlockEditorState>,
        pick_tags: TagPicker,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> Self {
        use gpui_kit::AppContext as _;
        use gpui_kit::component::input::{InputEvent, InputState};
        let input = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe_in(&input, window, |this, state, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Change => {
                    if this.editing == Some(InlineTarget::NewRowKey) {
                        cx.notify();
                    }
                }
                InputEvent::PressEnter { .. } => {
                    let val = state.read(cx).value().to_string();
                    this.commit_value(val, true, window, cx);
                }
                InputEvent::Blur => {
                    if this.editing.is_some() {
                        let val = state.read(cx).value().to_string();
                        this.commit_value(val, false, window, cx);
                    }
                }
                _ => {}
            }
        });

        let picker_input = cx.new(|cx| InputState::new(window, cx));
        let picker_sub = cx.subscribe_in(
            &picker_input,
            window,
            |this, state, event: &InputEvent, window, cx| match event {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => {
                    let raw = state.read(cx).value().trim().to_owned();
                    match this.popover.clone() {
                        Some(FmPopover::SelectPicker { key, multi }) => {
                            if raw.is_empty() {
                                return;
                            }
                            this.pick_or_create_select_option(&key, &raw, multi, window, cx);
                            if multi {
                                state.update(cx, |i, cx| i.set_value(String::new(), window, cx));
                            }
                        }
                        Some(FmPopover::DatePicker { key, .. }) => {
                            let next_yaml = set_text_value_in_yaml(&this.yaml_snapshot, &key, &raw);
                            this.apply_yaml(next_yaml, cx);
                            this.close_popover(cx);
                        }
                        _ => {}
                    }
                }
                _ => {}
            },
        );

        Self {
            editing: None,
            popover: None,
            popover_anchor: None,
            popover_trigger_key: None,
            popover_seq: 0,
            anchors: Rc::new(RefCell::new(HashMap::new())),
            input,
            picker_input,
            yaml_snapshot: SharedString::default(),
            parsed_yaml: None,
            block,
            editor,
            pick_tags,
            schema_bridge: None,
            _sub: sub,
            _picker_sub: picker_sub,
        }
    }

    fn apply_yaml(&mut self, next_yaml: String, cx: &mut gpui_kit::Context<Self>) {
        if next_yaml.as_str() == self.yaml_snapshot.as_ref() {
            return;
        }
        self.yaml_snapshot = next_yaml.clone().into();
        let block = self.block;
        let _ = self.editor.update(cx, |ed, cx| {
            ed.replace_plain_block_text(block, next_yaml, cx);
        });
    }

    fn schema_for(&self, key: &str, cx: &gpui_kit::App) -> Option<PropertySchema> {
        let bridge = self.schema_bridge.as_ref()?;
        (bridge.list)(cx).into_iter().find(|s| s.key == key)
    }

    fn upsert_schema(&self, schema: PropertySchema, cx: &mut gpui_kit::App) {
        if let Some(bridge) = &self.schema_bridge {
            (bridge.upsert)(schema, cx);
        }
    }

    fn anchor_marker(&self, key: impl Into<SharedString>) -> gpui_kit::AnyElement {
        use gpui_kit::{IntoElement as _, Styled as _};
        let record = self.anchors.clone();
        let key: SharedString = key.into();
        canvas(
            move |bounds, _, _| {
                record.borrow_mut().insert(key.clone(), bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    fn open_popover(
        &mut self,
        trigger_key: &str,
        next: FmPopover,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        if self.popover.is_some() && self.popover_trigger_key.as_deref() == Some(trigger_key) {
            self.close_popover(cx);
            return;
        }
        let pos = self
            .anchors
            .borrow()
            .get(trigger_key)
            .copied()
            .map(|b| point(b.left(), b.bottom() + gpui_kit::px(4.)))
            .unwrap_or_else(|| point(gpui_kit::px(160.), gpui_kit::px(120.)));
        self.popover_seq = self.popover_seq.wrapping_add(1);
        self.popover = Some(next);
        self.popover_anchor = Some(pos);
        self.popover_trigger_key = Some(trigger_key.to_owned().into());
        self.editing = None;
        cx.notify();
    }

    fn close_popover(&mut self, cx: &mut gpui_kit::Context<Self>) {
        if self.popover.take().is_some() {
            self.popover_anchor = None;
            self.popover_trigger_key = None;
            cx.notify();
        }
    }

    fn pick_or_create_select_option(
        &mut self,
        key: &str,
        option: &str,
        multi: bool,
        _window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let clean = option.trim();
        if clean.is_empty() {
            return;
        }
        let mut schema = self.schema_for(key, cx).unwrap_or_else(|| {
            PropertySchema::new(
                key.to_owned(),
                if multi {
                    PropertyType::MultiSelect
                } else {
                    PropertyType::Select
                },
            )
        });
        let matched = schema
            .options
            .iter()
            .find(|o| o.value.eq_ignore_ascii_case(clean))
            .map(|o| o.value.clone());
        let chosen = match matched {
            Some(existing) => existing,
            None => {
                if schema.ensure_option(clean) {
                    self.upsert_schema(schema, cx);
                }
                clean.to_owned()
            }
        };
        if multi {
            let mut items = parse_entries(&self.yaml_snapshot)
                .into_iter()
                .find(|e| e.key == key)
                .and_then(|e| match e.value {
                    FrontMatterValue::List(v) => Some(v.to_vec()),
                    FrontMatterValue::Text(t) if !t.trim().is_empty() => t
                        .split(',')
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .into(),
                    _ => None,
                })
                .unwrap_or_default();
            if let Some(pos) = items.iter().position(|x| x.eq_ignore_ascii_case(&chosen)) {
                items.remove(pos);
            } else {
                items.push(chosen);
            }
            let next_yaml = set_list_in_yaml(&self.yaml_snapshot, key, &items);
            self.apply_yaml(next_yaml, cx);
        } else {
            let next_yaml = set_text_value_in_yaml(&self.yaml_snapshot, key, &chosen);
            self.apply_yaml(next_yaml, cx);
            self.close_popover(cx);
        }
        cx.notify();
    }

    fn start(
        &mut self,
        target: InlineTarget,
        initial: String,
        placeholder: &'static str,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.popover = None;
        self.popover_anchor = None;
        self.popover_trigger_key = None;
        self.editing = Some(target);
        self.input.update(cx, |input, cx| {
            input.set_placeholder(placeholder, window, cx);
            input.set_value(initial, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut gpui_kit::Context<Self>) {
        self.editing = None;
        cx.notify();
    }

    fn add_row_with_key(
        &mut self,
        raw_key: &str,
        from_enter: bool,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        self.editing = None;
        let key = raw_key.trim().to_owned();
        if key.is_empty() {
            cx.notify();
            return;
        }
        let is_tags = key.eq_ignore_ascii_case("tags");
        let schema_ty = self.schema_for(&key, cx).map(|s| s.ty);
        let as_list = is_tags
            || key.eq_ignore_ascii_case("aliases")
            || schema_ty == Some(PropertyType::MultiSelect);
        let mut next_yaml = append_key_in_yaml(&self.yaml_snapshot, &key, as_list);
        if schema_ty == Some(PropertyType::Bool) {
            next_yaml = toggle_bool_in_yaml(&next_yaml, &key, false);
        }
        self.apply_yaml(next_yaml, cx);
        if from_enter {
            if is_tags {
                let pick_tags = self.pick_tags.clone();
                window.defer(cx, move |window, cx| pick_tags(window, cx));
                cx.notify();
            } else if matches!(schema_ty, Some(PropertyType::Bool | PropertyType::Select | PropertyType::Date)) {
                cx.notify();
            } else if as_list && schema_ty != Some(PropertyType::MultiSelect) {
                self.start(
                    InlineTarget::AddListItem(key),
                    String::new(),
                    crate::i18n::markdown::FM_ADD_ITEM_PLACEHOLDER.get(),
                    window,
                    cx,
                );
            } else if !as_list {
                self.start(
                    InlineTarget::TextValue(key),
                    String::new(),
                    "",
                    window,
                    cx,
                );
            }
        }
    }

    fn commit_value(
        &mut self,
        raw: String,
        from_enter: bool,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) {
        let Some(target) = self.editing.take() else {
            return;
        };
        let yaml = self.yaml_snapshot.clone();
        match target {
            InlineTarget::Key(old_key) => {
                let next_yaml = rename_key_in_yaml(&yaml, &old_key, &raw);
                self.apply_yaml(next_yaml, cx);
            }
            InlineTarget::TextValue(key) => {
                let next_yaml = set_text_value_in_yaml(&yaml, &key, &raw);
                self.apply_yaml(next_yaml, cx);
            }
            InlineTarget::AddListItem(key) => {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    let mut items = parse_entries(&yaml)
                        .into_iter()
                        .find(|e| e.key == key)
                        .and_then(|e| match e.value {
                            FrontMatterValue::List(v) => Some(v.to_vec()),
                            _ => None,
                        })
                        .unwrap_or_default();
                    for part in trimmed.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        if !items.iter().any(|existing| existing.eq_ignore_ascii_case(part)) {
                            items.push(part.to_owned());
                        }
                    }
                    let next_yaml = set_list_in_yaml(&yaml, &key, &items);
                    self.apply_yaml(next_yaml, cx);
                    if from_enter {
                        self.start(
                            InlineTarget::AddListItem(key),
                            String::new(),
                            crate::i18n::markdown::FM_ADD_ITEM_PLACEHOLDER.get(),
                            window,
                            cx,
                        );
                        return;
                    }
                }
            }
            InlineTarget::NewRowKey => {
                self.add_row_with_key(&raw, from_enter, window, cx);
                return;
            }
        }
        cx.notify();
    }
}

/// Render an Obsidian-style Properties view inside the block editor, unified with
/// project-level `.base` property schemas across all 7 database property types.
pub(crate) fn render_preview(
    block: markdown_editor::BlockId,
    yaml: SharedString,
    editor: gpui_kit::WeakEntity<markdown_editor::BlockEditorState>,
    editor_font: &str,
    tag_colors: Option<TagColorLookup>,
    pick_tags: TagPicker,
    schema_bridge: Option<PropertySchemaBridge>,
    window: &mut gpui_kit::Window,
    cx: &mut gpui_kit::App,
) -> gpui_kit::AnyElement {
    use crate::database::cell_editor::{property_type_icon, render_colored_pill};
    use crate::i18n::database as i18n_db;
    use crate::ui::{PopoverDirection, popover_card, popover_enter};
    use gpui_kit::assets::IconName;
    use gpui_kit::base::StyledExt as _;
    use gpui_kit::component::{
        Sizable as _,
        button::{Button, ButtonVariants as _},
        input::Input,
    };
    use gpui_kit::prelude::FluentBuilder as _;
    use gpui_kit::{
        AnyElement, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
        StatefulInteractiveElement, Styled, div, px, relative,
    };

    let inline_state = window.use_keyed_state(
        ("fm-inline-state", block.as_u64() as usize),
        cx,
        |window, cx| FrontMatterInlineState::new(block, editor.clone(), pick_tags.clone(), window, cx),
    );
    let entries = inline_state.update(cx, |state, _| {
        state.yaml_snapshot = yaml.clone();
        state.schema_bridge = schema_bridge.clone();
        if let Some((source, entries)) = &state.parsed_yaml && *source == yaml {
            return entries.clone();
        }
        let entries: Arc<[FrontMatterEntry]> = parse_entries(&yaml).into();
        state.parsed_yaml = Some((yaml.clone(), entries.clone()));
        entries
    });

    let project_schemas: Vec<PropertySchema> = schema_bridge
        .as_ref()
        .map(|b| (b.list)(cx))
        .unwrap_or_default();

    let (
        editing_target,
        active_popover,
        popover_anchor,
        popover_trigger_key,
        popover_seq,
        anchors_ref,
        input_entity,
        picker_input_entity,
    ) = {
        let s = inline_state.read(cx);
        (
            s.editing.clone(),
            s.popover.clone(),
            s.popover_anchor,
            s.popover_trigger_key.clone(),
            s.popover_seq,
            s.anchors.clone(),
            s.input.clone(),
            s.picker_input.clone(),
        )
    };

    let palette = crate::theme::palette();
    let dark = palette.is_dark();
    let muted = gpui_kit::rgb(palette.muted);
    let text_color = gpui_kit::rgb(palette.text);
    let accent = gpui_kit::rgb(palette.accent);
    let danger = gpui_kit::rgb(palette.danger);
    let hover_bg = gpui_kit::rgb(palette.hover);
    let row_hover = gpui_kit::rgb(palette.text).opacity(if dark { 0.04 } else { 0.025 });
    let subtle_tint = gpui_kit::rgb(palette.text).opacity(if dark { 0.045 } else { 0.022 });
    let divider = palette.divider();
    let mono_font: SharedString = crate::model::monospace_family(editor_font).to_owned().into();

    let body_px = f32::from(window.text_style().font_size.to_pixels(window.rem_size())).max(12.0);
    let key_px = (body_px * 0.82).max(11.0);
    let val_px = (body_px * 0.88).max(11.5);
    let pill_px = (body_px * 0.78).max(10.5);
    let icon_px = (body_px * 0.80).max(11.0);
    let check_px = (body_px * 0.88).max(13.0);

    let max_key_chars = entries
        .iter()
        .map(|e| e.key.chars().count())
        .max()
        .unwrap_or(6);
    let key_col_w = ((max_key_chars as f32) * key_px * 0.56 + body_px * 2.1)
        .clamp(body_px * 6.5, body_px * 12.5);

    let mut rows = div()
        .group("fm-block")
        .w_full()
        .pb(px(body_px * 0.4))
        .mb(px(body_px * 0.15))
        .flex()
        .flex_col()
        .gap(px(2.));

    let esc_state = inline_state.clone();
    rows = rows.on_key_down(move |ev: &KeyDownEvent, _, cx| {
        if ev.keystroke.key == "escape" {
            esc_state.update(cx, |s, cx| {
                s.close_popover(cx);
                s.cancel(cx);
            });
            cx.stop_propagation();
        }
    });

    for (ix, entry) in entries.iter().enumerate() {
        let key_name = entry.key.clone();
        let is_tags_field = key_name.eq_ignore_ascii_case("tags");
        let schema_opt = project_schemas.iter().find(|s| s.key == key_name);
        let prop_ty = resolve_entry_property_type(entry, schema_opt);
        let key_icon = if is_tags_field {
            IconName::Tag
        } else if let Some(ty) = prop_ty {
            property_type_icon(ty)
        } else {
            IconName::Code
        };

        let is_editing_key = editing_target == Some(InlineTarget::Key(key_name.clone()));
        let is_editing_text = editing_target == Some(InlineTarget::TextValue(key_name.clone()));
        let is_adding_item = editing_target == Some(InlineTarget::AddListItem(key_name.clone()));

        let row_group_name = SharedString::from(format!("fm-row-grp-{ix}"));
        let value_el: AnyElement = match &entry.value {
            FrontMatterValue::Raw(raw) => div()
                .flex_1()
                .min_w_0()
                .px(px(8.))
                .py(px(3.))
                .rounded(RADIUS.chip)
                .bg(subtle_tint)
                .font_family(mono_font.clone())
                .text_size(px(pill_px))
                .line_height(relative(1.45))
                .text_color(text_color.opacity(0.9))
                .child(raw.clone())
                .into_any_element(),
            _ if is_tags_field => {
                let items = match &entry.value {
                    FrontMatterValue::List(items) => items.to_vec(),
                    FrontMatterValue::Text(t) if !t.trim().is_empty() => t
                        .split(',')
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect(),
                    _ => Vec::new(),
                };
                render_fm_list_value(
                    block,
                    ix,
                    key_name.clone(),
                    true,
                    &items,
                    None,
                    is_adding_item,
                    yaml.clone(),
                    editor.clone(),
                    inline_state.clone(),
                    input_entity.clone(),
                    picker_input_entity.clone(),
                    tag_colors.as_ref(),
                    pick_tags.clone(),
                    palette,
                    body_px,
                    pill_px,
                    cx,
                )
            }
            _ => match prop_ty.unwrap_or(PropertyType::Text) {
                PropertyType::Bool => {
                    let val = match &entry.value {
                        FrontMatterValue::Bool(b) => *b,
                        FrontMatterValue::Text(t) => t.trim().eq_ignore_ascii_case("true"),
                        _ => false,
                    };
                    let toggle_editor = editor.clone();
                    let toggle_yaml = yaml.clone();
                    let toggle_key = key_name.clone();
                    let next_val = !val;
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .pt(px(2.))
                        .child(
                            div()
                                .id(("fm-bool", (block.as_u64() as usize).wrapping_add(ix + 1)))
                                .size(px(check_px))
                                .rounded(RADIUS.chip)
                                .border_1()
                                .border_color(if val { accent } else { muted.opacity(0.45) })
                                .bg(if val { accent } else { accent.opacity(0.0) })
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    let next_yaml =
                                        toggle_bool_in_yaml(&toggle_yaml, &toggle_key, next_val);
                                    let _ = toggle_editor.update(cx, |editor, cx| {
                                        editor.replace_plain_block_text(block, next_yaml, cx);
                                    });
                                })
                                .children(val.then(|| {
                                    crate::ui::icon(IconName::Check)
                                        .size(px(check_px * 0.72))
                                        .text_color(gpui_kit::white())
                                })),
                        )
                        .into_any_element()
                }
                PropertyType::Select => {
                    let current = match &entry.value {
                        FrontMatterValue::Text(t) => t.trim().to_owned(),
                        FrontMatterValue::List(items) => items.first().cloned().unwrap_or_default(),
                        FrontMatterValue::Bool(b) => b.to_string(),
                        FrontMatterValue::Raw(r) => r.trim().to_owned(),
                    };
                    let trigger_key = format!("fm-sel:{}:{}", block.as_u64(), key_name);
                    let marker = inline_state.read(cx).anchor_marker(trigger_key.clone());
                    let open_state = inline_state.clone();
                    let open_key = key_name.clone();
                    let picker = picker_input_entity.clone();
                    let color = schema_opt.and_then(|s| s.option_color(&current)).unwrap_or(0);

                    div()
                        .id(("fm-sel-btn", (block.as_u64() as usize).wrapping_mul(37).wrapping_add(ix)))
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .min_h(px(val_px * 1.45))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .child(marker)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            picker.update(cx, |i, cx| {
                                i.set_placeholder(i18n_db::PLACEHOLDER_OPTION_SEARCH.get(), window, cx);
                                i.set_value(String::new(), window, cx);
                                i.focus(window, cx);
                            });
                            open_state.update(cx, |s, cx| {
                                s.open_popover(
                                    &trigger_key,
                                    FmPopover::SelectPicker {
                                        key: open_key.clone(),
                                        multi: false,
                                    },
                                    cx,
                                );
                            });
                        })
                        .child(if current.is_empty() {
                            div()
                                .text_size(px(pill_px))
                                .text_color(muted.opacity(0.45))
                                .opacity(0.)
                                .group_hover(row_group_name.clone(), |s| s.opacity(1.))
                                .child(i18n_db::PLACEHOLDER_PICK_OPTION.get())
                                .into_any_element()
                        } else {
                            render_colored_pill(&current, color, None, dark, pill_px)
                        })
                        .into_any_element()
                }
                PropertyType::MultiSelect => {
                    let items: Vec<String> = match &entry.value {
                        FrontMatterValue::List(items) => items.to_vec(),
                        FrontMatterValue::Text(t) if !t.trim().is_empty() => t
                            .split(',')
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                            .collect(),
                        FrontMatterValue::Bool(b) => vec![b.to_string()],
                        _ => Vec::new(),
                    };
                    render_fm_list_value(
                        block,
                        ix,
                        key_name.clone(),
                        false,
                        &items,
                        schema_opt,
                        is_adding_item,
                        yaml.clone(),
                        editor.clone(),
                        inline_state.clone(),
                        input_entity.clone(),
                        picker_input_entity.clone(),
                        tag_colors.as_ref(),
                        pick_tags.clone(),
                        palette,
                        body_px,
                        pill_px,
                        cx,
                    )
                }
                PropertyType::Date => {
                    let current = match &entry.value {
                        FrontMatterValue::Text(t) => t.trim().to_owned(),
                        FrontMatterValue::List(items) => items.first().cloned().unwrap_or_default(),
                        FrontMatterValue::Bool(b) => b.to_string(),
                        FrontMatterValue::Raw(r) => r.trim().to_owned(),
                    };
                    let trigger_key = format!("fm-date:{}:{}", block.as_u64(), key_name);
                    let marker = inline_state.read(cx).anchor_marker(trigger_key.clone());
                    let open_state = inline_state.clone();
                    let open_key = key_name.clone();
                    let cur_for_click = current.clone();
                    let picker = picker_input_entity.clone();
                    let today = Local::now().date_naive();
                    let parsed = NaiveDate::parse_from_str(
                        current.get(..10).unwrap_or(""),
                        "%Y-%m-%d",
                    )
                    .unwrap_or(today);

                    div()
                        .id(("fm-date-btn", (block.as_u64() as usize).wrapping_mul(41).wrapping_add(ix)))
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .min_h(px(val_px * 1.45))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_size(px(val_px))
                        .child(marker)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            picker.update(cx, |i, cx| {
                                i.set_placeholder(i18n_db::PLACEHOLDER_DATE.get(), window, cx);
                                i.set_value(cur_for_click.clone(), window, cx);
                                i.focus(window, cx);
                            });
                            open_state.update(cx, |s, cx| {
                                s.open_popover(
                                    &trigger_key,
                                    FmPopover::DatePicker {
                                        key: open_key.clone(),
                                        year: parsed.year(),
                                        month: parsed.month(),
                                    },
                                    cx,
                                );
                            });
                        })
                        .child(if current.is_empty() {
                            div()
                                .text_size(px(pill_px))
                                .text_color(muted.opacity(0.45))
                                .opacity(0.)
                                .group_hover(row_group_name.clone(), |s| s.opacity(1.))
                                .child(i18n_db::PLACEHOLDER_DATE.get())
                                .into_any_element()
                        } else {
                            div().text_color(text_color).child(current).into_any_element()
                        })
                        .into_any_element()
                }
                PropertyType::Url => {
                    let text = entry_as_scalar(&entry.value);
                    if is_editing_text {
                        render_inline_text_input(&input_entity, val_px, text_color)
                    } else {
                        let click_state = inline_state.clone();
                        let click_key = key_name.clone();
                        let click_text = text.clone();
                        let open_url = text.clone();
                        let can_open = open_url.starts_with("http://") || open_url.starts_with("https://");
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .id(("fm-val", (block.as_u64() as usize).wrapping_mul(31).wrapping_add(ix)))
                                    .flex_1()
                                    .min_w_0()
                                    .min_h(px(val_px * 1.45))
                                    .cursor_text()
                                    .text_size(px(val_px))
                                    .line_height(relative(1.5))
                                    .text_color(palette.link_color())
                                    .when(!text.is_empty(), |d| d.underline())
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(move |ev: &ClickEvent, window, cx| {
                                        cx.stop_propagation();
                                        if (ev.modifiers().control || ev.modifiers().platform)
                                            && (click_text.starts_with("http://")
                                                || click_text.starts_with("https://"))
                                        {
                                            cx.open_url(&click_text);
                                            return;
                                        }
                                        click_state.update(cx, |s, cx| {
                                            s.start(
                                                InlineTarget::TextValue(click_key.clone()),
                                                click_text.clone(),
                                                "",
                                                window,
                                                cx,
                                            );
                                        });
                                    })
                                    .child(text),
                            )
                            .when(can_open, |d| {
                                d.child(
                                    div()
                                        .id(("fm-url-open", (block.as_u64() as usize).wrapping_mul(47).wrapping_add(ix)))
                                        .size(px(20.))
                                        .flex_shrink_0()
                                        .rounded(RADIUS.chip)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .opacity(0.)
                                        .group_hover(row_group_name.clone(), |s| s.opacity(1.))
                                        .text_color(muted)
                                        .hover(move |s| s.bg(row_hover).text_color(text_color))
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            cx.open_url(&open_url);
                                        })
                                        .child(crate::ui::icon(IconName::ExternalLink).size(px(11.5))),
                                )
                            })
                            .into_any_element()
                    }
                }
                PropertyType::Text | PropertyType::Number => {
                    let text = entry_as_scalar(&entry.value);
                    if is_editing_text {
                        render_inline_text_input(&input_entity, val_px, text_color)
                    } else {
                        let click_state = inline_state.clone();
                        let click_key = key_name.clone();
                        let click_text = text.clone();
                        div()
                            .id(("fm-val", (block.as_u64() as usize).wrapping_mul(31).wrapping_add(ix)))
                            .flex_1()
                            .min_w_0()
                            .min_h(px(val_px * 1.45))
                            .cursor_text()
                            .text_size(px(val_px))
                            .line_height(relative(1.5))
                            .text_color(text_color)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                click_state.update(cx, |s, cx| {
                                    s.start(
                                        InlineTarget::TextValue(click_key.clone()),
                                        click_text.clone(),
                                        "",
                                        window,
                                        cx,
                                    );
                                });
                            })
                            .child(text)
                            .into_any_element()
                    }
                }
            },
        };

        let icon_state = inline_state.clone();
        let icon_key = key_name.clone();
        let type_trigger_key = format!("fm-type:{}:{}", block.as_u64(), key_name);
        let type_marker = inline_state.read(cx).anchor_marker(type_trigger_key.clone());
        let key_el: AnyElement = if is_editing_key {
            div()
                .flex_1()
                .min_w_0()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Input::new(&input_entity)
                        .appearance(false)
                        .bordered(false)
                        .px_0()
                        .py_0()
                        .h(px(key_px * 1.45))
                        .text_size(px(key_px))
                        .text_color(text_color),
                )
                .into_any_element()
        } else {
            let rename_state = inline_state.clone();
            let rename_key = key_name.clone();
            div()
                .id(("fm-key", (block.as_u64() as usize).wrapping_mul(29).wrapping_add(ix)))
                .flex_1()
                .min_w_0()
                .cursor_text()
                .text_size(px(key_px))
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    rename_state.update(cx, |s, cx| {
                        s.start(
                            InlineTarget::Key(rename_key.clone()),
                            rename_key.clone(),
                            crate::i18n::markdown::FM_KEY_PLACEHOLDER.get(),
                            window,
                            cx,
                        );
                    });
                })
                .child(key_name.clone())
                .into_any_element()
        };

        rows = rows.child(
            div()
                .id(("fm-row", (block.as_u64() as usize).wrapping_mul(13).wrapping_add(ix)))
                .group(row_group_name.clone())
                .w_full()
                .px(px(4.))
                .py(px(body_px * 0.22))
                .rounded(RADIUS.chip)
                .hover(move |s| s.bg(row_hover))
                .flex()
                .items_start()
                .gap(px(body_px * 0.75))
                .child(
                    div()
                        .w(px(key_col_w))
                        .flex_shrink_0()
                        .pt(px(body_px * 0.12))
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .text_color(muted)
                        .child(
                            div()
                                .id(("fm-type-btn", (block.as_u64() as usize).wrapping_mul(19).wrapping_add(ix)))
                                .relative()
                                .size(px(icon_px * 1.4))
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(row_hover).text_color(text_color))
                                .child(type_marker)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    icon_state.update(cx, |s, cx| {
                                        s.open_popover(
                                            &type_trigger_key,
                                            FmPopover::TypeMenu(icon_key.clone()),
                                            cx,
                                        );
                                    });
                                })
                                .child(
                                    crate::ui::icon(key_icon)
                                        .size(px(icon_px))
                                        .text_color(muted.opacity(0.7)),
                                ),
                        )
                        .child(key_el),
                )
                .child(value_el),
        );
    }

    // Bottom "+ Add property" trigger (or inline key input + schema suggestions when active)
    if editing_target == Some(InlineTarget::NewRowKey) {
        let new_key_anchor = format!("fm-new-key:{}", block.as_u64());
        let new_key_marker = inline_state.read(cx).anchor_marker(new_key_anchor.clone());
        let query = input_entity.read(cx).value().trim().to_lowercase();
        let existing_keys: BTreeSet<String> = entries
            .iter()
            .map(|e| e.key.to_lowercase())
            .collect();
        let suggestions: Vec<PropertySchema> = project_schemas
            .iter()
            .filter(|s| {
                !existing_keys.contains(&s.key.to_lowercase())
                    && (query.is_empty() || s.key.to_lowercase().contains(&query))
            })
            .take(6)
            .cloned()
            .collect();

        rows = rows.child(
            div()
                .relative()
                .w_full()
                .px(px(4.))
                .py(px(body_px * 0.22))
                .flex()
                .items_center()
                .gap(px(5.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    crate::ui::icon(IconName::Plus)
                        .size(px(icon_px))
                        .text_color(muted.opacity(0.6)),
                )
                .child(
                    div()
                        .relative()
                        .w(px(key_col_w))
                        .child(new_key_marker)
                        .child(
                            Input::new(&input_entity)
                                .appearance(false)
                                .bordered(false)
                                .px_0()
                                .py_0()
                                .h(px(key_px * 1.45))
                                .text_size(px(key_px))
                                .text_color(text_color),
                        ),
                ),
        );

        if !suggestions.is_empty()
            && let Some(pos) = anchors_ref
                .borrow()
                .get(new_key_anchor.as_str())
                .copied()
                .map(|b| point(b.left(), b.bottom() + px(4.)))
        {
            let mut sug_card = popover_card("fm-new-key-suggestions")
                .w(px(210.))
                .p(SPACING.inline_tight)
                .flex()
                .flex_col()
                .gap(SPACING.inline_tight);
            for (six, sch) in suggestions.iter().enumerate() {
                let pick_state = inline_state.clone();
                let pick_key = sch.key.clone();
                sug_card = sug_card.child(
                    div()
                        .id(("fm-sug", six))
                        .h(px(26.))
                        .px(SPACING.inset_compact)
                        .rounded(RADIUS.control)
                        .flex()
                        .items_center()
                        .gap(SPACING.inline)
                        .cursor_pointer()
                        .text_size(px(key_px))
                        .text_color(text_color)
                        .hover(move |s| s.bg(hover_bg))
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            cx.stop_propagation();
                            pick_state.update(cx, |s, cx| {
                                s.add_row_with_key(&pick_key, true, window, cx);
                            });
                        })
                        .child(
                            crate::ui::icon(property_type_icon(sch.ty))
                                .size(px(12.))
                                .text_color(muted),
                        )
                        .child(sch.key.clone()),
                );
            }
            rows = rows.child(
                deferred(
                    anchored()
                        .position(pos)
                        .anchor(Anchor::TopLeft)
                        .snap_to_window_with_margin(SPACING.inline)
                        .child(popover_enter(
                            div().child(sug_card),
                            "fm-sug-anim",
                            PopoverDirection::Down,
                        )),
                )
                .with_priority(gpui_kit::base::POPUP_PRIORITY),
            );
        }
    } else {
        let new_row_state = inline_state.clone();
        rows = rows.child(
            div()
                .id(("fm-add-prop", block.as_u64() as usize))
                .px(px(4.))
                .py(px(2.))
                .rounded(RADIUS.chip)
                .flex()
                .items_center()
                .gap(px(5.))
                .cursor_pointer()
                .text_size(px(pill_px))
                .text_color(muted.opacity(0.65))
                .opacity(0.)
                .group_hover("fm-block", |s| s.opacity(0.85))
                .hover(move |s| s.bg(row_hover).text_color(text_color))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    new_row_state.update(cx, |s, cx| {
                        s.start(
                            InlineTarget::NewRowKey,
                            String::new(),
                            crate::i18n::markdown::FM_KEY_PLACEHOLDER.get(),
                            window,
                            cx,
                        );
                    });
                })
                .child(crate::ui::icon(IconName::Plus).size(px(pill_px)))
                .child(crate::i18n::markdown::FM_ADD_PROPERTY.get()),
        );
    }

    // Anchored Frontmatter Popover (TypeMenu / SelectPicker / DatePicker)
    if let (Some(pop), Some(pos)) = (active_popover, popover_anchor) {
        let anchors_out = anchors_ref;
        let trig_out = popover_trigger_key;
        let dismiss_state = inline_state.clone();

        let attach_out = move |card: gpui_kit::Stateful<gpui_kit::Div>| {
            let st = dismiss_state.clone();
            let a = anchors_out.clone();
            let tk = trig_out.clone();
            card.on_mouse_down_out(move |ev: &MouseDownEvent, _, cx| {
                if let Some(ref k) = tk
                    && let Some(b) = a.borrow().get(k)
                    && b.contains(&ev.position)
                {
                    return;
                }
                st.update(cx, |s, cx| s.close_popover(cx));
            })
        };

        let pop_card: AnyElement = match pop {
            FmPopover::TypeMenu(key_name) => {
                let entry_ref = entries.iter().find(|e| e.key == key_name);
                let schema_opt = project_schemas.iter().find(|s| s.key == key_name);
                let cur_ty = entry_ref.and_then(|e| resolve_entry_property_type(e, schema_opt));

                let mut card = attach_out(popover_card("fm-type-popover"))
                    .w(px(186.))
                    .p(SPACING.inset_compact)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight);

                for &target_ty in PropertyType::ALL {
                    let active = cur_ty == Some(target_ty);
                    let st = inline_state.clone();
                    let y = yaml.clone();
                    let k = key_name.clone();
                    let existing_sch = schema_opt.cloned();
                    let seed_val = entry_ref.map(|e| e.value.clone());
                    card = card.child(
                        div()
                            .id(("fm-ty-item", target_ty as usize))
                            .h(px(26.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_between()
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(text_color)
                            .hover(move |s| s.bg(hover_bg))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                let next_yaml =
                                    convert_field_to_property_type_in_yaml(&y, &k, target_ty);
                                let mut next_schema = existing_sch
                                    .clone()
                                    .unwrap_or_else(|| PropertySchema::new(k.clone(), target_ty));
                                next_schema.ty = target_ty;
                                if matches!(target_ty, PropertyType::Select | PropertyType::MultiSelect)
                                    && let Some(ref val) = seed_val
                                {
                                    match val {
                                        FrontMatterValue::List(items) => {
                                            for it in items.iter() {
                                                next_schema.ensure_option(it);
                                            }
                                        }
                                        FrontMatterValue::Text(t) if !t.trim().is_empty() => {
                                            if target_ty == PropertyType::MultiSelect {
                                                for part in t.split(',') {
                                                    next_schema.ensure_option(part);
                                                }
                                            } else {
                                                next_schema.ensure_option(t);
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                                st.update(cx, |s, cx| {
                                    s.upsert_schema(next_schema, cx);
                                    s.apply_yaml(next_yaml, cx);
                                    s.close_popover(cx);
                                });
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(SPACING.inline)
                                    .child(
                                        crate::ui::icon(property_type_icon(target_ty))
                                            .size(px(13.))
                                            .text_color(muted),
                                    )
                                    .child(i18n_db::property_type_label(target_ty)),
                            )
                            .when(active, |d| {
                                d.child(
                                    crate::ui::icon(IconName::Check)
                                        .size(px(13.))
                                        .text_color(accent),
                                )
                            }),
                    );
                }

                let del_st = inline_state.clone();
                let del_y = yaml.clone();
                let del_k = key_name;
                card = card
                    .child(
                        div()
                            .h(px(1.))
                            .my(SPACING.inline_tight)
                            .bg(divider),
                    )
                    .child(
                        div()
                            .id("fm-ty-delete")
                            .h(px(26.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(danger)
                            .hover(move |s| s.bg(palette.danger_surface()))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                let next_yaml = remove_key_in_yaml(&del_y, &del_k);
                                del_st.update(cx, |s, cx| {
                                    s.apply_yaml(next_yaml, cx);
                                    s.close_popover(cx);
                                });
                            })
                            .child(crate::ui::icon(IconName::Trash).size(px(13.)).text_color(danger))
                            .child(crate::i18n::markdown::FM_DELETE_ROW.get()),
                    );

                card.into_any_element()
            }
            FmPopover::SelectPicker { key, multi } => {
                let current_values: Vec<String> = entries
                    .iter()
                    .find(|e| e.key == key)
                    .map(|e| match &e.value {
                        FrontMatterValue::List(items) => items.to_vec(),
                        FrontMatterValue::Text(t) if !t.trim().is_empty() => {
                            if multi {
                                t.split(',')
                                    .map(|s| s.trim().to_owned())
                                    .filter(|s| !s.is_empty())
                                    .collect()
                            } else {
                                vec![t.trim().to_owned()]
                            }
                        }
                        _ => Vec::new(),
                    })
                    .unwrap_or_default();

                let filter = picker_input_entity.read(cx).value().trim().to_owned();
                let filter_lower = filter.to_lowercase();
                let options = project_schemas
                    .iter()
                    .find(|s| s.key == key)
                    .map(|s| s.options.clone())
                    .unwrap_or_default();
                let exact_exists = !filter.is_empty()
                    && options
                        .iter()
                        .any(|o| o.value.eq_ignore_ascii_case(&filter));

                let list_scroll = window
                    .use_keyed_state(
                        (SharedString::from(format!("fm-select-scroll-{key}")), 5usize),
                        cx,
                        |_, _| ScrollHandle::new(),
                    )
                    .read(cx)
                    .clone();
                let mut inner_list = div()
                    .id("fm-select-list")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .track_scroll(&list_scroll)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline_tight)
                    .pr(px(10.));

                for (oix, opt) in options.iter().enumerate() {
                    if !filter_lower.is_empty()
                        && !opt.value.to_lowercase().contains(&filter_lower)
                    {
                        continue;
                    }
                    let selected = current_values
                        .iter()
                        .any(|v| v.eq_ignore_ascii_case(&opt.value));
                    let st = inline_state.clone();
                    let k = key.clone();
                    let val = opt.value.clone();
                    inner_list = inner_list.child(
                        div()
                            .id(("fm-sel-opt", oix))
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                st.update(cx, |s, cx| {
                                    s.pick_or_create_select_option(&k, &val, multi, window, cx);
                                });
                            })
                            .child(render_colored_pill(&opt.value, opt.color, None, dark, 12.0))
                            .when(selected, |d| {
                                d.child(
                                    crate::ui::icon(IconName::Check)
                                        .size(px(13.))
                                        .flex_shrink_0()
                                        .text_color(accent),
                                )
                            }),
                    );
                }

                let list = div()
                    .relative()
                    .child(inner_list)
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(crate::ui::scrollbar_vertical_popover(&list_scroll)),
                    );
                let mut card = attach_out(popover_card("fm-select-popover"))
                    .w(px(248.))
                    .p(SPACING.inset_compact)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .child(DropdownSearchField::new(&picker_input_entity))
                    .child(list);

                if !filter.is_empty() && !exact_exists {
                    let st = inline_state.clone();
                    let k = key.clone();
                    let new_opt = filter.clone();
                    let picker = picker_input_entity.clone();
                    card = card.child(
                        div()
                            .id("fm-sel-create")
                            .h(px(28.))
                            .px(SPACING.inset_compact)
                            .rounded(RADIUS.chip)
                            .flex()
                            .items_center()
                            .gap(SPACING.inline)
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(accent)
                            .hover(move |s| s.bg(hover_bg))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                st.update(cx, |s, cx| {
                                    s.pick_or_create_select_option(&k, &new_opt, multi, window, cx);
                                });
                                if multi {
                                    picker.update(cx, |i, cx| i.set_value(String::new(), window, cx));
                                }
                            })
                            .child(crate::ui::icon(IconName::Plus).size(px(13.)))
                            .child(format!("{} \"{filter}\"", i18n_db::BTN_CREATE.get())),
                    );
                }

                if !current_values.is_empty() {
                    let st = inline_state.clone();
                    let y = yaml.clone();
                    let k = key;
                    card = card.child(
                        Button::new("fm-sel-clear")
                            .ghost()
                            .compact()
                            .with_size(px(12.))
                            .label(i18n_db::BTN_CLEAR.get())
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                let next_yaml = if multi {
                                    set_list_in_yaml(&y, &k, &[])
                                } else {
                                    set_text_value_in_yaml(&y, &k, "")
                                };
                                st.update(cx, |s, cx| {
                                    s.apply_yaml(next_yaml, cx);
                                    s.close_popover(cx);
                                });
                            }),
                    );
                }

                card.into_any_element()
            }
            FmPopover::DatePicker { key, year, month } => {
                let current_date_str = picker_input_entity.read(cx).value().trim().to_owned();
                let today = Local::now().date_naive();
                let first_of_month = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or(today);
                let leading_blanks = first_of_month.weekday().num_days_from_monday() as usize;
                let days_in_month = days_in_ym(year, month);

                let mut grid = div().flex().flex_col().gap(SPACING.inline_tight);
                grid = grid.child(div().flex().children(
                    ["一", "二", "三", "四", "五", "六", "日"]
                        .into_iter()
                        .map(|w| {
                            div()
                                .w(px(30.))
                                .h(px(22.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(11.))
                                .text_color(muted)
                                .child(w)
                        }),
                ));

                let total_cells = leading_blanks + days_in_month as usize;
                for r in 0..total_cells.div_ceil(7) {
                    let mut week = div().flex();
                    for c in 0..7 {
                        let cell_idx = r * 7 + c;
                        if cell_idx < leading_blanks
                            || cell_idx >= leading_blanks + days_in_month as usize
                        {
                            week = week.child(div().w(px(30.)).h(px(26.)));
                            continue;
                        }
                        let day = (cell_idx - leading_blanks + 1) as u32;
                        let iso = format!("{year:04}-{month:02}-{day:02}");
                        let is_selected = current_date_str.starts_with(&iso);
                        let is_today =
                            today.year() == year && today.month() == month && today.day() == day;
                        let st = inline_state.clone();
                        let y = yaml.clone();
                        let k = key.clone();
                        week = week.child(
                            div()
                                .id(("fm-day", day as usize))
                                .w(px(30.))
                                .h(px(26.))
                                .rounded(RADIUS.chip)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(12.))
                                .cursor_pointer()
                                .when(is_selected, |d| {
                                    d.bg(accent).text_color(gpui_kit::rgb(palette.on_accent))
                                })
                                .when(!is_selected && is_today, |d| {
                                    d.border_1().border_color(accent).text_color(accent)
                                })
                                .when(!is_selected && !is_today, |d| {
                                    d.text_color(text_color).hover(move |s| s.bg(hover_bg))
                                })
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    let next_yaml = set_text_value_in_yaml(&y, &k, &iso);
                                    st.update(cx, |s, cx| {
                                        s.apply_yaml(next_yaml, cx);
                                        s.close_popover(cx);
                                    });
                                })
                                .child(format!("{day}")),
                        );
                    }
                    grid = grid.child(week);
                }

                let (prev_y, prev_m) = if month == 1 { (year - 1, 12) } else { (year, month - 1) };
                let (next_y, next_m) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
                let prev_st = inline_state.clone();
                let next_st = inline_state.clone();
                let prev_k = key.clone();
                let next_k = key.clone();

                let today_st = inline_state.clone();
                let clear_st = inline_state.clone();
                let today_y = yaml.clone();
                let clear_y = yaml.clone();
                let today_k = key.clone();
                let clear_k = key;
                let today_iso = today.format("%Y-%m-%d").to_string();

                let card = attach_out(popover_card("fm-date-popover"))
                    .w(px(238.))
                    .p(SPACING.inset)
                    .flex()
                    .flex_col()
                    .gap(SPACING.inline)
                    .child(Input::new(&picker_input_entity))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Button::new("fm-cal-prev")
                                    .ghost()
                                    .compact()
                                    .with_size(px(13.))
                                    .icon(crate::ui::icon(IconName::ChevronLeft).size(px(13.)))
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        prev_st.update(cx, |s, cx| {
                                            s.popover = Some(FmPopover::DatePicker {
                                                key: prev_k.clone(),
                                                year: prev_y,
                                                month: prev_m,
                                            });
                                            cx.notify();
                                        });
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_medium()
                                    .text_color(text_color)
                                    .child(format!("{year}-{month:02}")),
                            )
                            .child(
                                Button::new("fm-cal-next")
                                    .ghost()
                                    .compact()
                                    .with_size(px(13.))
                                    .icon(crate::ui::icon(IconName::ChevronRight).size(px(13.)))
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        next_st.update(cx, |s, cx| {
                                            s.popover = Some(FmPopover::DatePicker {
                                                key: next_k.clone(),
                                                year: next_y,
                                                month: next_m,
                                            });
                                            cx.notify();
                                        });
                                    }),
                            ),
                    )
                    .child(grid)
                    .child(
                        div()
                            .pt(SPACING.stack_tight)
                            .border_t_1()
                            .border_color(divider)
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                Button::new("fm-date-today")
                                    .ghost()
                                    .compact()
                                    .with_size(px(12.))
                                    .label(i18n_db::BTN_TODAY.get())
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        let next_yaml =
                                            set_text_value_in_yaml(&today_y, &today_k, &today_iso);
                                        today_st.update(cx, |s, cx| {
                                            s.apply_yaml(next_yaml, cx);
                                            s.close_popover(cx);
                                        });
                                    }),
                            )
                            .child(
                                Button::new("fm-date-clear")
                                    .ghost()
                                    .compact()
                                    .with_size(px(12.))
                                    .label(i18n_db::BTN_CLEAR.get())
                                    .on_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        let next_yaml =
                                            set_text_value_in_yaml(&clear_y, &clear_k, "");
                                        clear_st.update(cx, |s, cx| {
                                            s.apply_yaml(next_yaml, cx);
                                            s.close_popover(cx);
                                        });
                                    }),
                            ),
                    );

                card.into_any_element()
            }
        };

        rows = rows.child(
            deferred(
                anchored()
                    .position(pos)
                    .anchor(Anchor::TopLeft)
                    .snap_to_window_with_margin(SPACING.inline)
                    .child(popover_enter(
                        div().child(pop_card),
                        ("fm-pop-anim", popover_seq),
                        PopoverDirection::Down,
                    )),
            )
            .with_priority(gpui_kit::base::POPUP_PRIORITY),
        );
    }

    rows.into_any_element()
}

fn entry_as_scalar(value: &FrontMatterValue) -> String {
    match value {
        FrontMatterValue::Text(t) => t.clone(),
        FrontMatterValue::List(items) => items.join(", "),
        FrontMatterValue::Bool(b) => b.to_string(),
        FrontMatterValue::Raw(r) => r.trim().to_owned(),
    }
}

fn render_inline_text_input(
    input_entity: &gpui_kit::Entity<gpui_kit::component::input::InputState>,
    val_px: f32,
    text_color: gpui_kit::Rgba,
) -> gpui_kit::AnyElement {
    use gpui_kit::component::input::Input;
    use gpui_kit::{InteractiveElement, IntoElement, ParentElement, Styled, div, px};
    div()
        .flex_1()
        .min_w_0()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            Input::new(input_entity)
                .appearance(false)
                .bordered(false)
                .px_0()
                .py_0()
                .h(px(val_px * 1.5))
                .text_size(px(val_px))
                .text_color(text_color),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_fm_list_value(
    block: markdown_editor::BlockId,
    ix: usize,
    key_name: String,
    is_tags_field: bool,
    items: &[String],
    schema_opt: Option<&PropertySchema>,
    is_adding_item: bool,
    yaml: SharedString,
    editor: gpui_kit::WeakEntity<markdown_editor::BlockEditorState>,
    inline_state: gpui_kit::Entity<FrontMatterInlineState>,
    input_entity: gpui_kit::Entity<gpui_kit::component::input::InputState>,
    picker_input_entity: gpui_kit::Entity<gpui_kit::component::input::InputState>,
    tag_colors: Option<&TagColorLookup>,
    pick_tags: TagPicker,
    palette: crate::theme::Palette,
    body_px: f32,
    pill_px: f32,
    cx: &gpui_kit::App,
) -> gpui_kit::AnyElement {
    use crate::database::cell_editor::pill_colors;
    use crate::i18n::database as i18n_db;
    use gpui_kit::assets::IconName;
    use gpui_kit::component::input::Input;
    use gpui_kit::{
        InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
    };

    let dark = palette.is_dark();
    let muted = gpui_kit::rgb(palette.muted);
    let text_color = gpui_kit::rgb(palette.text);
    let row_hover = gpui_kit::rgb(palette.text).opacity(if dark { 0.04 } else { 0.025 });
    let subtle_tint = gpui_kit::rgb(palette.text).opacity(if dark { 0.045 } else { 0.022 });

    let mut list_row = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(5.));

    for (item_ix, item) in items.iter().enumerate() {
        let (item_bg, item_fg) = if is_tags_field {
            if let Some((bg, fg)) = tag_colors.and_then(|lookup| lookup(item, cx)) {
                (
                    gpui_kit::rgb(bg).opacity(if dark { 0.22 } else { 0.72 }),
                    gpui_kit::rgb(if dark { bg } else { fg }),
                )
            } else {
                (subtle_tint, text_color.opacity(0.9))
            }
        } else if let Some(color) = schema_opt.and_then(|s| s.option_color(item)) {
            pill_colors(color, dark)
        } else {
            pill_colors((item_ix % 6) as u8, dark)
        };

        let remove_editor = editor.clone();
        let remove_yaml = yaml.clone();
        let remove_key = key_name.clone();
        let remove_items = items.to_vec();
        let pill_group = SharedString::from(format!("fm-pill-{ix}-{item_ix}"));

        list_row = list_row.child(
            div()
                .group(pill_group.clone())
                .relative()
                .h(px(pill_px * 1.75))
                .px(px(pill_px * 0.85))
                .rounded(if is_tags_field { px(999.) } else { RADIUS.chip })
                .bg(item_bg)
                .border_1()
                .border_color(item_fg.opacity(if dark { 0.2 } else { 0.12 }))
                .flex()
                .items_center()
                .gap(px(2.))
                .text_size(px(pill_px))
                .text_color(item_fg)
                .children(is_tags_field.then(|| {
                    div()
                        .text_color(item_fg.opacity(0.5))
                        .child("#")
                }))
                .child(item.clone())
                .child(
                    div()
                        .id(SharedString::from(format!(
                            "fm-pill-rm-{}-{ix}-{item_ix}",
                            block.as_u64(),
                        )))
                        .absolute()
                        .right(px(2.))
                        .top(px((pill_px * 1.75 - pill_px * 1.2) * 0.5))
                        .size(px(pill_px * 1.2))
                        .rounded_full()
                        .bg(item_bg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .opacity(0.)
                        .group_hover(pill_group, |s| s.opacity(0.95))
                        .hover(|s| s.opacity(1.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let mut remaining = remove_items.clone();
                            remaining.remove(item_ix);
                            let next_yaml = set_list_in_yaml(&remove_yaml, &remove_key, &remaining);
                            let _ = remove_editor.update(cx, |ed, cx| {
                                ed.replace_plain_block_text(block, next_yaml, cx);
                            });
                        })
                        .child(crate::ui::icon(IconName::Close).size(px(pill_px * 0.78))),
                ),
        );
    }

    if is_adding_item {
        list_row = list_row.child(
            div()
                .w(px(body_px * 6.5))
                .h(px(pill_px * 1.65))
                .px(px(4.))
                .flex()
                .items_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Input::new(&input_entity)
                        .appearance(false)
                        .bordered(false)
                        .px_0()
                        .py_0()
                        .h(px(pill_px * 1.45))
                        .text_size(px(pill_px))
                        .text_color(text_color),
                ),
        );
    } else {
        let add_state = inline_state.clone();
        let add_key = key_name.clone();
        let trigger_key = format!("fm-msel:{}:{}", block.as_u64(), key_name);
        let marker = inline_state.read(cx).anchor_marker(trigger_key.clone());
        let use_picker = !is_tags_field
            && (schema_opt.is_some() || !key_name.eq_ignore_ascii_case("aliases"));
        list_row = list_row.child(
            div()
                .id(("fm-list-add", (block.as_u64() as usize).wrapping_mul(17).wrapping_add(ix)))
                .relative()
                .size(px(pill_px * 1.6))
                .rounded(RADIUS.chip)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(muted.opacity(0.6))
                .opacity(if items.is_empty() { 0.8 } else { 0.0 })
                .group_hover("fm-block", |s| s.opacity(0.85))
                .hover(move |s| s.bg(row_hover).text_color(text_color))
                .child(marker)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    if is_tags_field {
                        pick_tags(window, cx);
                        return;
                    }
                    if use_picker {
                        picker_input_entity.update(cx, |i, cx| {
                            i.set_placeholder(i18n_db::PLACEHOLDER_OPTION_SEARCH.get(), window, cx);
                            i.set_value(String::new(), window, cx);
                            i.focus(window, cx);
                        });
                        add_state.update(cx, |s, cx| {
                            s.open_popover(
                                &trigger_key,
                                FmPopover::SelectPicker {
                                    key: add_key.clone(),
                                    multi: true,
                                },
                                cx,
                            );
                        });
                    } else {
                        add_state.update(cx, |s, cx| {
                            s.start(
                                InlineTarget::AddListItem(add_key.clone()),
                                String::new(),
                                crate::i18n::markdown::FM_ADD_ITEM_PLACEHOLDER.get(),
                                window,
                                cx,
                            );
                        });
                    }
                })
                .child(crate::ui::icon(IconName::Plus).size(px(pill_px * 0.9))),
        );
    }

    list_row.into_any_element()
}

/// Extract the `tags` field from a Markdown document's leading YAML Front Matter.
///
/// Returns `None` if the document has no Front Matter or no `tags` key.
/// Returns `Some(vec)` (possibly empty for `tags: []`) when a `tags` key is present.
pub(crate) fn extract_tags(source: &str) -> Option<Vec<String>> {
    let header = split_frontmatter(source)?;
    let entries = parse_entries(header.yaml);
    let mut matching = entries.iter().filter(|entry| entry.key.eq_ignore_ascii_case("tags"));
    let value = &matching.next()?.value;
    if matching.next().is_some() {
        return None;
    }
    tags_from_value(value)
}

fn tags_from_value(value: &FrontMatterValue) -> Option<Vec<String>> {
    let raw_items: Vec<&str> = match value {
        FrontMatterValue::List(items) => items.iter().map(String::as_str).collect(),
        FrontMatterValue::Text(text) => text.split(',').collect(),
        FrontMatterValue::Bool(_) | FrontMatterValue::Raw(_) => return None,
    };
    let mut seen = BTreeSet::new();
    let mut result = Vec::new();
    for item in raw_items {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = crate::tags::name_key(trimmed);
        if seen.insert(key) {
            result.push(trimmed.to_owned());
        }
    }
    Some(result)
}

fn format_yaml_tag_item(tag: &str) -> String {
    let needs_quote = tag.is_empty()
        || tag.starts_with([' ', '\t', '-', '?', ':', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`', '[', '{'])
        || tag.ends_with([' ', '\t'])
        || tag.contains([',', '[', ']', '{', '}', '#', '\'', '"'])
        || tag.chars().any(char::is_control)
        || tag.contains(": ")
        || matches!(tag.to_ascii_lowercase().as_str(), "true" | "false" | "null" | "~");
    if needs_quote {
        serde_json::to_string(tag).expect("string can be JSON-quoted")
    } else {
        tag.to_owned()
    }
}

/// Apply a tag operation to the YAML header, keeping other draft tags.
/// Bootstrap a missing header from the full current assignment.
pub(crate) fn update_tags_in_markdown(
    source: &str,
    before: &[String],
    after: &[String],
) -> Option<String> {
    let tags_line = |names: &[String]| {
        let items: Vec<_> = names.iter().map(|tag| format_yaml_tag_item(tag)).collect();
        format!("tags: [{}]", items.join(", "))
    };
    let Some(header) = split_frontmatter(source) else {
        if after.is_empty() {
            return None;
        }
        let body = source.strip_prefix('\u{feff}').unwrap_or(source);
        let bom = &source[..source.len() - body.len()];
        let newline = yaml_line_ending(body);
        let line = tags_line(after);
        return Some(format!("{bom}---{newline}{line}{newline}---{newline}{newline}{body}"));
    };
    let entries = parse_entries(header.yaml);
    let mut matching = entries.iter().filter(|entry| entry.key.eq_ignore_ascii_case("tags"));
    let existing = matching.next();
    // Replacing an ambiguous or unsupported YAML value can discard user data.
    if matching.next().is_some() {
        return None;
    }
    let mut desired = match existing {
        Some(entry) => tags_from_value(&entry.value)?,
        None => Vec::new(),
    };
    let existing_keys: BTreeSet<_> =
        desired.iter().map(|name| crate::tags::name_key(name)).collect();
    let before_keys: BTreeSet<_> =
        before.iter().map(|name| crate::tags::name_key(name)).collect();
    let after_keys: BTreeSet<_> =
        after.iter().map(|name| crate::tags::name_key(name)).collect();
    // Drafts and on-disk edits can contain tags the database has not seen.
    desired.retain(|tag| {
        let key = crate::tags::name_key(tag);
        !before_keys.contains(&key) || after_keys.contains(&key)
    });
    let mut desired_keys: BTreeSet<_> =
        desired.iter().map(|name| crate::tags::name_key(name)).collect();
    desired.extend(
        after
            .iter()
            .filter(|name| {
                let key = crate::tags::name_key(name);
                (existing.is_none() || !before_keys.contains(&key)) && desired_keys.insert(key)
            })
            .cloned(),
    );
    if existing_keys == desired_keys {
        return None;
    }
    let newline = yaml_line_ending(header.opening);
    let yaml = if let Some(entry) = existing {
        set_list_in_yaml(header.yaml, &entry.key, &desired)
    } else {
        let line = tags_line(&desired);
        if header.yaml.is_empty() {
            line
        } else {
            format!("{}{newline}{line}", header.yaml)
        }
    };
    let ending = if header.yaml_ending.is_empty() { newline } else { header.yaml_ending };
    Some(format!("{}{yaml}{ending}{}{}", header.opening, header.closing, header.body))
}

fn is_empty_frontmatter_value(value: &FrontMatterValue) -> bool {
    match value {
        FrontMatterValue::Text(text) => text.trim().is_empty(),
        FrontMatterValue::List(items) => items.is_empty(),
        FrontMatterValue::Bool(_) => false,
        FrontMatterValue::Raw(raw) => raw.trim().is_empty(),
    }
}

fn format_yaml_entry(key: &str, value: &FrontMatterValue) -> String {
    let formatted_key = format_yaml_tag_item(key);
    match value {
        FrontMatterValue::Bool(b) => {
            format!("{formatted_key}: {}", if *b { "true" } else { "false" })
        }
        FrontMatterValue::List(items) => {
            let formatted: Vec<_> = items.iter().map(|item| format_yaml_tag_item(item)).collect();
            format!("{formatted_key}: [{}]", formatted.join(", "))
        }
        FrontMatterValue::Text(text) => {
            let formatted = format_yaml_scalar(text);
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

/// Extract all top-level YAML Front Matter entries from a Markdown document.
pub(crate) fn extract_properties(source: &str) -> Vec<FrontMatterEntry> {
    let Some(header) = split_frontmatter(source) else {
        return Vec::new();
    };
    parse_entries(header.yaml)
}

/// Set or append a top-level YAML Front Matter property losslessly.
/// Returns `None` if no change is needed (including when creating a header for an empty value).
pub(crate) fn set_property_in_markdown(
    source: &str,
    key: &str,
    value: &FrontMatterValue,
) -> Option<String> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let Some(header) = split_frontmatter(source) else {
        if is_empty_frontmatter_value(value) {
            return None;
        }
        let body = source.strip_prefix('\u{feff}').unwrap_or(source);
        let bom = &source[..source.len() - body.len()];
        let newline = yaml_line_ending(body);
        let line = format_yaml_entry(key, value);
        return Some(format!("{bom}---{newline}{line}{newline}---{newline}{newline}{body}"));
    };

    let entries = parse_entries(header.yaml);
    let existing = entries.iter().find(|entry| entry.key == key);
    let newline = yaml_line_ending(header.opening);
    let yaml = if let Some(entry) = existing {
        match value {
            FrontMatterValue::Bool(next) => {
                if matches!(entry.value, FrontMatterValue::Bool(curr) if curr == *next) {
                    return None;
                }
                let toggled = toggle_bool_in_yaml(header.yaml, &entry.key, *next);
                if toggled != header.yaml {
                    toggled
                } else {
                    set_text_value_in_yaml(
                        header.yaml,
                        &entry.key,
                        if *next { "true" } else { "false" },
                    )
                }
            }
            FrontMatterValue::List(items) => set_list_in_yaml(header.yaml, &entry.key, items),
            FrontMatterValue::Text(text) => set_text_value_in_yaml(header.yaml, &entry.key, text),
            FrontMatterValue::Raw(raw) => set_text_value_in_yaml(header.yaml, &entry.key, raw),
        }
    } else {
        if is_empty_frontmatter_value(value) {
            return None;
        }
        let line = format_yaml_entry(key, value);
        if header.yaml.is_empty() {
            line
        } else {
            format!("{}{newline}{line}", header.yaml)
        }
    };

    let ending = if header.yaml_ending.is_empty() {
        newline
    } else {
        header.yaml_ending
    };
    let updated = format!("{}{yaml}{ending}{}{}", header.opening, header.closing, header.body);
    if updated == source {
        None
    } else {
        Some(updated)
    }
}

/// Remove a top-level YAML Front Matter property losslessly.
/// If removing the property leaves the YAML block completely empty, removes the fences as well.
pub(crate) fn remove_property_in_markdown(source: &str, key: &str) -> Option<String> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let header = split_frontmatter(source)?;
    let yaml = remove_key_in_yaml(header.yaml, key);
    if yaml == header.yaml {
        return None;
    }
    let updated = if yaml.trim().is_empty() {
        let bom = if header.opening.starts_with('\u{feff}') {
            "\u{feff}"
        } else {
            ""
        };
        format!("{bom}{}", header.body)
    } else {
        let newline = yaml_line_ending(header.opening);
        let ending = if header.yaml_ending.is_empty() {
            newline
        } else {
            header.yaml_ending
        };
        format!("{}{yaml}{ending}{}{}", header.opening, header.closing, header.body)
    };
    if updated == source {
        None
    } else {
        Some(updated)
    }
}

/// Build a new Markdown document with optional initial YAML Front Matter properties and `# <title>`.
pub(crate) fn build_new_markdown_with_frontmatter(
    title: &str,
    properties: &[(String, FrontMatterValue)],
) -> String {
    let mut lines = Vec::new();
    for (key, value) in properties {
        let key = key.trim();
        if key.is_empty() || is_empty_frontmatter_value(value) {
            continue;
        }
        lines.push(format_yaml_entry(key, value));
    }
    let clean_title = title.trim();
    let heading = if clean_title.is_empty() {
        String::new()
    } else {
        format!("# {clean_title}\n")
    };
    if lines.is_empty() {
        heading
    } else {
        format!("---\n{}\n---\n\n{heading}", lines.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_skill_frontmatter_and_parses_properties() {
        let src = "---\nname: folio-intro\ndescription: 面向普通用户介绍 Folio 是什么。\ndisable-model-invocation: false\n---\n\n# 介绍 Folio\n\n正文\n";
        let header = split_frontmatter(src).expect("frontmatter detected");
        let entries = parse_entries(header.yaml);
        assert_eq!(header.body, "# 介绍 Folio\n\n正文\n");
        assert_eq!(entries.len(), 3);
        assert_eq!(
            entries[0],
            FrontMatterEntry {
                key: "name".into(),
                value: FrontMatterValue::Text("folio-intro".into()),
            }
        );
        assert_eq!(
            entries[2],
            FrontMatterEntry {
                key: "disable-model-invocation".into(),
                value: FrontMatterValue::Bool(false),
            }
        );
    }

    #[test]
    fn parses_block_and_flow_lists_and_block_scalars() {
        let src = "---\ntags: [rust, \"gpui\", markdown]\nauthors:\n  - Alice\n  - Bob\nsummary: >-\n  First line\n  second line\n---\nBody";
        let header = split_frontmatter(src).expect("frontmatter detected");
        let entries = parse_entries(header.yaml);
        assert_eq!(header.body, "Body");
        assert_eq!(
            entries[0].value,
            FrontMatterValue::List(vec!["rust".into(), "gpui".into(), "markdown".into()].into())
        );
        assert_eq!(
            entries[1].value,
            FrontMatterValue::List(vec!["Alice".into(), "Bob".into()].into())
        );
        assert_eq!(
            entries[2].value,
            FrontMatterValue::Text("First line second line".into())
        );
    }

    #[test]
    fn ignores_horizontal_rules_without_yaml_mappings() {
        let src = "---\n\nHello world\n\n---\n\n# Heading\n";
        assert!(split_frontmatter(src).is_none());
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
    fn bidirectional_yaml_tags_sync() {
        let plain = "\u{feff}# Just a note\r\n\r\nBody\r\n";
        assert_eq!(extract_tags(plain), None);
        let updated =
            update_tags_in_markdown(plain, &["Rust".into()], &["Rust".into(), "Work, notes".into()])
                .unwrap();
        assert_eq!(
            updated,
            "\u{feff}---\r\ntags: [Rust, \"Work, notes\"]\r\n---\r\n\r\n# Just a note\r\n\r\nBody\r\n",
        );
        assert_eq!(
            extract_tags(&updated),
            Some(vec!["Rust".into(), "Work, notes".into()]),
        );
        assert_eq!(update_tags_in_markdown(plain, &["Rust".into()], &[]), None);

        // Flow-style tags update in place and no-op when set matches.
        let flow = "---\nname: demo\ntags: [Rust, GPUI]\n---\n\n# Body\n";
        assert_eq!(extract_tags(flow), Some(vec!["Rust".into(), "GPUI".into()]));
        assert_eq!(
            update_tags_in_markdown(flow, &["Rust".into(), "GPUI".into()], &["gpui".into(), "rust".into()]),
            None
        );
        let updated = update_tags_in_markdown(flow, &["Rust".into(), "GPUI".into()], &["Rust".into(), "Markdown".into()]).unwrap();
        assert_eq!(
            updated,
            "---\nname: demo\ntags: [Rust, Markdown]\n---\n\n# Body\n"
        );

        // Block-style tags preserve block style.
        let block = "---\nname: demo\ntags:\n  - Alice\n---\n\nBody";
        let updated = update_tags_in_markdown(block, &["Alice".into()], &["Alice".into(), "Bob".into()]).unwrap();
        assert_eq!(
            updated,
            "---\nname: demo\ntags:\n  - Alice\n  - Bob\n---\n\nBody"
        );

        // Existing frontmatter without tags key appends tags when non-empty.
        let no_tags = "---\nname: demo\n---\n\nBody";
        let updated = update_tags_in_markdown(no_tags, &[], &["Note".into()]).unwrap();
        assert_eq!(updated, "---\nname: demo\ntags: [Note]\n---\n\nBody");
    }

    #[test]
    fn yaml_tag_writeback_keeps_draft_tags_and_original_bytes() {
        let source = "\u{feff}--- \r\nname: demo\r\n\"tags\": # 分类\r\n  # 草稿\r\n  - draft\r\n  - Old # 备注\r\n\r\n... \r\n\r\n正文";
        let after = ["Rust's".into(), "quoted \"tag\", with comma".into()];
        let updated = update_tags_in_markdown(source, &["Old".into()], &after).unwrap();
        assert_eq!(
            updated,
            "\u{feff}--- \r\nname: demo\r\n\"tags\": # 分类\r\n  - draft\r\n  - \"Rust's\"\r\n  - \"quoted \\\"tag\\\", with comma\"\r\n  # 草稿\r\n  # 备注\r\n\r\n... \r\n\r\n正文"
        );
        assert_eq!(
            extract_tags(&updated),
            Some(vec!["draft".into(), after[0].clone(), after[1].clone()])
        );
    }

    #[test]
    fn yaml_tag_sync_skips_structured_values() {
        let source = "---\ntags: {primary: Rust}\n---\n";
        assert_eq!(extract_tags(source), None);
        assert_eq!(update_tags_in_markdown(source, &[], &["new".into()]), None);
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
            convert_field_type_in_yaml(yaml, "published", FieldType::Text),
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
    fn document_property_writeback_is_lossless_and_idempotent() {
        let plain = "\u{feff}# Note\r\n\r\nBody\r\n";
        assert!(extract_properties(plain).is_empty());
        assert_eq!(
            set_property_in_markdown(plain, "status", &FrontMatterValue::Text(String::new())),
            None
        );
        assert_eq!(
            set_property_in_markdown(plain, "topics", &FrontMatterValue::List(Vec::new().into())),
            None
        );

        let with_status = set_property_in_markdown(
            plain,
            "status",
            &FrontMatterValue::Text("阅读中".into()),
        )
        .expect("creates frontmatter");
        assert_eq!(
            with_status,
            "\u{feff}---\r\nstatus: 阅读中\r\n---\r\n\r\n# Note\r\n\r\nBody\r\n"
        );
        assert_eq!(
            set_property_in_markdown(
                &with_status,
                "status",
                &FrontMatterValue::Text("阅读中".into()),
            ),
            None
        );

        let rich = "\u{feff}---\r\nstatus: 待读 # 进度\r\ndone: false # 完成\r\nyear: 2024\r\ntopics:\r\n  - LLM\r\n---\r\n\r\n# Paper\r\n";
        let updated = set_property_in_markdown(rich, "done", &FrontMatterValue::Bool(true))
            .expect("toggle bool");
        assert_eq!(
            updated,
            "\u{feff}---\r\nstatus: 待读 # 进度\r\ndone: true # 完成\r\nyear: 2024\r\ntopics:\r\n  - LLM\r\n---\r\n\r\n# Paper\r\n"
        );
        let updated = set_property_in_markdown(
            &updated,
            "topics",
            &FrontMatterValue::List(vec!["LLM".into(), "Agent, Planning".into()].into()),
        )
        .expect("update block list");
        assert!(updated.contains("  - LLM\r\n  - \"Agent, Planning\"\r\n"));
        let updated =
            set_property_in_markdown(&updated, "rating", &FrontMatterValue::Text("4.5".into()))
                .expect("append rating");
        assert!(updated.contains("rating: 4.5\r\n---"));

        let extracted = extract_properties(&updated);
        assert!(extracted.iter().any(|e| e.key == "rating" && e.value == FrontMatterValue::Text("4.5".into())));
        assert!(extracted.iter().any(|e| e.key == "done" && e.value == FrontMatterValue::Bool(true)));

        // Removing a property preserves others; removing the sole property removes fences.
        let removed_one = remove_property_in_markdown(&updated, "rating").expect("remove rating");
        assert!(!removed_one.contains("rating:"));
        assert!(removed_one.contains("status: 待读 # 进度"));

        let removed_sole = remove_property_in_markdown(&with_status, "status").expect("remove sole key");
        assert_eq!(removed_sole, plain);
        assert_eq!(remove_property_in_markdown(plain, "status"), None);
    }

    #[test]
    fn builds_new_markdown_with_initial_frontmatter() {
        assert_eq!(
            build_new_markdown_with_frontmatter("New Note", &[]),
            "# New Note\n"
        );
        let md = build_new_markdown_with_frontmatter(
            "Paper A",
            &[
                ("status".into(), FrontMatterValue::Text("待读".into())),
                ("done".into(), FrontMatterValue::Bool(false)),
                ("empty".into(), FrontMatterValue::Text(String::new())),
            ],
        );
        assert_eq!(
            md,
            "---\nstatus: 待读\ndone: false\n---\n\n# Paper A\n"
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
