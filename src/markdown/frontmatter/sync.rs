//! Lossless Markdown Front Matter synchronization for tags and database properties.

use std::collections::BTreeSet;

use markdown_editor::split_frontmatter;

use super::yaml::{
    FrontMatterEntry, format_yaml_scalar, parse_entries, remove_key_in_yaml,
    set_list_in_yaml, set_text_value_in_yaml, toggle_bool_in_yaml, yaml_line_ending,
};
#[cfg(test)]
use super::yaml::{
    FieldType, append_key_in_yaml, convert_field_to_property_type_in_yaml,
    convert_field_type_in_yaml, rename_key_in_yaml,
};
#[cfg(test)]
use folio_properties::PropertyType;
use folio_properties::FrontMatterValue;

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

pub(super) fn format_yaml_tag_item(tag: &str) -> String {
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
