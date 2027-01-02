//! Core data model for Folio document databases (`.base` views and document properties).

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::files::FileKind;
use folio_properties::{CellValue, PropertySchema, PropertyType, coerce_cell_for_type, format_number, parse_finite_number};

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

/// Whether a `.base` pulls files dynamically via rules or tracks an explicit file list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BaseSourceMode {
    #[default]
    Auto,
    Manual,
}

impl BaseSourceMode {
    pub fn is_auto(&self) -> bool {
        matches!(self, Self::Auto)
    }

    pub fn is_manual(&self) -> bool {
        matches!(self, Self::Manual)
    }
}

/// Scope defining which workspace files belong to a `.base` or instant database view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseSource {
    #[serde(default, skip_serializing_if = "BaseSourceMode::is_auto")]
    pub mode: BaseSourceMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    #[serde(default = "default_true")]
    pub include_subfolders: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_kinds: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

impl Default for BaseSource {
    fn default() -> Self {
        Self {
            mode: BaseSourceMode::Auto,
            folder: None,
            include_subfolders: true,
            tags: Vec::new(),
            file_kinds: Vec::new(),
            files: Vec::new(),
        }
    }
}

impl BaseSource {
    pub fn normalize_tracked_path(raw: &str) -> Option<String> {
        let mut s = raw.trim().replace('\\', "/");
        while let Some(rest) = s.strip_prefix("./") {
            s = rest.to_owned();
        }
        let s = s.trim_matches('/').to_owned();
        if s.is_empty() { None } else { Some(s) }
    }

    pub fn is_manual(&self) -> bool {
        self.mode.is_manual()
    }

    pub fn contains_file(&self, path: &str) -> bool {
        let Some(norm) = Self::normalize_tracked_path(path) else {
            return false;
        };
        self.files.iter().any(|p| path_segment_eq(p, &norm))
    }

