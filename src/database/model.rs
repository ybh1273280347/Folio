//! Core data model for Folio document databases (`.base` views and document properties).

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    files::FileKind,
    markdown::frontmatter::FrontMatterValue,
};

pub const BASE_FORMAT_VERSION: u32 = 1;
const DEFAULT_COLUMN_WIDTH: f32 = 150.0;

fn default_true() -> bool {
    true
}

fn default_version() -> u32 {
    BASE_FORMAT_VERSION
}

fn default_col_width() -> f32 {
    DEFAULT_COLUMN_WIDTH
}

/// Supported custom property types in a database view.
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

/// Built-in metadata columns derived from filesystem, tags, and link indices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BuiltInColumn {
    Title,
    Kind,
    Folder,
    Tags,
    Modified,
    Backlinks,
}

impl BuiltInColumn {
    pub const ALL: &'static [Self] = &[
        Self::Title,
        Self::Kind,
        Self::Folder,
        Self::Tags,
        Self::Modified,
        Self::Backlinks,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Title => "$title",
            Self::Kind => "$kind",
            Self::Folder => "$folder",
            Self::Tags => "$tags",
            Self::Modified => "$modified",
            Self::Backlinks => "$backlinks",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "$title" => Some(Self::Title),
            "$kind" => Some(Self::Kind),
            "$folder" => Some(Self::Folder),
            "$tags" => Some(Self::Tags),
            "$modified" => Some(Self::Modified),
            "$backlinks" => Some(Self::Backlinks),
            _ => None,
        }
    }

    pub fn is_readonly(self) -> bool {
        !matches!(self, Self::Tags)
    }

    pub fn is_numeric(self) -> bool {
        matches!(self, Self::Backlinks)
    }
}

/// Identifier for either a built-in metadata column (`$...`) or a document property key.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ColumnKey {
    BuiltIn(BuiltInColumn),
    Property(String),
}

impl ColumnKey {
    pub fn as_str(&self) -> &str {
        match self {
            Self::BuiltIn(col) => col.key(),
            Self::Property(name) => name.as_str(),
        }
    }

    pub fn parse(raw: &str) -> Self {
        if let Some(built_in) = BuiltInColumn::from_key(raw) {
            Self::BuiltIn(built_in)
        } else {
            Self::Property(raw.to_owned())
        }
    }

    pub fn is_primary(&self) -> bool {
        matches!(self, Self::BuiltIn(BuiltInColumn::Title))
    }

    pub fn is_built_in(&self) -> bool {
        matches!(self, Self::BuiltIn(_))
    }

    pub fn is_writable(&self) -> bool {
        match self {
            Self::BuiltIn(col) => !col.is_readonly(),
            Self::Property(_) => true,
        }
    }
}

impl Serialize for ColumnKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ColumnKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::parse(&raw))
    }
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

/// Scope defining which workspace files belong to a `.base` or instant database view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseSource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default = "default_true")]
    pub include_subfolders: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_kinds: Vec<String>,
}

