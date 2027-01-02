//! Core data model for Folio document databases (`.base` views and document properties).

use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use folio_properties::{
    CellValue, PropertySchema, PropertyType, SelectOption, coerce_cell_for_type, format_number,
    parse_finite_number,
};

mod source;
pub use source::{BaseSource, BaseSourceMode, PreparedSource};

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

/// Host-independent document kind tag projected into database rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DocumentKind {
    Text,
    Markdown,
    Canvas,
    Base,
    Pdf,
    Html,
    Drawio,
    Image,
}

impl DocumentKind {
    pub fn key(self) -> &'static str {
        file_kind_key(self)
    }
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

    pub fn default_width_for_type(ty: PropertyType) -> f32 {
        match ty {
            PropertyType::Bool => 72.0,
            PropertyType::Number => 96.0,
            PropertyType::Date => 124.0,
            PropertyType::Select => 124.0,
            PropertyType::MultiSelect => 170.0,
            PropertyType::Url => 190.0,
            PropertyType::Text => 160.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ViewKind {
    Table,
    Board,
}

impl ViewKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Table => "table",
            Self::Board => "board",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TableConfig {
    #[serde(default)]
    pub columns: Vec<ColumnConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_by: Option<ColumnKey>,
    #[serde(default)]
    pub row_height: RowHeight,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collapsed_groups: Vec<String>,
}

impl Default for TableConfig {
    fn default() -> Self {
        Self {
            columns: BaseView::default_columns(),
            group_by: None,
            row_height: RowHeight::default(),
            collapsed_groups: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoardConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_by: Option<ColumnKey>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub card_fields: Vec<ColumnKey>,
    #[serde(default = "default_true")]
    pub show_unset_lane: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub collapsed_lanes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_lanes: Vec<String>,
}

pub const UNSET_GROUP_KEY: &str = "__unset__";

impl BoardConfig {
    /// Keep legacy lane keys except where a literal option would alias the unset lane.
    pub fn option_key(value: &str) -> String {
        if value == UNSET_GROUP_KEY || value.starts_with("__value__:") {
            format!("__value__:{value}")
        } else {
            value.to_owned()
        }
    }
}

impl Default for BoardConfig {
    fn default() -> Self {
        Self {
            group_by: None,
            card_fields: Vec::new(),
            show_unset_lane: true,
            collapsed_lanes: Vec::new(),
            hidden_lanes: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ViewLayout {
    Table(TableConfig),
    Board(BoardConfig),
    /// Preserves forward-compatible unknown view kinds verbatim so saving `.base`
    /// never silently overwrites configs written by newer versions of Folio.
    Unknown {
        kind: String,
        raw: serde_json::Map<String, serde_json::Value>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct BaseView {
    pub id: String,
    pub name: String,
    pub filters: FilterGroup,
    pub sorts: Vec<SortRule>,
    pub layout: ViewLayout,
}

impl Serialize for BaseView {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::Error as _;
        use serde_json::Value;

        let mut map = match &self.layout {
            ViewLayout::Unknown { kind, raw } => {
                let mut m = raw.clone();
                m.insert("id".to_owned(), Value::String(self.id.clone()));
                m.insert("name".to_owned(), Value::String(self.name.clone()));
                m.insert("kind".to_owned(), Value::String(kind.clone()));
                return m.serialize(serializer);
            }
            _ => serde_json::Map::new(),
        };

        map.insert("id".to_owned(), Value::String(self.id.clone()));
        map.insert("name".to_owned(), Value::String(self.name.clone()));

        match &self.layout {
            ViewLayout::Table(cfg) => {
                map.insert(
                    "columns".to_owned(),
                    serde_json::to_value(&cfg.columns).map_err(S::Error::custom)?,
                );
                map.insert(
                    "filters".to_owned(),
                    serde_json::to_value(&self.filters).map_err(S::Error::custom)?,
                );
                map.insert(
                    "sorts".to_owned(),
                    serde_json::to_value(&self.sorts).map_err(S::Error::custom)?,
                );
                if let Some(group_by) = &cfg.group_by {
                    map.insert(
                        "group_by".to_owned(),
                        serde_json::to_value(group_by).map_err(S::Error::custom)?,
                    );
                }
                map.insert(
                    "row_height".to_owned(),
                    serde_json::to_value(cfg.row_height).map_err(S::Error::custom)?,
                );
                if !cfg.collapsed_groups.is_empty() {
                    map.insert(
                        "collapsed_groups".to_owned(),
                        serde_json::to_value(&cfg.collapsed_groups).map_err(S::Error::custom)?,
                    );
                }
            }
            ViewLayout::Board(cfg) => {
                map.insert("kind".to_owned(), Value::String("board".to_owned()));
                map.insert(
                    "filters".to_owned(),
                    serde_json::to_value(&self.filters).map_err(S::Error::custom)?,
                );
                map.insert(
                    "sorts".to_owned(),
                    serde_json::to_value(&self.sorts).map_err(S::Error::custom)?,
                );
                if let Some(group_by) = &cfg.group_by {
                    map.insert(
                        "group_by".to_owned(),
                        serde_json::to_value(group_by).map_err(S::Error::custom)?,
                    );
                }
                if !cfg.card_fields.is_empty() {
                    map.insert(
                        "card_fields".to_owned(),
                        serde_json::to_value(&cfg.card_fields).map_err(S::Error::custom)?,
                    );
                }
                if !cfg.show_unset_lane {
                    map.insert("show_unset_lane".to_owned(), Value::Bool(false));
                }
                if !cfg.collapsed_lanes.is_empty() {
                    map.insert(
                        "collapsed_lanes".to_owned(),
                        serde_json::to_value(&cfg.collapsed_lanes).map_err(S::Error::custom)?,
                    );
                }
                if !cfg.hidden_lanes.is_empty() {
                    map.insert(
                        "hidden_lanes".to_owned(),
                        serde_json::to_value(&cfg.hidden_lanes).map_err(S::Error::custom)?,
                    );
                }
            }
            ViewLayout::Unknown { .. } => unreachable!(),
        }

        map.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for BaseView {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error as _;
        use serde_json::Value;

        let map = serde_json::Map::<String, Value>::deserialize(deserializer)?;
        let id = match map.get("id") {
            Some(v) => String::deserialize(v).map_err(D::Error::custom)?,
            None => return Err(D::Error::missing_field("id")),
        };
        let name = match map.get("name") {
            Some(v) => String::deserialize(v).map_err(D::Error::custom)?,
            None => return Err(D::Error::missing_field("name")),
        };
        // A future layout owns the shape of its filters and sorts as well.
        if let Some(Value::String(kind)) = map.get("kind")
            && !matches!(kind.as_str(), "table" | "board")
        {
            return Ok(Self {
                id, name, filters: FilterGroup::default(), sorts: Vec::new(),
                layout: ViewLayout::Unknown { kind: kind.clone(), raw: map },
            });
        }
        let filters = match map.get("filters") {
            Some(v) => FilterGroup::deserialize(v).map_err(D::Error::custom)?,
            None => FilterGroup::default(),
        };
        let sorts = match map.get("sorts") {
            Some(v) => Vec::<SortRule>::deserialize(v).map_err(D::Error::custom)?,
            None => Vec::new(),
        };

        let kind = match map.get("kind") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.as_str()),
            Some(_) => return Err(D::Error::custom("view field `kind` must be a string")),
        };

        let layout = match kind {
            None | Some("table") => {
                let columns = match map.get("columns") {
                    Some(v) => Vec::<ColumnConfig>::deserialize(v).map_err(D::Error::custom)?,
                    None => Vec::new(),
                };
                let group_by = match map.get("group_by") {
                    Some(v) if !v.is_null() => {
                        Some(ColumnKey::deserialize(v).map_err(D::Error::custom)?)
                    }
                    _ => None,
                };
                let row_height = match map.get("row_height") {
                    Some(v) => RowHeight::deserialize(v).map_err(D::Error::custom)?,
                    None => RowHeight::default(),
                };
                let collapsed_groups = match map.get("collapsed_groups") {
                    Some(v) => Vec::<String>::deserialize(v).map_err(D::Error::custom)?,
                    None => Vec::new(),
                };
                ViewLayout::Table(TableConfig {
                    columns,
                    group_by,
                    row_height,
                    collapsed_groups,
                })
            }
            Some("board") => {
                let group_by = match map.get("group_by") {
                    Some(v) if !v.is_null() => {
                        Some(ColumnKey::deserialize(v).map_err(D::Error::custom)?)
                    }
                    _ => None,
                };
                let card_fields = match map.get("card_fields") {
                    Some(v) => Vec::<ColumnKey>::deserialize(v).map_err(D::Error::custom)?,
                    None => Vec::new(),
                };
                let show_unset_lane = match map.get("show_unset_lane") {
                    Some(v) => bool::deserialize(v).map_err(D::Error::custom)?,
                    None => true,
                };
                let collapsed_lanes = match map.get("collapsed_lanes") {
                    Some(v) => Vec::<String>::deserialize(v).map_err(D::Error::custom)?,
                    None => Vec::new(),
                };
                let hidden_lanes = match map.get("hidden_lanes") {
                    Some(v) => Vec::<String>::deserialize(v).map_err(D::Error::custom)?,
                    None => Vec::new(),
                };
                ViewLayout::Board(BoardConfig {
                    group_by,
                    card_fields,
                    show_unset_lane,
                    collapsed_lanes,
                    hidden_lanes,
                })
            }
            Some(_) => unreachable!("unknown layouts are preserved before parsing filters"),
        };

        Ok(Self {
            id,
            name,
            filters,
            sorts,
            layout,
        })
    }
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
            filters: FilterGroup::default(),
            sorts: vec![SortRule {
                column: ColumnKey::BuiltIn(BuiltInColumn::Modified),
                descending: true,
            }],
            layout: ViewLayout::Table(TableConfig::default()),
        }
    }

    pub fn new_board(
        id: impl Into<String>,
        name: impl Into<String>,
        group_by: Option<ColumnKey>,
        card_fields: Vec<ColumnKey>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            filters: FilterGroup::default(),
            sorts: vec![SortRule {
                column: ColumnKey::BuiltIn(BuiltInColumn::Modified),
                descending: true,
            }],
            layout: ViewLayout::Board(BoardConfig {
                group_by,
                card_fields,
                show_unset_lane: true,
                collapsed_lanes: Vec::new(),
                hidden_lanes: Vec::new(),
            }),
        }
    }

    pub fn kind(&self) -> Option<ViewKind> {
        match &self.layout {
            ViewLayout::Table(_) => Some(ViewKind::Table),
            ViewLayout::Board(_) => Some(ViewKind::Board),
            ViewLayout::Unknown { .. } => None,
        }
    }

    pub fn kind_str(&self) -> &str {
        match &self.layout {
            ViewLayout::Table(_) => "table",
            ViewLayout::Board(_) => "board",
            ViewLayout::Unknown { kind, .. } => kind.as_str(),
        }
    }

    pub fn is_table(&self) -> bool {
        matches!(self.layout, ViewLayout::Table(_))
    }

    pub fn is_board(&self) -> bool {
        matches!(self.layout, ViewLayout::Board(_))
    }

    pub fn is_unknown(&self) -> bool {
        matches!(self.layout, ViewLayout::Unknown { .. })
    }

    pub fn table_config(&self) -> Option<&TableConfig> {
        match &self.layout {
            ViewLayout::Table(cfg) => Some(cfg),
            _ => None,
        }
    }

    pub fn table_config_mut(&mut self) -> Option<&mut TableConfig> {
        match &mut self.layout {
            ViewLayout::Table(cfg) => Some(cfg),
            _ => None,
        }
    }

    pub fn board_config(&self) -> Option<&BoardConfig> {
        match &self.layout {
            ViewLayout::Board(cfg) => Some(cfg),
            _ => None,
        }
    }

    pub fn board_config_mut(&mut self) -> Option<&mut BoardConfig> {
        match &mut self.layout {
            ViewLayout::Board(cfg) => Some(cfg),
            _ => None,
        }
    }

    pub fn group_by(&self) -> Option<&ColumnKey> {
        match &self.layout {
            ViewLayout::Table(cfg) => cfg.group_by.as_ref(),
            ViewLayout::Board(cfg) => cfg.group_by.as_ref(),
            ViewLayout::Unknown { .. } => None,
        }
    }

    /// Ensure table views contain column configs for every schema in `properties`.
    /// Non-table views (Board, Unknown) are left untouched.
    pub fn sync_table_columns(&mut self, properties: &[PropertySchema]) {
        let Some(table) = self.table_config_mut() else {
            return;
        };
        for schema in properties {
            let col_key = ColumnKey::Property(schema.key.clone());
            if !table.columns.iter().any(|c| c.key == col_key) {
                table.columns.push(ColumnConfig::new(
                    col_key,
                    ColumnConfig::default_width_for_type(schema.ty),
                ));
            }
        }
    }

    /// Returns whether this view references `col` in its layout, filters, or sorts.
    pub fn references_column(&self, col: &ColumnKey) -> bool {
        let in_layout = match &self.layout {
            ViewLayout::Table(cfg) => {
                cfg.columns.iter().any(|c| c.key == *col) || cfg.group_by.as_ref() == Some(col)
            }
            ViewLayout::Board(cfg) => {
                cfg.group_by.as_ref() == Some(col) || cfg.card_fields.iter().any(|f| f == col)
            }
            ViewLayout::Unknown { .. } => false,
        };
        in_layout
            || self.filters.conditions.iter().any(|f| f.column == *col)
            || self.sorts.iter().any(|s| s.column == *col)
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

    pub fn from_json(raw: &str) -> Result<Self, String> {
        let mut doc: Self = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        doc.source.normalize_files();
        if doc.views.is_empty() {
            doc.views.push(BaseView::new_table("table", "表格"));
        }
        doc.validate_view_ids()?;
        for view in &mut doc.views {
            if view.is_unknown() {
                continue;
            }
            view.sorts
                .retain(|s| s.column != ColumnKey::BuiltIn(BuiltInColumn::Backlinks));
            view.filters
                .conditions
                .retain(|f| f.column != ColumnKey::BuiltIn(BuiltInColumn::Backlinks));
            match &mut view.layout {
                ViewLayout::Table(cfg) => {
                    cfg.columns
                        .retain(|c| c.key != ColumnKey::BuiltIn(BuiltInColumn::Backlinks));
                    if cfg.group_by == Some(ColumnKey::BuiltIn(BuiltInColumn::Backlinks)) {
                        cfg.group_by = None;
                    }
                }
                ViewLayout::Board(cfg) => {
                    cfg.card_fields
                        .retain(|c| *c != ColumnKey::BuiltIn(BuiltInColumn::Backlinks));
                    if cfg.group_by == Some(ColumnKey::BuiltIn(BuiltInColumn::Backlinks)) {
                        cfg.group_by = None;
                    }
                }
                ViewLayout::Unknown { .. } => {}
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

    pub fn validate_view_ids(&self) -> Result<(), String> {
        let mut ids = std::collections::HashSet::new();
        for view in &self.views {
            if view.id.trim().is_empty() || !ids.insert(&view.id) {
                return Err(format!("视图 ID 不能为空或重复：{}", view.id));
            }
        }
        Ok(())
    }

    pub fn rename_select_option(&mut self, key: &str, old: &str, new: &str) -> bool {
        let Some(schema) = self.property_schema_mut(key) else { return false };
        if schema.ty != PropertyType::Select || old == new || new.trim().is_empty()
            || schema.options.iter().any(|o| o.value != old && o.value.eq_ignore_ascii_case(new))
        {
            return false;
        }
        let Some(option) = schema.options.iter_mut().find(|o| o.value == old) else {
            return false;
        };
        option.value = new.to_owned();
        let column = ColumnKey::Property(key.to_owned());
        for view in &mut self.views {
            if view.is_unknown() {
                continue;
            }
            for filter in &mut view.filters.conditions {
                if filter.column == column && matches!(filter.op, FilterOp::Is | FilterOp::IsNot)
                    && let FilterValue::Text(value) = &mut filter.value
                    && value == old
                {
                    *value = new.to_owned();
                }
            }
            if view.group_by() != Some(&column) {
                continue;
            }
            let migrate = |list: &mut Vec<String>, old: &str, new: &str| {
                if list.iter().any(|v| v == old) {
                    list.retain(|v| v != old && v != new);
                    list.push(new.to_owned());
                }
            };
            match &mut view.layout {
                ViewLayout::Table(cfg) => migrate(&mut cfg.collapsed_groups, old, new),
                ViewLayout::Board(cfg) => {
                    let old = BoardConfig::option_key(old);
                    let new = BoardConfig::option_key(new);
                    migrate(&mut cfg.hidden_lanes, &old, &new);
                    migrate(&mut cfg.collapsed_lanes, &old, &new);
                }
                ViewLayout::Unknown { .. } => unreachable!(),
            }
        }
        true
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

    pub fn view(&self, id: &str) -> Option<&BaseView> {
        self.views.iter().find(|v| v.id == id)
    }

    pub fn view_mut(&mut self, id: &str) -> Option<&mut BaseView> {
        self.views.iter_mut().find(|v| v.id == id)
    }

    pub fn next_view_id(&self, prefix: &str) -> String {
        if !self.views.iter().any(|v| v.id == prefix) {
            return prefix.to_owned();
        }
        let mut idx = 2usize;
        loop {
            let candidate = format!("{prefix}-{idx}");
            if !self.views.iter().any(|v| v.id == candidate) {
                return candidate;
            }
            idx += 1;
        }
    }

    /// Pick the best existing `Select` property for a new Board view (preferring status-like fields).
    pub fn default_board_group_column(&self) -> Option<ColumnKey> {
        let is_status_like = |schema: &PropertySchema| {
            let key_lower = schema.key.to_ascii_lowercase();
            let label_lower = schema
                .label
                .as_deref()
                .unwrap_or("")
                .to_ascii_lowercase();
            matches!(
                key_lower.as_str(),
                "status" | "state" | "stage" | "progress" | "状态" | "进度" | "阶段"
            ) || matches!(
                label_lower.as_str(),
                "status" | "state" | "stage" | "progress" | "状态" | "进度" | "阶段"
            )
        };
        let preferred = self
            .properties
            .iter()
            .find(|s| s.ty == PropertyType::Select && is_status_like(s))
            .or_else(|| {
                self.properties
                    .iter()
                    .find(|s| s.ty == PropertyType::Select)
            });
        preferred.map(|s| ColumnKey::Property(s.key.clone()))
    }

    /// Ensure a default `Select` status property exists for Board cold-start, without
    /// clobbering any existing non-Select property of the same key.
    pub fn ensure_default_status_schema(
        &mut self,
        default_options: &[(&str, u8)],
    ) -> PropertySchema {
        if let Some(existing) = self
            .properties
            .iter()
            .find(|s| s.ty == PropertyType::Select)
            .cloned()
        {
            return existing;
        }
        let mut key = "status".to_owned();
        let mut suffix = 2usize;
        while self.properties.iter().any(|s| s.key == key) {
            key = format!("status_{suffix}");
            suffix += 1;
        }
        let schema = PropertySchema {
            key,
            label: None,
            ty: PropertyType::Select,
            options: default_options
                .iter()
                .map(|(value, color)| SelectOption {
                    value: (*value).to_owned(),
                    color: *color,
                })
                .collect(),
        };
        self.properties.push(schema.clone());
        schema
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

    /// Discover and merge property schemas and select options from rows within `self.source`
    /// without mutating per-view layout configurations.
    pub fn discover_properties(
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
        let source = PreparedSource::new(&self.source);
        for row in rows.iter().filter(|row| source.matches(row)) {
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
                let ty = infer_property_type(key, &vals);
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
    }

    /// Populate missing property columns on table views from `self.properties`.
    pub fn sync_table_columns(&mut self) {
        let properties = &self.properties;
        for view in &mut self.views {
            view.sync_table_columns(properties);
        }
    }

    /// Infer property schemas and select options from scanned rows within `self.source`,
    /// preserving any explicitly declared schemas and adding newly discovered columns to table views.
    pub fn sync_discovered_properties(&mut self, rows: &[DocumentRow]) {
        self.sync_discovered_properties_with_project(rows, &[]);
    }

    pub fn sync_discovered_properties_with_project(
        &mut self,
        rows: &[DocumentRow],
        project_schemas: &[PropertySchema],
    ) {
        self.discover_properties(rows, project_schemas);
        self.sync_table_columns();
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
        if self.views.iter().any(|v| v.references_column(&col_key)) {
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
    pub kind: DocumentKind,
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

#[cfg(test)]
fn row_matches_source(row: &DocumentRow, source: &BaseSource) -> bool {
    PreparedSource::new(source).matches(row)
}

pub fn file_kind_key(kind: DocumentKind) -> &'static str {
    match kind {
        DocumentKind::Markdown => "md",
        DocumentKind::Pdf => "pdf",
        DocumentKind::Canvas => "canvas",
        DocumentKind::Drawio => "drawio",
        DocumentKind::Html => "html",
        DocumentKind::Image => "image",
        DocumentKind::Text => "text",
        DocumentKind::Base => "base",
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

pub fn row_kind_display(kind: DocumentKind, path: &str) -> String {
    if kind == DocumentKind::Text {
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
pub struct LocalDateCache {
    /// Maps `utc_day` -> `Some(offset_secs)` when the entire UTC day shares one local offset,
    /// or `None` on a DST transition day (falling back to exact `chrono::Local`).
    utc_day_offsets: HashMap<i64, Option<i64>>,
}

impl LocalDateCache {
    const UNIX_EPOCH_CE_DAYS: i32 = 719_163;

    pub fn local_day_index(&mut self, ms: i64) -> Option<i32> {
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

    pub fn local_naive_date(&mut self, ms: i64) -> Option<chrono::NaiveDate> {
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
    if texts
        .iter()
        .all(|t| folio_properties::yaml::looks_like_iso_date(t.trim()))
    {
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

    fn row(path: &str, kind: DocumentKind) -> DocumentRow {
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
            row("papers/a.pdf", DocumentKind::Pdf),
            row("papers/b.pdf", DocumentKind::Pdf),
            row("drafts/main.tex", DocumentKind::Text),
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
        let mut manual = BaseDocument::default_manual(["papers/sub/a.pdf", "drafts/main.tex"]);
        assert!(
            manual
                .source
                .relocate_paths(&[("papers".into(), "archive/2026".into())], true)
        );
        assert_eq!(
            manual.source.files,
            vec!["archive/2026/sub/a.pdf", "drafts/main.tex"]
        );
        assert!(manual.source.relocate_paths(
            &[("drafts/main.tex".into(), "drafts/final.tex".into())],
            false
        ));
        assert_eq!(
            manual.source.files,
            vec!["archive/2026/sub/a.pdf", "drafts/final.tex"]
        );
        assert!(
            !manual
                .source
                .relocate_paths(&[("other.md".into(), "x.md".into())], false)
        );

        let mut auto = BaseDocument::default_for_folder(Some("papers/sub"));
        assert!(
            auto.source
                .relocate_paths(&[("papers".into(), "lit".into())], true)
        );
        assert_eq!(auto.source.folder.as_deref(), Some("lit/sub"));
    }

    #[test]
    fn relocation_preserves_view_extensions_and_replays_without_changes() {
        let raw = r#"{"source":{"mode":"manual","files":["a//./b.md","new/b.md","c.md"],"extra":42},"views":[],"future":true}"#;
        let original = BaseDocument::from_json(raw).unwrap().source;
        let mut source = original.clone();
        let moves = [("a".into(), "new".into())];
        assert!(source.relocate_paths(&moves, true));
        assert_eq!(source.files, ["new/b.md", "c.md"]);
        assert_eq!(source.membership_delta(&original), (0, 1));
        let json = source.patch_json(raw, &original).unwrap();
        let saved: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(saved["future"], true);
        assert_eq!(saved["source"]["extra"], 42);
        assert_eq!(saved["views"], serde_json::json!([]));
        let mut replay = BaseDocument::from_json(&json).unwrap().source;
        assert_eq!(replay, source);
        assert!(!replay.relocate_paths(&moves, true));
        assert_eq!(replay.membership_delta(&source), (0, 0));
    }

    #[test]
    fn tracking_rejects_outside_paths_and_removes_files_renamed_to_bases() {
        let mut source = BaseDocument::default_manual([
            "../a.md",
            "/a.md",
            "C:/a.md",
            "sub/../a.md",
            "keep.md",
            "note.md",
        ])
        .source;
        assert_eq!(source.files, ["keep.md", "note.md"]);
        assert!(
            source
                .relocate_paths(&[("note.md".into(), "note.base".into())], false)
        );
        assert_eq!(source.files, ["keep.md"]);
    }

    #[test]
    fn missing_files_reports_and_prunes_deleted_entries() {
        let mut doc = BaseDocument::default_manual(["a.md", "gone.pdf", "b.tex"]);
        let rows = vec![
            row("a.md", DocumentKind::Markdown),
            row("b.tex", DocumentKind::Text),
        ];
        let missing = doc.source.missing_files(&rows);
        assert_eq!(missing, vec!["gone.pdf".to_owned()]);
        assert_eq!(doc.source.remove_files(missing), 1);
        assert_eq!(doc.source.files, vec!["a.md", "b.tex"]);
    }

    #[test]
    fn discover_properties_does_not_mutate_view_columns() {
        let mut doc = BaseDocument::default();
        let initial_cols = doc.active_view().table_config().unwrap().columns.clone();
        let mut r = row("a.md", DocumentKind::Markdown);
        r.properties
            .insert("status".into(), CellValue::Text("Done".into()));

        doc.discover_properties(&[r], &[]);
        assert_eq!(doc.properties.len(), 1);
        assert_eq!(doc.properties[0].key, "status");
        assert_eq!(
            doc.active_view().table_config().unwrap().columns,
            initial_cols
        );

        doc.sync_table_columns();
        assert!(doc
            .active_view()
            .table_config()
            .unwrap()
            .columns
            .iter()
            .any(|c| c.key == ColumnKey::Property("status".into())));
    }

    #[test]
    fn select_rename_updates_related_views_once_and_preserves_other_columns() {
        let mut doc = BaseDocument::default_for_folder(None);
        doc.ensure_default_status_schema(&[("A", 1), ("B", 2)]);
        let status = ColumnKey::Property("status".into());
        let table = doc.active_view_mut().table_config_mut().unwrap();
        table.group_by = Some(status.clone());
        table.collapsed_groups.push("A".into());
        let mut board = BaseView::new_board("b", "Board", Some(status), vec![]);
        board.board_config_mut().unwrap().hidden_lanes.push("A".into());
        let mut other = BaseView::new_board("c", "Other", Some(ColumnKey::Property("other".into())), vec![]);
        other.board_config_mut().unwrap().collapsed_lanes.push("A".into());
        doc.views.extend([board, other]);
        assert!(!doc.rename_select_option("status", "A", "b"));
        assert!(doc.rename_select_option("status", "A", "C"));
        assert!(!doc.rename_select_option("status", "A", "C"));
        let saved = BaseDocument::from_json(&doc.to_json().unwrap()).unwrap();
        assert_eq!(saved.views[0].table_config().unwrap().collapsed_groups, ["C"]);
        assert_eq!(saved.views[1].board_config().unwrap().hidden_lanes, ["C"]);
        assert_eq!(saved.views[2].board_config().unwrap().collapsed_lanes, ["A"]);
    }

    #[test]
    fn ambiguous_view_ids_are_rejected_before_editing() {
        let mut doc = BaseDocument::default_for_folder(None);
        doc.views.push(BaseView::new_board("table", "Board", None, vec![]));
        assert!(BaseDocument::from_json(&doc.to_json().unwrap()).is_err());
    }

    #[test]
    fn board_view_roundtrips_and_unknown_view_is_preserved_verbatim() {
        let raw = r#"{
            "version": 1,
            "views": [
                { "id": "t1", "name": "表格", "columns": [{"key": "$title", "width": 240}] },
                {
                    "id": "b1",
                    "name": "看板",
                    "kind": "board",
                    "group_by": "status",
                    "card_fields": ["$tags", "priority"],
                    "show_unset_lane": false,
                    "collapsed_lanes": ["已完成"],
                    "hidden_lanes": ["已归档"]
                },
                {
                    "id": "g1",
                    "name": "画廊",
                    "kind": "gallery",
                    "filters": {"conditions": "future syntax"},
                    "sorts": {"future": true},
                    "cover_property": "thumbnail",
                    "card_size": "large"
                }
            ],
            "active_view_id": "b1"
        }"#;
        let mut doc = BaseDocument::from_json(raw).unwrap();
        assert!(doc.views[0].is_table());
        assert!(doc.views[1].is_board());
        assert!(doc.views[2].is_unknown());
        assert_eq!(doc.views[2].kind_str(), "gallery");

        let board_cfg = doc.views[1].board_config().unwrap();
        assert_eq!(board_cfg.group_by, Some(ColumnKey::Property("status".into())));
        assert_eq!(
            board_cfg.card_fields,
            vec![
                ColumnKey::BuiltIn(BuiltInColumn::Tags),
                ColumnKey::Property("priority".into()),
            ]
        );
        assert!(!board_cfg.show_unset_lane);
        assert_eq!(board_cfg.collapsed_lanes, vec!["已完成"]);
        assert_eq!(board_cfg.hidden_lanes, vec!["已归档"]);
        assert!(doc.views[1].references_column(&ColumnKey::Property("priority".into())));
        assert!(doc.views[1].references_column(&ColumnKey::Property("status".into())));

        // Syncing table columns must not alter board or unknown views.
        doc.properties
            .push(PropertySchema::new("extra", PropertyType::Text));
        doc.sync_table_columns();
        assert!(doc.views[0]
            .table_config()
            .unwrap()
            .columns
            .iter()
            .any(|c| c.key == ColumnKey::Property("extra".into())));
        assert!(!doc.views[1]
            .board_config()
            .unwrap()
            .card_fields
            .contains(&ColumnKey::Property("extra".into())));

        let saved = doc.to_json().unwrap();
        let reparsed_val: serde_json::Value = serde_json::from_str(&saved).unwrap();
        // Legacy table omits `kind`.
        assert!(reparsed_val["views"][0].get("kind").is_none());
        assert_eq!(reparsed_val["views"][1]["kind"], "board");
        assert_eq!(reparsed_val["views"][2]["kind"], "gallery");
        assert_eq!(reparsed_val["views"][2]["cover_property"], "thumbnail");
        assert_eq!(reparsed_val["views"][2]["card_size"], "large");

        let roundtrip = BaseDocument::from_json(&saved).unwrap();
        assert_eq!(roundtrip.views, doc.views);
    }

    #[test]
    fn default_board_group_and_cold_start_status_schema() {
        let mut doc = BaseDocument::default();
        assert_eq!(doc.default_board_group_column(), None);

        // Non-select "status" must not be clobbered.
        doc.properties
            .push(PropertySchema::new("status", PropertyType::Text));
        let created = doc.ensure_default_status_schema(&[("未开始", 0), ("进行中", 1), ("已完成", 2)]);
        assert_eq!(created.key, "status_2");
        assert_eq!(created.ty, PropertyType::Select);
        assert_eq!(created.options.len(), 3);
        assert_eq!(
            doc.default_board_group_column(),
            Some(ColumnKey::Property("status_2".into()))
        );
    }
}