    pub fn add_files<I, S>(&mut self, paths: I) -> usize
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut added = 0;
        for raw in paths {
            let Some(norm) = Self::normalize_tracked_path(raw.as_ref()) else {
                continue;
            };
            if crate::files::is_base(&norm) {
                continue;
            }
            if !self.files.iter().any(|p| path_segment_eq(p, &norm)) {
                self.files.push(norm);
                added += 1;
            }
        }
        added
    }

    pub fn remove_files<I, S>(&mut self, paths: I) -> usize
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let targets: Vec<String> = paths
            .into_iter()
            .filter_map(|p| Self::normalize_tracked_path(p.as_ref()))
            .collect();
        if targets.is_empty() {
            return 0;
        }
        let before = self.files.len();
        self.files
            .retain(|p| !targets.iter().any(|t| path_segment_eq(p, t)));
        before.saturating_sub(self.files.len())
    }

    pub fn set_files<I, S>(&mut self, paths: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.files.clear();
        self.add_files(paths);
    }

    pub fn normalize_files(&mut self) {
        let prev = std::mem::take(&mut self.files);
        self.add_files(prev);
    }

    pub fn missing_files(&self, rows: &[DocumentRow]) -> Vec<String> {
        if !self.is_manual() {
            return Vec::new();
        }
        let existing: HashSet<String> = rows
            .iter()
            .filter_map(|r| Self::normalize_tracked_path(&r.path))
            .map(|p| normalize_match_key(&p))
            .collect();
        self.files
            .iter()
            .filter(|p| !existing.contains(&normalize_match_key(p)))
            .cloned()
            .collect()
    }

    pub fn prune_missing_files(&mut self, rows: &[DocumentRow]) -> usize {
        if !self.is_manual() {
            return 0;
        }
        let existing: HashSet<String> = rows
            .iter()
            .filter_map(|r| Self::normalize_tracked_path(&r.path))
            .map(|p| normalize_match_key(&p))
            .collect();
        let before = self.files.len();
        self.files
            .retain(|p| existing.contains(&normalize_match_key(p)));
        before.saturating_sub(self.files.len())
    }

    pub fn relocate_paths(&mut self, moves: &[(String, String)], is_folder: bool) -> bool {
        if moves.is_empty() {
            return false;
        }
        let mut changed = false;
        if is_folder && let Some(folder) = self.folder.clone() {
            let norm = folder.trim().trim_matches(['/', '\\']).replace('\\', "/");
            if let Some(next) = crate::files::remap_project_path_by(
                &norm,
                moves.iter().map(|(old, new)| (old.as_str(), new.as_str())),
                true,
                path_segment_eq,
            ) && next != norm
            {
                let next_clean = next.trim_matches('/').to_owned();
                self.folder = (!next_clean.is_empty()).then_some(next_clean);
                changed = true;
            }
        }
        if !self.files.is_empty() {
            let mut next_files = Vec::with_capacity(self.files.len());
            for path in &self.files {
                let relocated = crate::files::remap_project_path_by(
                    path,
                    moves.iter().map(|(old, new)| (old.as_str(), new.as_str())),
                    is_folder,
                    path_segment_eq,
                )
                .and_then(|p| Self::normalize_tracked_path(&p));
                let candidate = match relocated {
                    Some(next) if next != *path => {
                        changed = true;
                        next
                    }
                    _ => path.clone(),
                };
                if !next_files.iter().any(|existing: &String| path_segment_eq(existing, &candidate)) {
                    next_files.push(candidate);
                } else {
                    changed = true;
                }
            }
            if changed {
                self.files = next_files;
            }
        }
        changed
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
pub enum RowHeight {
    Compact,
    #[default]
    Standard,
    Comfortable,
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub relative_time: bool,
}

impl ColumnConfig {
    pub fn new(key: ColumnKey, width: f32) -> Self {
        Self {
            key,
            width,
            hidden: false,
            stat: ColumnStat::None,
            relative_time: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BaseView {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub columns: Vec<ColumnConfig>,
    #[serde(default)]
    pub filters: FilterGroup,
    #[serde(default)]
    pub sorts: Vec<SortRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_by: Option<ColumnKey>,
    #[serde(default)]
    pub row_height: RowHeight,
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
        ]
    }

    pub fn new_table(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            columns: Self::default_columns(),
            filters: FilterGroup::default(),
            sorts: vec![SortRule {
                column: ColumnKey::BuiltIn(BuiltInColumn::Modified),
                descending: true,
            }],
            group_by: None,
            row_height: RowHeight::default(),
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
                mode: BaseSourceMode::Auto,
                folder: normalized_folder,
                include_subfolders: true,
                tags: Vec::new(),
                file_kinds: Vec::new(),
                files: Vec::new(),
            },
            properties: Vec::new(),
            views: vec![BaseView::new_table("table", "默认视图")],
            active_view_id: Some("table".to_owned()),
        }
    }

    pub fn default_manual<I, S>(files: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut source = BaseSource {
            mode: BaseSourceMode::Manual,
            ..Default::default()
        };
        source.add_files(files);
        Self {
            version: BASE_FORMAT_VERSION,
            source,
            properties: Vec::new(),
            views: vec![BaseView::new_table("table", "默认视图")],
            active_view_id: Some("table".to_owned()),
        }
    }

    pub fn relocate_paths(&mut self, moves: &[(String, String)], is_folder: bool) -> bool {
        self.source.relocate_paths(moves, is_folder)
    }

    pub fn from_json(raw: &str) -> Result<Self, String> {
        let mut doc: Self = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        doc.source.normalize_files();
        if doc.views.is_empty() {
            doc.views.push(BaseView::new_table("table", "表格"));
        }
        for view in &mut doc.views {
            view.columns
                .retain(|c| c.key != ColumnKey::BuiltIn(BuiltInColumn::Backlinks));
            view.sorts
                .retain(|s| s.column != ColumnKey::BuiltIn(BuiltInColumn::Backlinks));
            view.filters
                .conditions
                .retain(|f| f.column != ColumnKey::BuiltIn(BuiltInColumn::Backlinks));
            if view.group_by == Some(ColumnKey::BuiltIn(BuiltInColumn::Backlinks)) {
                view.group_by = None;
            }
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
        self.sync_discovered_properties_with_project(rows, &[]);
    }

    pub fn sync_discovered_properties_with_project(
        &mut self,
        rows: &[DocumentRow],
        project_schemas: &[PropertySchema],
    ) {
        for existing in &mut self.properties {
            if let Some(proj) = project_schemas.iter().find(|s| s.key == existing.key) {
                *existing = proj.clone();
            }
        }

        let mut observed_by_key: BTreeMap<&str, Vec<&CellValue>> = BTreeMap::new();
        for row in rows.iter().filter(|row| row_matches_source(row, &self.source)) {
            for (key, val) in &row.properties {
                if !val.is_empty() {
                    observed_by_key.entry(key).or_default().push(val);
                }
            }
        }

        // First update options for existing Select/MultiSelect schemas.
        for schema in &mut self.properties {
            if matches!(schema.ty, PropertyType::Select | PropertyType::MultiSelect)
                && let Some(vals) = observed_by_key.remove(schema.key.as_str())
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

        // Infer schemas for newly observed keys (preferring matching project schema when declared).
        for (key, vals) in observed_by_key {
            if self.properties.iter().any(|s| s.key == key) {
                continue;
            }
            let mut schema = if let Some(proj) = project_schemas.iter().find(|s| s.key == key) {
                proj.clone()
            } else {
                let ty = infer_property_type(&key, &vals);
                PropertySchema::new(key, ty)
            };
            if matches!(schema.ty, PropertyType::Select | PropertyType::MultiSelect) {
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
        }

        // Ensure every view knows about all schema columns.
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
                    view.columns.push(ColumnConfig::new(col_key, width));
                }
            }
        }
    }

    pub fn apply_project_schema(&mut self, schema: &PropertySchema) -> bool {
        if let Some(existing) = self.property_schema_mut(&schema.key) {
            if existing != schema {
                *existing = schema.clone();
                return true;
            }
            return false;
        }
        let col_key = ColumnKey::Property(schema.key.clone());
        if self
            .views
            .iter()
            .any(|v| v.columns.iter().any(|c| c.key == col_key))
        {
            self.properties.push(schema.clone());
            return true;
        }
        false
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

    pub fn is_cell_empty(&self, col: &ColumnKey, schema_ty: Option<PropertyType>) -> bool {
        match col {
            ColumnKey::BuiltIn(BuiltInColumn::Title) => self.title.is_empty(),
            ColumnKey::BuiltIn(BuiltInColumn::Kind) => false,
            ColumnKey::BuiltIn(BuiltInColumn::Folder) => self.folder.is_empty(),
            ColumnKey::BuiltIn(BuiltInColumn::Tags) => self.tags.is_empty(),
            ColumnKey::BuiltIn(BuiltInColumn::Modified) => self.modified_ms <= 0,
            ColumnKey::BuiltIn(BuiltInColumn::Backlinks) => false,
            ColumnKey::Property(key) => match self.properties.get(key) {
                None => true,
                Some(val) => coerce_cell_for_type(val, schema_ty).is_empty(),
            },
        }
    }
}

/// Pre-normalized [`BaseSource`] predicate hoisted out of row loops.
pub(crate) struct PreparedSource {
    mode: BaseSourceMode,
    folder: Option<String>,
    include_subfolders: bool,
    file_kinds: Vec<String>,
    tags_lower: Vec<String>,
    file_keys: HashSet<String>,
}

impl PreparedSource {
    pub(crate) fn new(source: &BaseSource) -> Self {
        let folder = source
            .folder
            .as_deref()
            .map(|f| f.trim().trim_matches(['/', '\\']).replace('\\', "/"))
            .filter(|f| !f.is_empty());
        let file_kinds = source
            .file_kinds
            .iter()
            .map(|k| k.trim().to_owned())
            .collect();
        let tags_lower = source
            .tags
            .iter()
            .map(|t| t.trim().to_lowercase())
            .collect();
        let file_keys = if source.mode.is_manual() {
            source
                .files
                .iter()
                .filter_map(|p| BaseSource::normalize_tracked_path(p))
                .map(|p| normalize_match_key(&p))
                .collect()
        } else {
            HashSet::new()
        };
        Self {
            mode: source.mode,
            folder,
            include_subfolders: source.include_subfolders,
            file_kinds,
            tags_lower,
            file_keys,
        }
    }

    pub(crate) fn matches(&self, row: &DocumentRow) -> bool {
        if self.mode.is_manual() {
            let Some(norm) = BaseSource::normalize_tracked_path(&row.path) else {
                return false;
            };
            return self.file_keys.contains(&normalize_match_key(&norm));
        }

        if let Some(folder) = self.folder.as_deref() {
            if self.include_subfolders {
                let matches_exact = path_segment_eq(&row.folder, folder);
                let matches_child = row.folder.len() > folder.len()
                    && row.folder.as_bytes().get(folder.len()) == Some(&b'/')
                    && path_segment_eq(&row.folder[..folder.len()], folder);
                if !matches_exact && !matches_child {
                    return false;
                }
            } else if !path_segment_eq(&row.folder, folder) {
                return false;
            }
        }

        if !self.file_kinds.is_empty() {
            let kind_key = file_kind_key(row.kind);
            if !self
                .file_kinds
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(kind_key))
            {
                return false;
            }
        }

        if !self.tags_lower.is_empty() {
            if !self.tags_lower.iter().all(|required| {
                row.tags.iter().any(|t| {
                    if t.is_ascii() && required.is_ascii() {
                        t.eq_ignore_ascii_case(required)
                    } else {
                        t.to_lowercase() == *required
                    }
                })
            }) {
                return false;
            }
        }

        true
    }
}

