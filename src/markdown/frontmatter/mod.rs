//! Lossless YAML Front Matter extraction, display parsing, property sync, and GPUI inline editor.

mod sync;
mod ui;
mod yaml;

pub(crate) use sync::{
    build_new_markdown_with_frontmatter, extract_properties, extract_tags,
    remove_property_in_markdown, set_property_in_markdown, update_tags_in_markdown,
};
pub(crate) use ui::{PropertySchemaBridge, TagColorLookup, TagPicker, render_preview};
pub(crate) use yaml::FrontMatterValue;