impl Default for BaseSource {
    fn default() -> Self {
        Self {
            folder: None,
            include_subfolders: true,
            tags: Vec::new(),
            file_kinds: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterLogic {
    #[default]
    And,
    Or,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilterOp {
    Is,
    IsNot,
    Contains,
    NotContains,
    Gt,
    Ge,
    Lt,
    Le,
    Before,
    After,
    IsEmpty,
    IsNotEmpty,
    HasAny,
    HasAll,
    HasNone,
}

impl FilterOp {
    pub fn needs_value(self) -> bool {
        !matches!(self, Self::IsEmpty | Self::IsNotEmpty)
    }

    pub fn for_type(ty: PropertyType) -> &'static [Self] {
        match ty {
            PropertyType::Text | PropertyType::Url => &[
                Self::Contains,
                Self::NotContains,
                Self::Is,
                Self::IsNot,
                Self::IsEmpty,
                Self::IsNotEmpty,
            ],
            PropertyType::Number => &[
                Self::Is,
                Self::IsNot,
                Self::Gt,
                Self::Ge,
                Self::Lt,
                Self::Le,
                Self::IsEmpty,
                Self::IsNotEmpty,
            ],
            PropertyType::Select => &[
                Self::Is,
                Self::IsNot,
                Self::IsEmpty,
                Self::IsNotEmpty,
            ],
            PropertyType::MultiSelect => &[
                Self::HasAny,
                Self::HasAll,
                Self::HasNone,
                Self::IsEmpty,
                Self::IsNotEmpty,
            ],
            PropertyType::Date => &[
                Self::Is,
                Self::Before,
                Self::After,
                Self::IsEmpty,
                Self::IsNotEmpty,
            ],
            PropertyType::Bool => &[Self::Is],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FilterValue {
    Bool(bool),
    Number(f64),
    List(Vec<String>),
    Text(String),
}

impl Default for FilterValue {
    fn default() -> Self {
        Self::Text(String::new())
    }
}

impl FilterValue {
    pub fn as_text(&self) -> String {
        match self {
            Self::Text(s) => s.clone(),
            Self::Bool(b) => b.to_string(),
            Self::Number(n) => format_number(*n),
            Self::List(items) => items.join(", "),
        }
    }

    pub fn as_list(&self) -> Vec<String> {
        match self {
            Self::List(items) => items.clone(),
            Self::Text(s) => s
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_owned)
                .collect(),
            Self::Bool(b) => vec![b.to_string()],
            Self::Number(n) => vec![format_number(*n)],
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(n) => Some(*n),
            Self::Text(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            Self::Text(s) => {
                if s.trim().eq_ignore_ascii_case("true") {
                    Some(true)
                } else if s.trim().eq_ignore_ascii_case("false") {
                    Some(false)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FilterCondition {
    pub column: ColumnKey,
    pub op: FilterOp,
    #[serde(default)]
    pub value: FilterValue,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FilterGroup {
    #[serde(default)]
    pub logic: FilterLogic,
    #[serde(default)]
    pub conditions: Vec<FilterCondition>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SortRule {
    pub column: ColumnKey,
    #[serde(default)]
    pub descending: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnStat {
    #[default]
    None,
    Count,
    NonEmpty,
    Empty,
    Sum,
    Avg,
    Min,
    Max,
}

impl ColumnStat {
    pub const ALL: &'static [Self] = &[
        Self::None,
        Self::Count,
        Self::NonEmpty,
        Self::Empty,
        Self::Sum,
        Self::Avg,
        Self::Min,
        Self::Max,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewKind {
    #[default]
    Table,
    Kanban,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColumnConfig {
    pub key: ColumnKey,
    #[serde(default = "default_col_width")]
    pub width: f32,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub stat: ColumnStat,
}

impl ColumnConfig {
    pub fn new(key: ColumnKey, width: f32) -> Self {
        Self {
            key,
            width,
            hidden: false,
            stat: ColumnStat::None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BaseView {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: ViewKind,
    #[serde(default)]
    pub columns: Vec<ColumnConfig>,
    #[serde(default)]
    pub filters: FilterGroup,
    #[serde(default)]
    pub sorts: Vec<SortRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_by: Option<ColumnKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kanban_group_by: Option<ColumnKey>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kanban_card_columns: Vec<ColumnKey>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kanban_column_order: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collapsed_groups: Vec<String>,
}

impl BaseView {
    pub fn default_columns() -> Vec<ColumnConfig> {
        vec![
            ColumnConfig::new(ColumnKey::BuiltIn(BuiltInColumn::Title), 240.0),
            ColumnConfig::new(ColumnKey::BuiltIn(BuiltInColumn::Kind), 84.0),
            ColumnConfig::new(ColumnKey::BuiltIn(BuiltInColumn::Tags), 180.0),
            ColumnConfig::new(ColumnKey::BuiltIn(BuiltInColumn::Folder), 140.0),
            ColumnConfig::new(ColumnKey::BuiltIn(BuiltInColumn::Modified), 130.0),
            ColumnConfig::new(ColumnKey::BuiltIn(BuiltInColumn::Backlinks), 84.0),
        ]
    }

    pub fn new_table(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            kind: ViewKind::Table,
            columns: Self::default_columns(),
            filters: FilterGroup::default(),
            sorts: vec![SortRule {
                column: ColumnKey::BuiltIn(BuiltInColumn::Modified),
                descending: true,
            }],
            group_by: None,
            kanban_group_by: None,
            kanban_card_columns: Vec::new(),
            kanban_column_order: Vec::new(),
            collapsed_groups: Vec::new(),
        }
    }

    pub fn new_kanban(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            kind: ViewKind::Kanban,
            columns: Self::default_columns(),
            filters: FilterGroup::default(),
            sorts: vec![SortRule {
                column: ColumnKey::BuiltIn(BuiltInColumn::Modified),
                descending: true,
            }],
            group_by: None,
            kanban_group_by: None,
            kanban_card_columns: vec![
                ColumnKey::BuiltIn(BuiltInColumn::Tags),
                ColumnKey::BuiltIn(BuiltInColumn::Kind),
                ColumnKey::BuiltIn(BuiltInColumn::Modified),
            ],
            kanban_column_order: Vec::new(),
            collapsed_groups: Vec::new(),
        }
    }
}

/// Top-level `.base` document model (serialized as pretty JSON).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BaseDocument {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub source: BaseSource,
    #[serde(default)]
    pub properties: Vec<PropertySchema>,
    #[serde(default)]
    pub views: Vec<BaseView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_view_id: Option<String>,
}

impl Default for BaseDocument {
    fn default() -> Self {
        Self::default_for_folder(None)
    }
}

impl BaseDocument {
    pub fn default_for_folder(folder: Option<&str>) -> Self {
        let normalized_folder = folder
            .map(|f| f.trim().trim_matches(['/', '\\']).replace('\\', "/"))
            .filter(|f| !f.is_empty());
        Self {
            version: BASE_FORMAT_VERSION,
            source: BaseSource {
                folder: normalized_folder,
                include_subfolders: true,
                tags: Vec::new(),
                file_kinds: Vec::new(),
            },
            properties: Vec::new(),
            views: vec![
                BaseView::new_table("table", "表格"),
                BaseView::new_kanban("kanban", "看板"),
            ],
            active_view_id: Some("table".to_owned()),
        }
    }

    pub fn default_for_tags(tags: Vec<String>) -> Self {
        let mut doc = Self::default_for_folder(None);
        doc.source.tags = tags;
        doc
    }

    pub fn from_json(raw: &str) -> Result<Self, String> {
        let mut doc: Self = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        if doc.views.is_empty() {
            doc.views.push(BaseView::new_table("table", "表格"));
        }
        if doc.active_view_id.is_none()
            || !doc
                .views
                .iter()
                .any(|view| Some(view.id.as_str()) == doc.active_view_id.as_deref())
        {
            doc.active_view_id = doc.views.first().map(|v| v.id.clone());
        }
        Ok(doc)
    }

    pub fn to_json(&self) -> Result<String, String> {
        let mut s = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        s.push('\n');
        Ok(s)
    }

    pub fn active_view(&self) -> &BaseView {
        self.active_view_id
            .as_deref()
            .and_then(|id| self.views.iter().find(|v| v.id == id))
            .unwrap_or(&self.views[0])
    }

    pub fn active_view_mut(&mut self) -> &mut BaseView {
        let idx = self
            .active_view_id
            .as_deref()
            .and_then(|id| self.views.iter().position(|v| v.id == id))
            .unwrap_or(0);
        &mut self.views[idx]
    }

    pub fn property_schema(&self, key: &str) -> Option<&PropertySchema> {
        self.properties.iter().find(|p| p.key == key)
    }

    pub fn property_schema_mut(&mut self, key: &str) -> Option<&mut PropertySchema> {
        self.properties.iter_mut().find(|p| p.key == key)
    }

    pub fn column_type(&self, col: &ColumnKey) -> PropertyType {
        match col {
            ColumnKey::BuiltIn(BuiltInColumn::Title | BuiltInColumn::Folder) => PropertyType::Text,
            ColumnKey::BuiltIn(BuiltInColumn::Kind) => PropertyType::Select,
            ColumnKey::BuiltIn(BuiltInColumn::Tags) => PropertyType::MultiSelect,
            ColumnKey::BuiltIn(BuiltInColumn::Modified) => PropertyType::Date,
            ColumnKey::BuiltIn(BuiltInColumn::Backlinks) => PropertyType::Number,
            ColumnKey::Property(key) => self
                .property_schema(key)
                .map(|s| s.ty)
                .unwrap_or(PropertyType::Text),
        }
    }

    /// Infer property schemas and select options from scanned rows within `self.source`,
    /// preserving any explicitly declared schemas and adding newly discovered columns to views.
    pub fn sync_discovered_properties(&mut self, rows: &[DocumentRow]) {
        let matching_rows: Vec<&DocumentRow> = rows
            .iter()
            .filter(|row| row_matches_source(row, &self.source))
            .collect();

        let mut observed_by_key: BTreeMap<String, Vec<&CellValue>> = BTreeMap::new();
        for row in &matching_rows {
            for (key, val) in &row.properties {
                if !val.is_empty() {
                    observed_by_key.entry(key.clone()).or_default().push(val);
                }
            }
        }

        // First update options for existing Select/MultiSelect schemas.
        for schema in &mut self.properties {
            if matches!(schema.ty, PropertyType::Select | PropertyType::MultiSelect)
                && let Some(vals) = observed_by_key.get(&schema.key)
            {
                for val in vals {
                    match val {
                        CellValue::List(items) => {
                            for item in items {
                                schema.ensure_option(item);
                            }
                        }
                        _ => {
                            let plain = val.as_plain_text();
                            if !plain.is_empty() {
                                schema.ensure_option(&plain);
                            }
                        }
                    }
                }
            }
        }

        // Infer schemas for newly observed keys.
        let mut added_keys = Vec::new();
        for (key, vals) in observed_by_key {
            if self.properties.iter().any(|s| s.key == key) {
                continue;
            }
            let ty = infer_property_type(&key, &vals);
            let mut schema = PropertySchema::new(key.clone(), ty);
            if matches!(ty, PropertyType::Select | PropertyType::MultiSelect) {
                for val in vals {
                    match val {
                        CellValue::List(items) => {
                            for item in items {
                                schema.ensure_option(item);
                            }
                        }
                        _ => {
                            let plain = val.as_plain_text();
                            if !plain.is_empty() {
                                schema.ensure_option(&plain);
                            }
                        }
                    }
                }
            }
            self.properties.push(schema);
            added_keys.push(key);
        }

        // Ensure every view knows about all schema columns (appended before $modified/$backlinks or at end).
        for view in &mut self.views {
            for schema in &self.properties {
                let col_key = ColumnKey::Property(schema.key.clone());
                if !view.columns.iter().any(|c| c.key == col_key) {
                    let width = match schema.ty {
                        PropertyType::Bool => 72.0,
                        PropertyType::Number => 96.0,
                        PropertyType::Date => 124.0,
                        PropertyType::Select => 124.0,
                        PropertyType::MultiSelect => 170.0,
                        PropertyType::Url => 190.0,
                        PropertyType::Text => 160.0,
                    };
                    view.columns.push(ColumnConfig::new(col_key.clone(), width));
                }
            }
            if view.kind == ViewKind::Kanban && view.kanban_group_by.is_none() {
                view.kanban_group_by = default_kanban_group_column(&self.properties);
            }
            if view.kind == ViewKind::Kanban && !added_keys.is_empty() {
                for key in &added_keys {
                    let col_key = ColumnKey::Property(key.clone());
                    if Some(&col_key) != view.kanban_group_by.as_ref()
                        && !view.kanban_card_columns.contains(&col_key)
                        && view.kanban_card_columns.len() < 4
                    {
                        view.kanban_card_columns.push(col_key);
                    }
                }
            }
        }
    }
}

pub fn default_kanban_group_column(properties: &[PropertySchema]) -> Option<ColumnKey> {
    if let Some(status) = properties.iter().find(|p| {
        matches!(p.ty, PropertyType::Select)
            && (p.key.eq_ignore_ascii_case("status") || p.key == "状态")
    }) {
        return Some(ColumnKey::Property(status.key.clone()));
    }
    if let Some(first_select) = properties.iter().find(|p| p.ty == PropertyType::Select) {
        return Some(ColumnKey::Property(first_select.key.clone()));
    }
    if let Some(first_bool) = properties.iter().find(|p| p.ty == PropertyType::Bool) {
        return Some(ColumnKey::Property(first_bool.key.clone()));
    }
    None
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
            Self::Number(n) => Some(*n),
            Self::Text(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }
    }

    pub fn from_frontmatter(value: &FrontMatterValue, hint: Option<PropertyType>) -> Self {
        match value {
            FrontMatterValue::Bool(b) => match hint {
                Some(PropertyType::Text) => Self::Text(b.to_string()),
                _ => Self::Bool(*b),
            },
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
                match hint {
                    Some(PropertyType::Number) => trimmed
                        .parse::<f64>()
                        .map(Self::Number)
                        .unwrap_or_else(|_| Self::Text(trimmed.to_owned())),
                    Some(PropertyType::Bool) => {
                        if trimmed.eq_ignore_ascii_case("true") {
                            Self::Bool(true)
                        } else if trimmed.eq_ignore_ascii_case("false") {
                            Self::Bool(false)
                        } else {
                            Self::Text(trimmed.to_owned())
                        }
                    }
                    Some(PropertyType::Date) => Self::Date(trimmed.to_owned()),
                    Some(PropertyType::Url) => Self::Url(trimmed.to_owned()),
                    Some(PropertyType::MultiSelect) => {
                        let items: Vec<String> = trimmed
                            .split(',')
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
                    _ => Self::Text(trimmed.to_owned()),
                }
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
            PropertyType::Number => trimmed
                .parse::<f64>()
                .map(Self::Number)
                .unwrap_or_else(|_| Self::Text(trimmed.to_owned())),
            PropertyType::Bool => {
                Self::Bool(trimmed.eq_ignore_ascii_case("true") || trimmed == "1" || trimmed == "是")
            }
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

/// One scanned workspace file projected as a database row.
#[derive(Clone, Debug, PartialEq)]
pub struct DocumentRow {
    pub path: String,
    pub title: String,
    pub kind: FileKind,
    pub folder: String,
    pub modified_ms: i64,
    pub tags: Vec<String>,
    pub backlinks: usize,
    pub properties: BTreeMap<String, CellValue>,
}

impl DocumentRow {
    pub fn cell_value(&self, col: &ColumnKey, schema_ty: Option<PropertyType>) -> CellValue {
        match col {
            ColumnKey::BuiltIn(BuiltInColumn::Title) => CellValue::Text(self.title.clone()),
            ColumnKey::BuiltIn(BuiltInColumn::Kind) => {
                CellValue::Text(file_kind_key(self.kind).to_owned())
            }
            ColumnKey::BuiltIn(BuiltInColumn::Folder) => {
                if self.folder.is_empty() {
                    CellValue::Empty
                } else {
                    CellValue::Text(self.folder.clone())
                }
            }
            ColumnKey::BuiltIn(BuiltInColumn::Tags) => {
                if self.tags.is_empty() {
                    CellValue::Empty
                } else {
                    CellValue::List(self.tags.clone())
                }
            }
            ColumnKey::BuiltIn(BuiltInColumn::Modified) => {
                if self.modified_ms <= 0 {
                    CellValue::Empty
                } else {
                    CellValue::Date(format_timestamp_iso_date(self.modified_ms))
                }
            }
            ColumnKey::BuiltIn(BuiltInColumn::Backlinks) => CellValue::Number(self.backlinks as f64),
            ColumnKey::Property(key) => {
                let Some(val) = self.properties.get(key) else {
                    return CellValue::Empty;
                };
                coerce_cell_for_type(val, schema_ty)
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
        (CellValue::Text(s), PropertyType::Number) => s
            .trim()
            .parse::<f64>()
            .map(CellValue::Number)
            .unwrap_or_else(|_| CellValue::Text(s.clone())),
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

pub fn row_matches_source(row: &DocumentRow, source: &BaseSource) -> bool {
    if let Some(folder) = source
        .folder
        .as_deref()
        .map(|f| f.trim().trim_matches(['/', '\\']).replace('\\', "/"))
        .filter(|f| !f.is_empty())
    {
        if source.include_subfolders {
            let matches_exact = path_segment_eq(&row.folder, &folder);
            let matches_child = row.folder.len() > folder.len()
                && row.folder.as_bytes().get(folder.len()) == Some(&b'/')
                && path_segment_eq(&row.folder[..folder.len()], &folder);
            if !matches_exact && !matches_child {
                return false;
            }
        } else if !path_segment_eq(&row.folder, &folder) {
            return false;
        }
    }

    if !source.file_kinds.is_empty() {
        let kind_key = file_kind_key(row.kind);
        if !source
            .file_kinds
            .iter()
            .any(|allowed| allowed.trim().eq_ignore_ascii_case(kind_key))
        {
            return false;
        }
    }

    if !source.tags.is_empty() {
        let row_tags: BTreeSet<String> = row.tags.iter().map(|t| t.to_lowercase()).collect();
        if !source
            .tags
            .iter()
            .all(|required| row_tags.contains(&required.trim().to_lowercase()))
        {
            return false;
        }
    }

    true
}

fn path_segment_eq(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

pub fn file_kind_key(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Markdown => "md",
        FileKind::Pdf => "pdf",
        FileKind::Canvas => "canvas",
        FileKind::Drawio => "drawio",
        FileKind::Html => "html",
        FileKind::Image => "image",
        FileKind::Text => "text",
        FileKind::Base => "base",
    }
}

pub fn title_from_rel_path(rel_path: &str) -> String {
    let path = Path::new(rel_path);
    let name = path.file_name().and_then(|s| s.to_str()).unwrap_or(rel_path);
    if let Some(stem) = name.strip_suffix(".drawio.svg") {
        return stem.to_owned();
    }
    path.file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(name)
        .to_owned()
}

pub fn folder_from_rel_path(rel_path: &str) -> String {
    let normalized = rel_path.replace('\\', "/");
    normalized
        .rsplit_once('/')
        .map(|(dir, _)| dir.to_owned())
        .unwrap_or_default()
}

pub fn format_number(n: f64) -> String {
    if (n - n.trunc()).abs() < 1e-9 && n.abs() < 1e15 {
        format!("{}", n.trunc() as i64)
    } else {
        let s = format!("{n:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

pub fn format_timestamp_iso_date(ms: i64) -> String {
    use chrono::{DateTime, Local};
    let secs = ms.div_euclid(1000);
    let nanos = (ms.rem_euclid(1000) * 1_000_000) as u32;
    DateTime::from_timestamp(secs, nanos)
        .map(|dt| dt.with_timezone(&Local).format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

fn looks_like_date(s: &str) -> bool {
    let bytes = s.trim().as_bytes();
    bytes.len() >= 10
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(u8::is_ascii_digit)
}

fn infer_property_type(key: &str, values: &[&CellValue]) -> PropertyType {
    if values.is_empty() {
        return PropertyType::Text;
    }
    if values.iter().all(|v| matches!(v, CellValue::Bool(_))) {
        return PropertyType::Bool;
    }
    if values.iter().any(|v| matches!(v, CellValue::List(_))) {
        return PropertyType::MultiSelect;
    }
    let texts: Vec<String> = values.iter().map(|v| v.as_plain_text()).collect();
    if texts
        .iter()
        .all(|t| t.starts_with("http://") || t.starts_with("https://"))
    {
        return PropertyType::Url;
    }
    if texts.iter().all(|t| looks_like_date(t)) {
        return PropertyType::Date;
    }
    if texts.iter().all(|t| t.trim().parse::<f64>().is_ok()) {
        return PropertyType::Number;
    }
    let lower = key.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "status" | "state" | "stage" | "priority" | "category" | "kind" | "type" | "role"
    ) || matches!(key, "状态" | "进度" | "优先级" | "分类" | "类型" | "阶段")
    {
        return PropertyType::Select;
    }
    PropertyType::Text
}