pub fn row_matches_source(row: &DocumentRow, source: &BaseSource) -> bool {
    PreparedSource::new(source).matches(row)
}

fn path_segment_eq(a: &str, b: &str) -> bool {
    if cfg!(windows) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn normalize_match_key(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_owned()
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

pub fn file_ext_badge(path: &str) -> Option<String> {
    let ext = Path::new(path).extension()?.to_str()?.trim();
    if ext.is_empty() {
        None
    } else {
        Some(format!(".{}", ext.to_ascii_lowercase()))
    }
}

pub fn row_kind_display(kind: FileKind, path: &str) -> String {
    if kind == FileKind::Text {
        file_ext_badge(path)
            .map(|ext| ext.to_ascii_uppercase())
            .unwrap_or_else(|| "OTHERS".to_owned())
    } else {
        file_kind_key(kind).to_ascii_uppercase()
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

/// Caches uniform per-UTC-day local timezone offsets so sorting/filtering thousands
/// of timestamps avoids repeated OS timezone queries while preserving exact DST behavior.
#[derive(Default)]
pub(crate) struct LocalDateCache {
    /// Maps `utc_day` -> `Some(offset_secs)` when the entire UTC day shares one local offset,
    /// or `None` on a DST transition day (falling back to exact `chrono::Local`).
    utc_day_offsets: HashMap<i64, Option<i64>>,
}

impl LocalDateCache {
    const UNIX_EPOCH_CE_DAYS: i32 = 719_163;

    pub(crate) fn local_day_index(&mut self, ms: i64) -> Option<i32> {
        use chrono::{DateTime, Datelike, Local, Offset};
        if ms <= 0 {
            return None;
        }
        let secs = ms.div_euclid(1000);
        let utc_day = secs.div_euclid(86_400);
        let offset = *self.utc_day_offsets.entry(utc_day).or_insert_with(|| {
            let day_start = utc_day.checked_mul(86_400)?;
            let day_end = day_start.checked_add(86_399)?;
            let o1 = DateTime::from_timestamp(day_start, 0)?
                .with_timezone(&Local)
                .offset()
                .fix()
                .local_minus_utc() as i64;
            let o2 = DateTime::from_timestamp(day_end, 0)?
                .with_timezone(&Local)
                .offset()
                .fix()
                .local_minus_utc() as i64;
            (o1 == o2).then_some(o1)
        });
        if let Some(off_secs) = offset {
            let local_day = (secs + off_secs).div_euclid(86_400);
            Self::UNIX_EPOCH_CE_DAYS.checked_add(i32::try_from(local_day).ok()?)
        } else {
            let nanos = (ms.rem_euclid(1000) * 1_000_000) as u32;
            DateTime::from_timestamp(secs, nanos)
                .map(|dt| dt.with_timezone(&Local).date_naive().num_days_from_ce())
        }
    }

    pub(crate) fn local_naive_date(&mut self, ms: i64) -> Option<chrono::NaiveDate> {
        self.local_day_index(ms)
            .and_then(chrono::NaiveDate::from_num_days_from_ce_opt)
    }
}

pub fn format_timestamp_iso_date(ms: i64) -> String {
    use chrono::{DateTime, Datelike, Local};
    let secs = ms.div_euclid(1000);
    let nanos = (ms.rem_euclid(1000) * 1_000_000) as u32;
    DateTime::from_timestamp(secs, nanos)
        .map(|dt| {
            let d = dt.with_timezone(&Local).date_naive();
            format!("{:04}-{:02}-{:02}", d.year(), d.month(), d.day())
        })
        .unwrap_or_default()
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
    if texts.iter().all(|t| folio_properties::yaml::looks_like_iso_date(t.trim())) {
        return PropertyType::Date;
    }
    if texts.iter().all(|t| parse_finite_number(t).is_some()) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn row(path: &str, kind: FileKind) -> DocumentRow {
        DocumentRow {
            path: path.to_owned(),
            title: title_from_rel_path(path),
            kind,
            folder: folder_from_rel_path(path),
            modified_ms: 0,
            tags: Vec::new(),
            backlinks: 0,
            properties: BTreeMap::new(),
        }
    }

    #[test]
    fn legacy_base_json_defaults_to_auto_and_omits_mode_when_serialized() {
        let legacy = r#"{"version":1,"source":{"folder":"papers","include_subfolders":true},"views":[{"id":"table","name":"默认视图"}]}"#;
        let doc = BaseDocument::from_json(legacy).unwrap();
        assert_eq!(doc.source.mode, BaseSourceMode::Auto);
        assert!(doc.source.files.is_empty());
        let json = doc.to_json().unwrap();
        assert!(!json.contains("\"mode\""));
        assert!(!json.contains("\"files\""));
    }

    #[test]
    fn manual_source_matches_only_tracked_files_dedupes_and_skips_bases() {
        let mut doc = BaseDocument::default_manual([
            "./papers\\a.pdf",
            "papers/a.pdf",
            "drafts/main.tex",
            "tracking.base",
        ]);
        assert_eq!(doc.source.mode, BaseSourceMode::Manual);
        assert_eq!(doc.source.files, vec!["papers/a.pdf", "drafts/main.tex"]);

        let rows = vec![
            row("papers/a.pdf", FileKind::Pdf),
            row("papers/b.pdf", FileKind::Pdf),
            row("drafts/main.tex", FileKind::Text),
        ];
        assert!(row_matches_source(&rows[0], &doc.source));
        assert!(!row_matches_source(&rows[1], &doc.source));
        assert!(row_matches_source(&rows[2], &doc.source));

        assert_eq!(doc.source.add_files(["papers/b.pdf", "papers/a.pdf"]), 1);
        assert!(row_matches_source(&rows[1], &doc.source));
        assert_eq!(doc.source.remove_files(["drafts\\main.tex"]), 1);
        assert!(!row_matches_source(&rows[2], &doc.source));

        let roundtrip = BaseDocument::from_json(&doc.to_json().unwrap()).unwrap();
        assert_eq!(roundtrip.source.mode, BaseSourceMode::Manual);
        assert_eq!(roundtrip.source.files, vec!["papers/a.pdf", "papers/b.pdf"]);
    }

    #[test]
    fn relocate_paths_updates_manual_files_and_auto_folder() {
        let mut manual = BaseDocument::default_manual([
            "papers/sub/a.pdf",
            "drafts/main.tex",
        ]);
        assert!(manual.relocate_paths(&[("papers".into(), "archive/2026".into())], true));
        assert_eq!(
            manual.source.files,
            vec!["archive/2026/sub/a.pdf", "drafts/main.tex"]
        );
        assert!(manual.relocate_paths(
            &[("drafts/main.tex".into(), "drafts/final.tex".into())],
            false
        ));
        assert_eq!(
            manual.source.files,
            vec!["archive/2026/sub/a.pdf", "drafts/final.tex"]
        );
        assert!(!manual.relocate_paths(&[("other.md".into(), "x.md".into())], false));

        let mut auto = BaseDocument::default_for_folder(Some("papers/sub"));
        assert!(auto.relocate_paths(&[("papers".into(), "lit".into())], true));
        assert_eq!(auto.source.folder.as_deref(), Some("lit/sub"));
    }

    #[test]
    fn missing_files_reports_and_prunes_deleted_entries() {
        let mut doc = BaseDocument::default_manual(["a.md", "gone.pdf", "b.tex"]);
        let rows = vec![row("a.md", FileKind::Markdown), row("b.tex", FileKind::Text)];
        assert_eq!(doc.source.missing_files(&rows), vec!["gone.pdf".to_owned()]);
        assert_eq!(doc.source.prune_missing_files(&rows), 1);
        assert_eq!(doc.source.files, vec!["a.md", "b.tex"]);
    }
}
