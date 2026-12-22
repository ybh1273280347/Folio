use std::collections::{HashMap, HashSet};

use gpui::SharedString;
use gpui_kit::base::text::editor_host::{BlockNode, Paragraph};

pub(crate) const REFERENCE_URL_PREFIX: &str = "#folio-footnote:";
pub(crate) const BACKREF_URL_PREFIX: &str = "#folio-footnote-ref:";

#[derive(Clone, Debug)]
pub(crate) struct FootnoteDefinitionSource {
    pub(crate) identifier: SharedString,
    pub(crate) body: String,
    pub(crate) raw: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct FootnoteContext {
    pub(crate) numbers: HashMap<String, usize>,
    pub(crate) defined: HashSet<String>,
    pub(crate) definitions: Vec<FootnoteDefinitionSource>,
    pub(crate) unreferenced: Vec<String>,
}

impl FootnoteContext {
    pub(crate) fn from_nodes(nodes: &[BlockNode]) -> Self {
        let mut references = Vec::new();
        let mut definitions = Vec::new();
        collect_nodes(nodes, &mut references, &mut definitions);

        let mut numbers = HashMap::new();
        for identifier in &references {
            let key = normalize_identifier(identifier);
            if !numbers.contains_key(&key) {
                let number = numbers.len() + 1;
                numbers.insert(key.clone(), number);
            }
        }

        let mut defined = HashSet::new();
        let mut unique_definitions = Vec::new();
        let mut unreferenced = Vec::new();
        for definition in definitions {
            let key = normalize_identifier(&definition.identifier);
            if !defined.insert(key.clone()) {
                unreferenced.push(definition.raw);
            } else {
                unique_definitions.push(definition);
            }
        }

        for identifier in references {
            let key = normalize_identifier(&identifier);
            if defined.insert(key) {
                unique_definitions.push(FootnoteDefinitionSource {
                    identifier: identifier.into(),
                    body: String::new(),
                    raw: String::new(),
                });
            }
        }

        unique_definitions.sort_by_key(|definition| {
            numbers
                .get(&normalize_identifier(&definition.identifier))
                .copied()
                .unwrap_or(usize::MAX)
        });

        Self {
            numbers,
            defined,
            definitions: unique_definitions,
            unreferenced,
        }
    }

    pub(crate) fn number_for(&self, identifier: &str) -> Option<usize> {
        self.numbers.get(&normalize_identifier(identifier)).copied()
    }

    pub(crate) fn is_defined(&self, identifier: &str) -> bool {
        self.defined.contains(&normalize_identifier(identifier))
    }

    pub(crate) fn reference_url(identifier: &str) -> SharedString {
        format!("{REFERENCE_URL_PREFIX}{identifier}").into()
    }
}

pub(crate) fn reference_ranges(source: &str, name: &str, out: &mut Vec<std::ops::Range<usize>>) {
    use markdown::mdast::Node;
    fn visit(node: &Node, name: &str, out: &mut Vec<std::ops::Range<usize>>) {
        match node {
            Node::FootnoteReference(reference) if reference.identifier.eq_ignore_ascii_case(name) => {
                let pos = node.position().unwrap();
                out.push(pos.start.offset..pos.end.offset);
            }
            Node::FootnoteDefinition(_) => {}
            _ => if let Some(children) = node.children() {
                for child in children { visit(child, name, out); }
            },
        }
    }
    let root = markdown::to_mdast(source, &markdown::ParseOptions::gfm()).expect("GFM");
    visit(&root, name, out);
}

pub(crate) fn normalize_identifier(identifier: &str) -> String {
    identifier.to_lowercase()
}

pub(crate) fn reference_identifier(source: &str) -> Option<String> {
    let source = source.trim();
    let identifier = source.strip_prefix("[^")?.strip_suffix(']')?;
    (!identifier.is_empty()).then(|| identifier.to_owned())
}

pub(crate) fn definition_source(source: &str) -> Option<FootnoteDefinitionSource> {
    let mut lines = source.split('\n');
    let first = lines.next()?.trim_start();
    let marker = first.strip_prefix("[^")?;
    let separator = marker.find("]:")?;
    let identifier = marker[..separator].trim();
    if identifier.is_empty() {
        return None;
    }
    let first_body = marker[separator + 2..]
        .strip_prefix(' ')
        .unwrap_or(&marker[separator + 2..]);
    let mut body = first_body.to_owned();
    for line in lines {
        body.push('\n');
        body.push_str(
            line.strip_prefix("    ")
                .or_else(|| line.strip_prefix('\t'))
                .unwrap_or(line),
        );
    }
    Some(FootnoteDefinitionSource {
        identifier: identifier.into(),
        body,
        raw: source.trim_end_matches(['\r', '\n']).to_owned(),
    })
}

fn collect_nodes(
    nodes: &[BlockNode],
    references: &mut Vec<String>,
    definitions: &mut Vec<FootnoteDefinitionSource>,
) {
    for node in nodes {
        match node {
            BlockNode::Root { children, .. }
            | BlockNode::Blockquote { children, .. }
            | BlockNode::Surface { children, .. }
            | BlockNode::List { children, .. }
            | BlockNode::ListItem { children, .. } => {
                collect_nodes(children, references, definitions);
            }
            BlockNode::Paragraph(paragraph) => collect_inline(paragraph, references),
            BlockNode::Heading { children, .. } => collect_inline(children, references),
            BlockNode::Table(table) => {
                for row in table.rows() {
                    for cell in row {
                        collect_inline(cell, references);
                    }
                }
            }
            BlockNode::Custom { node, .. } if node.name() == "editor-source-block" => {
                if let Some(definition) = definition_source(node.as_text()) {
                    definitions.push(definition);
                }
            }
            _ => {}
        }
    }
}

fn collect_inline(paragraph: &Paragraph, references: &mut Vec<String>) {
    for inline in paragraph.children() {
        if inline
            .as_custom()
            .is_some_and(|node| node.name() == "editor-source-inline")
            && let Some(identifier) = inline
                .as_custom()
                .and_then(|node| reference_identifier(node.as_text()))
        {
            references.push(identifier);
        }
    }
}
