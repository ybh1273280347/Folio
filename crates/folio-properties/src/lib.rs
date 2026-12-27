//! Shared project property definitions, YAML values and typed document cells.

pub mod yaml;

use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Parsed YAML retains unsupported structures for display without indexing them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrontMatterValue {
    Text(String),
    Bool(bool),
    List(Arc<[String]>),
    Raw(String),
}

impl FrontMatterValue {
    /// Existing selections and tags accept only strings and lists.
    pub fn selection_values(&self, multi: bool) -> Vec<String> {
        match self {
            Self::List(items) => items.to_vec(),
            Self::Text(text) if multi => text
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_owned)
                .collect(),
            Self::Text(text) if !text.trim().is_empty() => vec![text.trim().to_owned()],
            _ => Vec::new(),
        }
    }

    /// Explicit conversion also promotes a boolean to a single option.
    pub fn as_multi_select(&self) -> Vec<String> {
        match self {
            Self::Bool(value) => vec![value.to_string()],
            _ => self.selection_values(true),
        }
    }
}

/// Supported project property types.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PropertyType {
    #[default]
    Text,
    Number,
    Select,
    MultiSelect,
    Date,
    Bool,
    Url,
}

impl PropertyType {
    pub const ALL: &'static [Self] = &[
        Self::Text,
        Self::Number,
        Self::Select,
        Self::MultiSelect,
        Self::Date,
        Self::Bool,
        Self::Url,
    ];
}

/// Select/MultiSelect option metadata with a palette color slot (`0..=7`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectOption {
    pub value: String,
    #[serde(default)]
    pub color: u8,
}

/// Schema definition for a user-defined property column.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropertySchema {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub ty: PropertyType,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<SelectOption>,
}

impl PropertySchema {
    pub fn new(key: impl Into<String>, ty: PropertyType) -> Self {
        Self {
            key: key.into(),
            label: None,
            ty,
            options: Vec::new(),
        }
    }

    pub fn display_name(&self) -> &str {
        self.label
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(self.key.as_str())
    }

    pub fn option_color(&self, value: &str) -> Option<u8> {
        self.options
            .iter()
            .find(|opt| opt.value == value)
            .map(|opt| opt.color)
    }

    pub fn ensure_option(&mut self, value: &str) -> bool {
        let trimmed = value.trim();
        if trimmed.is_empty() || self.options.iter().any(|opt| opt.value == trimmed) {
            return false;
        }
        let color = (self.options.len() % 6) as u8;
        self.options.push(SelectOption {
            value: trimmed.to_owned(),
            color,
        });
        true
    }
}

/// Typed cell value stored in memory and serialized for non-Markdown properties.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum CellValue {
    #[default]
    Empty,
    Text(String),
    Number(f64),
    Bool(bool),
    Date(String),
    Url(String),
    List(Vec<String>),
}

pub fn parse_finite_number(text: &str) -> Option<f64> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite())
}

impl CellValue {
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Empty => true,
            Self::Text(s) | Self::Date(s) | Self::Url(s) => s.trim().is_empty(),
            Self::List(items) => items.is_empty(),
            Self::Number(_) | Self::Bool(_) => false,
        }
    }

    pub fn as_plain_text(&self) -> String {
        match self {
            Self::Empty => String::new(),
            Self::Text(s) | Self::Date(s) | Self::Url(s) => s.clone(),
            Self::Number(n) => format_number(*n),
            Self::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
            Self::List(items) => items.join(", "),
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(n) if n.is_finite() => Some(*n),
            Self::Text(s) => parse_finite_number(s),
            _ => None,
        }
    }

    /// Disk projections are independent of the current project schema.
    pub fn from_frontmatter(value: &FrontMatterValue) -> Self {
        match value {
            FrontMatterValue::Bool(b) => Self::Bool(*b),
            FrontMatterValue::List(items) => {
                let clean: Vec<String> = items
                    .iter()
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                if clean.is_empty() {
                    Self::Empty
                } else {
                    Self::List(clean)
                }
            }
            FrontMatterValue::Text(raw) | FrontMatterValue::Raw(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Self::Empty;
                }
                Self::Text(trimmed.to_owned())
            }
        }
    }

    pub fn to_frontmatter(&self) -> Option<FrontMatterValue> {
        match self {
            Self::Empty => None,
            Self::Text(s) | Self::Date(s) | Self::Url(s) => {
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(FrontMatterValue::Text(trimmed.to_owned()))
                }
            }
            Self::Number(n) => Some(FrontMatterValue::Text(format_number(*n))),
            Self::Bool(b) => Some(FrontMatterValue::Bool(*b)),
            Self::List(items) => Some(FrontMatterValue::List(items.clone().into())),
        }
    }

    pub fn parse_for_type(raw: &str, ty: PropertyType) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Self::Empty;
        }
        match ty {
            PropertyType::Text | PropertyType::Select => Self::Text(trimmed.to_owned()),
            PropertyType::Number => parse_finite_number(trimmed)
                .map(Self::Number)
                .unwrap_or_else(|| Self::Text(trimmed.to_owned())),
            PropertyType::Bool => Self::Bool(
                trimmed.eq_ignore_ascii_case("true") || trimmed == "1" || trimmed == "是",
            ),
            PropertyType::Date => Self::Date(trimmed.to_owned()),
            PropertyType::Url => Self::Url(trimmed.to_owned()),
            PropertyType::MultiSelect => {
                let items: Vec<String> = trimmed
                    .split([',', '，'])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                if items.is_empty() {
                    Self::Empty
                } else {
                    Self::List(items)
                }
            }
        }
    }
}

pub fn coerce_cell_for_type(val: &CellValue, ty: Option<PropertyType>) -> CellValue {
    let Some(ty) = ty else {
        return val.clone();
    };
    match (val, ty) {
        (CellValue::Empty, _) => CellValue::Empty,
        (CellValue::Number(n), PropertyType::Number) => CellValue::Number(*n),
        (CellValue::Text(s), PropertyType::Number) => parse_finite_number(s)
            .map(CellValue::Number)
            .unwrap_or_else(|| CellValue::Text(s.clone())),
        (CellValue::Bool(b), PropertyType::Bool) => CellValue::Bool(*b),
        (CellValue::Text(s), PropertyType::Bool) => {
            if s.trim().eq_ignore_ascii_case("true") {
                CellValue::Bool(true)
            } else if s.trim().eq_ignore_ascii_case("false") {
                CellValue::Bool(false)
            } else {
                CellValue::Text(s.clone())
            }
        }
        (CellValue::Text(s), PropertyType::Date) => CellValue::Date(s.clone()),
        (CellValue::Text(s), PropertyType::Url) => CellValue::Url(s.clone()),
        (CellValue::Text(s), PropertyType::MultiSelect) => {
            let items: Vec<String> = s
                .split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect();
            if items.is_empty() {
                CellValue::Empty
            } else {
                CellValue::List(items)
            }
        }
        (CellValue::List(items), PropertyType::Text | PropertyType::Select) => {
            if items.is_empty() {
                CellValue::Empty
            } else {
                CellValue::Text(items.join(", "))
            }
        }
        _ => val.clone(),
    }
}

pub fn format_number(n: f64) -> String {
    if (n - n.trunc()).abs() < 1e-9 && n.abs() < 1e15 {
        format!("{}", n.trunc() as i64)
    } else {
        let s = format!("{n:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}
