//! Pure in-memory query and view projection engine for Folio document databases.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

use chrono::{Duration, Local, NaiveDate};
use folio_properties::{CellValue, FrontMatterValue, PropertyType, format_number};

use crate::model::{
    BaseDocument, BaseView, BuiltInColumn, ColumnKey, ColumnStat, DocumentKind, DocumentRow,
    FilterCondition, FilterGroup, FilterLogic, FilterOp, LocalDateCache, PreparedSource, SortRule,
    file_ext_badge, file_kind_key,
};

pub use crate::model::UNSET_GROUP_KEY;

/// Typed group identity separating ungrouped/unset states from literal user values.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GroupKey {
    All,
    Unset,
    Value(String),
}

impl GroupKey {
    pub fn board_key(&self) -> String {
        match self {
            Self::Value(value) => crate::model::BoardConfig::option_key(value),
            _ => self.as_protocol_str().to_owned(),
        }
    }

    pub fn as_protocol_str(&self) -> &str {
        match self {
            Self::All => "",
            Self::Unset => UNSET_GROUP_KEY,
            Self::Value(v) => v.as_str(),
        }
    }

    pub fn from_protocol_str(raw: &str) -> Self {
        if raw.is_empty() {
            Self::All
        } else if raw == UNSET_GROUP_KEY {
            Self::Unset
        } else {
            Self::Value(raw.to_owned())
        }
    }

    pub fn is_unset(&self) -> bool {
        matches!(self, Self::Unset)
    }
}

pub struct QuickFilterChoices {
    pub values: Vec<(String, String, Option<u8>)>,
    pub has_empty: bool,
    pub other_extensions: Vec<String>,
}

/// Project the choices in the view's source scope, not just the currently
/// visible rows: an active filter must not hide the alternatives to itself.
pub fn quick_filter_choices(
    rows: &[DocumentRow],
    doc: &BaseDocument,
    column: &ColumnKey,
    tag_color: impl Fn(&str) -> u8,
) -> QuickFilterChoices {
    let ty = doc.column_type(column);
    let schema = match column {
        ColumnKey::Property(key) => doc.property_schema(key),
        _ => None,
    };
    let mut seen = BTreeSet::new();
    let mut values = Vec::new();
    let mut has_empty = false;
    let mut extensions = BTreeSet::new();
    let mut insert = |raw: String, label: String, color| {
        if seen.insert(raw.to_lowercase()) {
            values.push((raw, label, color));
        }
    };
    if let Some(schema) = schema {
        for option in &schema.options {
            insert(option.value.clone(), option.value.clone(), Some(option.color));
        }
    }
    let prepared_source = PreparedSource::new(&doc.source);
    for row in rows.iter().filter(|row| prepared_source.matches(row)) {
        match column {
            ColumnKey::BuiltIn(BuiltInColumn::Tags) => {
                has_empty |= row.tags.is_empty();
                for tag in &row.tags {
                    insert(tag.clone(), tag.clone(), Some(tag_color(tag)));
                }
            }
            ColumnKey::BuiltIn(BuiltInColumn::Kind) if row.kind == DocumentKind::Text => {
                insert("others".into(), "OTHERS".into(), None);
                if let Some(extension) = file_ext_badge(&row.path) {
                    extensions.insert(extension);
                }
            }
            ColumnKey::BuiltIn(BuiltInColumn::Kind) => {
                let value = row.cell_value(column, Some(ty)).as_plain_text();
                if value.trim().is_empty() {
                    has_empty = true;
                } else {
                    insert(value.clone(), value.to_uppercase(), None);
                }
            }
            ColumnKey::BuiltIn(BuiltInColumn::Folder) => {
                let folder = row.folder.trim();
                if folder.is_empty() {
                    has_empty = true;
                } else {
                    insert(folder.to_owned(), folder.to_owned(), None);
                }
            }
            _ => match row.cell_value(column, Some(ty)) {
                CellValue::List(items) => {
                    has_empty |= items.is_empty();
                    for value in items {
                        let color = schema.and_then(|schema| schema.option_color(&value));
                        insert(value.clone(), value, color);
                    }
                }
                CellValue::Empty => has_empty = true,
                other => {
                    let value = other.as_plain_text().trim().to_owned();
                    if value.is_empty() {
                        has_empty = true;
                    } else {
                        let color = schema.and_then(|schema| schema.option_color(&value));
                        insert(value.clone(), value, color);
                    }
                }
            },
        }
    }
    if *column == ColumnKey::BuiltIn(BuiltInColumn::Kind)
        && let Some(index) = values.iter().position(|(raw, _, _)| raw == "others")
    {
        let others = values.remove(index);
        values.push(others);
    }
    if *column == ColumnKey::BuiltIn(BuiltInColumn::Folder) {
        values = sort_folders_by_lca(values.into_iter().map(|(raw, _, _)| raw))
            .into_iter()
            .map(|path| (path.clone(), path, None))
            .collect();
    }
    QuickFilterChoices {
        values,
        has_empty,
        other_extensions: extensions.into_iter().collect(),
    }
}

/// Ordered view-agnostic query output before any view-specific grouping or stats projection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MatchedRows {
    pub total_rows: usize,
    pub row_indices: Vec<usize>,
}

impl MatchedRows {
    pub fn filtered_rows(&self) -> usize {
        self.row_indices.len()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowGroup {
    pub group_key: GroupKey,
    pub label: String,
    pub color: Option<u8>,
    pub row_indices: Vec<usize>,
}

impl RowGroup {
    pub fn key(&self) -> &str {
        self.group_key.as_protocol_str()
    }

    pub fn is_unset(&self) -> bool {
        self.group_key.is_unset()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableProjection {
    pub groups: Vec<RowGroup>,
    pub total_rows: usize,
    pub filtered_rows: usize,
    pub stats: BTreeMap<ColumnKey, String>,
}

pub type QueryResult = TableProjection;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoardLane {
    key: String,
    pub group_key: GroupKey,
    pub label: String,
    pub color: Option<u8>,
    pub row_indices: Vec<usize>,
    pub collapsed: bool,
}

impl BoardLane {
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn is_unset(&self) -> bool {
        self.group_key.is_unset()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardProjection {
    pub group_by: Option<ColumnKey>,
    pub lanes: Vec<BoardLane>,
    pub hidden_lanes: Vec<BoardLane>,
    pub total_rows: usize,
    pub filtered_rows: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SelectChange {
    pub path: String,
    pub key: String,
    pub before: CellValue,
    pub value: CellValue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoardMoveError {
    NotBoardView,
    MissingGroupBy,
    UnsupportedGroupColumn,
    NoChange,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MultiFilterMode {
    #[default]
    All,
    Any,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatePreset {
    Today,
    Last7Days,
    Last30Days,
    OlderThan30Days,
    Empty,
}

impl DatePreset {
    pub const ALL: &'static [Self] = &[
        Self::Today,
        Self::Last7Days,
        Self::Last30Days,
        Self::OlderThan30Days,
        Self::Empty,
    ];
}

#[derive(Clone, Debug, PartialEq)]
pub enum ColumnQuickFilter {
    Multi {
        values: BTreeSet<String>,
        include_empty: bool,
        mode: MultiFilterMode,
    },
    OneOf {
        values: BTreeSet<String>,
        include_empty: bool,
    },
    Bool(bool),
    Date(DatePreset),
    NumberRange {
        min: Option<f64>,
        max: Option<f64>,
    },
    Text {
        contains: String,
    },
}

impl ColumnQuickFilter {
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Multi {
                values,
                include_empty,
                ..
            }
            | Self::OneOf {
                values,
                include_empty,
            } => values.is_empty() && !*include_empty,
            Self::Bool(_) | Self::Date(_) => false,
            Self::NumberRange { min, max } => min.is_none() && max.is_none(),
            Self::Text { contains } => contains.trim().is_empty(),
        }
    }
}

/// Filter and sort rows according to `doc.source`, `view.filters`, `view.sorts`,
/// `search`, and `quick_filters`, without performing table-specific grouping or stats.
pub fn query_rows(
    rows: &[DocumentRow],
    doc: &BaseDocument,
    view: &BaseView,
    search: &str,
    quick_filters: &BTreeMap<ColumnKey, ColumnQuickFilter>,
) -> MatchedRows {
    query_rows_on_date(rows, doc, view, search, quick_filters, Local::now().date_naive())
}

pub fn query_rows_on_date(
    rows: &[DocumentRow],
    doc: &BaseDocument,
    view: &BaseView,
    search: &str,
    quick_filters: &BTreeMap<ColumnKey, ColumnQuickFilter>,
    today: NaiveDate,
) -> MatchedRows {
    let prepared_source = PreparedSource::new(&doc.source);
    let source_indices: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| prepared_source.matches(row))
        .map(|(idx, _)| idx)
        .collect();
    let total_rows = source_indices.len();

    let mut date_cache = LocalDateCache::default();
    let search_lower = search.trim().to_lowercase();
    let mut filtered_indices: Vec<usize> = source_indices
        .into_iter()
        .filter(|&idx| {
            let row = &rows[idx];
            if !search_lower.is_empty() && !row_matches_search(row, &search_lower) {
                return false;
            }
            if !row_matches_filters(row, doc, &view.filters) {
                return false;
            }
            quick_filters.iter().all(|(col, qf)| {
                eval_quick_filter_with_today(row, doc, col, qf, today, &mut date_cache)
            })
        })
        .collect();

    if !view.sorts.is_empty() && filtered_indices.len() > 1 {
        let folder_ranks: BTreeMap<String, usize> = if view
            .sorts
            .iter()
            .any(|s| s.column == ColumnKey::BuiltIn(BuiltInColumn::Folder))
        {
            let folders: Vec<String> = filtered_indices
                .iter()
                .map(|&idx| rows[idx].folder.trim().to_owned())
                .filter(|f| !f.is_empty())
                .collect();
            sort_folders_by_lca(folders)
                .into_iter()
                .enumerate()
                .map(|(rank, f)| (f, rank))
                .collect()
        } else {
            BTreeMap::new()
        };
        sort_indices_schwartzian(
            rows,
            &mut filtered_indices,
            doc,
            &view.sorts,
            &folder_ranks,
            &mut date_cache,
        );
    }

    MatchedRows {
        total_rows,
        row_indices: filtered_indices,
    }
}

/// Project ordered [`MatchedRows`] into table groups and column summaries.
pub fn project_table(
    rows: &[DocumentRow],
    doc: &BaseDocument,
    view: &BaseView,
    matched: &MatchedRows,
) -> TableProjection {
    let stats = compute_stats(rows, &matched.row_indices, doc, view);
    let groups = match view.group_by() {
        Some(col) => group_rows_table(rows, &matched.row_indices, doc, col),
        None => vec![RowGroup {
            group_key: GroupKey::All,
            label: String::new(),
            color: None,
            row_indices: matched.row_indices.clone(),
        }],
    };
    TableProjection {
        groups,
        total_rows: matched.total_rows,
        filtered_rows: matched.filtered_rows(),
        stats,
    }
}

/// Project ordered [`MatchedRows`] into Board swimlanes, preserving empty schema lanes
/// as drop targets and splitting hidden lanes cleanly from visible lanes.
pub fn project_board(
    rows: &[DocumentRow],
    doc: &BaseDocument,
    view: &BaseView,
    matched: &MatchedRows,
) -> BoardProjection {
    let Some(cfg) = view.board_config() else {
        return BoardProjection {
            group_by: None,
            lanes: Vec::new(),
            hidden_lanes: Vec::new(),
            total_rows: matched.total_rows,
            filtered_rows: matched.filtered_rows(),
        };
    };
    let Some(col) = cfg.group_by.as_ref() else {
        return BoardProjection {
            group_by: None,
            lanes: Vec::new(),
            hidden_lanes: Vec::new(),
            total_rows: matched.total_rows,
            filtered_rows: matched.filtered_rows(),
        };
    };

    let schema = match col {
        ColumnKey::Property(key) => doc.property_schema(key),
        _ => None,
    };
    let GroupedMembers {
        mut values,
        unset,
    } = collect_group_members(rows, &matched.row_indices, doc, col);

    let mut all_lanes = Vec::new();
    if let Some(schema) = schema {
        for opt in &schema.options {
            let (label, color, row_indices) = values
                .remove(&opt.value)
                .unwrap_or_else(|| (opt.value.clone(), Some(opt.color), Vec::new()));
            let key = GroupKey::Value(opt.value.clone());
            let lane_key = key.board_key();
            let collapsed = cfg.collapsed_lanes.contains(&lane_key);
            all_lanes.push(BoardLane {
                key: lane_key,
                group_key: key,
                label,
                color: color.or(Some(opt.color)),
                row_indices,
                collapsed,
            });
        }
    }
    for (raw, (label, color, row_indices)) in values {
        let key = GroupKey::Value(raw);
        let lane_key = key.board_key();
        let collapsed = cfg.collapsed_lanes.contains(&lane_key);
        all_lanes.push(BoardLane {
            key: lane_key,
            group_key: key,
            label,
            color,
            row_indices,
            collapsed,
        });
    }

    let unset_label = unset
        .as_ref()
        .map(|(l, _)| l.clone())
        .unwrap_or_else(|| match col {
            ColumnKey::BuiltIn(BuiltInColumn::Folder) => "根目录".to_owned(),
            _ => "未设置".to_owned(),
        });
    let unset_rows = unset.map(|(_, indices)| indices).unwrap_or_default();
    let unset_lane = BoardLane {
        key: UNSET_GROUP_KEY.to_owned(),
        group_key: GroupKey::Unset,
        label: unset_label,
        color: None,
        row_indices: unset_rows,
        collapsed: cfg
            .collapsed_lanes
            .iter()
            .any(|c| c == UNSET_GROUP_KEY),
    };

    let mut lanes = Vec::new();
    let mut hidden_lanes = Vec::new();
    for lane in all_lanes {
        if cfg.hidden_lanes.iter().any(|h| h == lane.key()) {
            hidden_lanes.push(lane);
        } else {
            lanes.push(lane);
        }
    }
    if cfg.show_unset_lane && !cfg.hidden_lanes.iter().any(|h| h == UNSET_GROUP_KEY) {
        lanes.push(unset_lane);
    } else {
        hidden_lanes.push(unset_lane);
    }

    BoardProjection {
        group_by: Some(col.clone()),
        lanes,
        hidden_lanes,
        total_rows: matched.total_rows,
        filtered_rows: matched.filtered_rows(),
    }
}

/// Compute the deterministic property mutation for dragging a card across Board lanes.
/// Only `Select` custom properties are writable in v1 to avoid multi-value/filesystem ambiguity.
pub fn plan_board_move(
    row: &DocumentRow,
    doc: &BaseDocument,
    view: &BaseView,
    from: &GroupKey,
    to: &GroupKey,
) -> Result<SelectChange, BoardMoveError> {
    let cfg = view.board_config().ok_or(BoardMoveError::NotBoardView)?;
    let col = cfg.group_by.as_ref().ok_or(BoardMoveError::MissingGroupBy)?;
    let ColumnKey::Property(prop_key) = col else {
        return Err(BoardMoveError::UnsupportedGroupColumn);
    };
    if doc.column_type(col) != PropertyType::Select {
        return Err(BoardMoveError::UnsupportedGroupColumn);
    }
    if from == to {
        return Err(BoardMoveError::NoChange);
    }
    let next_val = match to {
        GroupKey::Value(target) => CellValue::Text(target.clone()),
        GroupKey::Unset => CellValue::Empty,
        GroupKey::All => return Err(BoardMoveError::NoChange),
    };
    let current_val = row.cell_value(col, Some(PropertyType::Select));
    let same_value = match (&current_val, &next_val) {
        (CellValue::Empty, CellValue::Empty) => true,
        (_, CellValue::Text(target)) => current_val.as_plain_text().trim() == target.trim(),
        _ => false,
    };
    if same_value {
        return Err(BoardMoveError::NoChange);
    }
    Ok(SelectChange {
        path: row.path.clone(),
        key: prop_key.clone(),
        before: row.properties.get(prop_key).cloned().unwrap_or_default(),
        value: next_val,
    })
}

/// Returns true when creating a new file in the `Unset` lane would be contradicted by an
/// active `AND` filter requiring the grouping property to be non-empty or a specific value.
pub fn unset_lane_conflicts_with_filter(view: &BaseView) -> bool {
    if view.filters.logic != FilterLogic::And {
        return false;
    }
    let Some(group_col) = view.group_by() else {
        return false;
    };
    view.filters.conditions.iter().any(|cond| {
        &cond.column == group_col
            && matches!(cond.op, FilterOp::Is | FilterOp::IsNotEmpty)
    })
}

/// Convenience helper combining [`query_rows`] and [`project_table`].
pub fn execute_query(
    rows: &[DocumentRow],
    doc: &BaseDocument,
    view: &BaseView,
    search: &str,
    quick_filters: &BTreeMap<ColumnKey, ColumnQuickFilter>,
) -> TableProjection {
    let matched = query_rows(rows, doc, view, search, quick_filters);
    project_table(rows, doc, view, &matched)
}

fn row_matches_search(row: &DocumentRow, needle: &str) -> bool {
    if row.title.to_lowercase().contains(needle)
        || row.path.to_lowercase().contains(needle)
        || row.folder.to_lowercase().contains(needle)
        || row.tags.iter().any(|t| t.to_lowercase().contains(needle))
    {
        return true;
    }
    row.properties
        .values()
        .any(|val| val.as_plain_text().to_lowercase().contains(needle))
}

fn row_matches_filters(row: &DocumentRow, doc: &BaseDocument, filters: &FilterGroup) -> bool {
    if filters.conditions.is_empty() {
        return true;
    }
    match filters.logic {
        FilterLogic::And => filters
            .conditions
            .iter()
            .all(|cond| eval_condition(row, doc, cond)),
        FilterLogic::Or => filters
            .conditions
            .iter()
            .any(|cond| eval_condition(row, doc, cond)),
    }
}

fn eval_quick_filter_with_today(
    row: &DocumentRow,
    doc: &BaseDocument,
    col: &ColumnKey,
    filter: &ColumnQuickFilter,
    today: NaiveDate,
    date_cache: &mut LocalDateCache,
) -> bool {
    if filter.is_empty() {
        return true;
    }
    if let ColumnQuickFilter::Date(preset) = filter
        && matches!(col, ColumnKey::BuiltIn(BuiltInColumn::Modified))
    {
        let parsed = date_cache.local_naive_date(row.modified_ms);
        return match preset {
            DatePreset::Empty => parsed.is_none(),
            DatePreset::Today => parsed.is_some_and(|d| d == today),
            DatePreset::Last7Days => {
                let start = today - Duration::days(6);
                parsed.is_some_and(|d| d >= start && d <= today)
            }
            DatePreset::Last30Days => {
                let start = today - Duration::days(29);
                parsed.is_some_and(|d| d >= start && d <= today)
            }
            DatePreset::OlderThan30Days => {
                let cutoff = today - Duration::days(29);
                parsed.is_some_and(|d| d < cutoff)
            }
        };
    }
    let ty = doc.column_type(col);
    let cell = row.cell_value(col, Some(ty));
    match filter {
        ColumnQuickFilter::Multi {
            values,
            include_empty,
            mode,
        } => {
            let actual: BTreeSet<String> = match &cell {
                CellValue::List(items) => items.iter().map(|s| s.to_lowercase()).collect(),
                CellValue::Empty => BTreeSet::new(),
                other => {
                    let t = other.as_plain_text();
                    if t.is_empty() {
                        BTreeSet::new()
                    } else {
                        [t.to_lowercase()].into_iter().collect()
                    }
                }
            };
            let targets: Vec<String> = values.iter().map(|s| s.to_lowercase()).collect();
            match mode {
                MultiFilterMode::All => {
                    if *include_empty {
                        actual.is_empty() && targets.is_empty()
                    } else {
                        targets.iter().all(|t| actual.contains(t))
                    }
                }
                MultiFilterMode::Any => {
                    (*include_empty && actual.is_empty())
                        || targets.iter().any(|t| actual.contains(t))
                }
            }
        }
        ColumnQuickFilter::OneOf {
            values,
            include_empty,
        } => {
            let actual = cell.as_plain_text().trim().to_owned();
            if actual.is_empty() {
                *include_empty
            } else if matches!(col, ColumnKey::BuiltIn(BuiltInColumn::Kind)) {
                values.iter().any(|v| {
                    if v.eq_ignore_ascii_case("others") {
                        row.kind == DocumentKind::Text
                    } else if v.starts_with('.') {
                        row.kind == DocumentKind::Text
                            && file_ext_badge(&row.path)
                                .is_some_and(|ext| ext.eq_ignore_ascii_case(v))
                    } else {
                        v.eq_ignore_ascii_case(&actual)
                    }
                })
            } else {
                values.iter().any(|v| v.eq_ignore_ascii_case(&actual))
            }
        }
        ColumnQuickFilter::Bool(target) => {
            if *target {
                matches!(cell, CellValue::Bool(true))
            } else {
                matches!(cell, CellValue::Bool(false) | CellValue::Empty)
            }
        }
        ColumnQuickFilter::Date(preset) => {
            let text = cell.as_plain_text();
            let trimmed = text.trim();
            let parsed = trimmed
                .get(..10)
                .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());
            match preset {
                DatePreset::Empty => parsed.is_none(),
                DatePreset::Today => parsed.is_some_and(|d| d == today),
                DatePreset::Last7Days => {
                    let start = today - Duration::days(6);
                    parsed.is_some_and(|d| d >= start && d <= today)
                }
                DatePreset::Last30Days => {
                    let start = today - Duration::days(29);
                    parsed.is_some_and(|d| d >= start && d <= today)
                }
                DatePreset::OlderThan30Days => {
                    let cutoff = today - Duration::days(29);
                    parsed.is_some_and(|d| d < cutoff)
                }
            }
        }
        ColumnQuickFilter::NumberRange { min, max } => {
            let Some(val) = cell.as_number() else {
                return false;
            };
            if let Some(lo) = min
                && val < *lo - 1e-9
            {
                return false;
            }
            if let Some(hi) = max
                && val > *hi + 1e-9
            {
                return false;
            }
            true
        }
        ColumnQuickFilter::Text { contains } => {
            let text = cell.as_plain_text();
            let needle = contains.trim().to_lowercase();
            if needle.is_empty() {
                return true;
            }
            text.to_lowercase().contains(&needle)
        }
    }
}

fn eval_condition(row: &DocumentRow, doc: &BaseDocument, cond: &FilterCondition) -> bool {
    let ty = doc.column_type(&cond.column);
    let cell = row.cell_value(&cond.column, Some(ty));
    match cond.op {
        FilterOp::IsEmpty => cell.is_empty(),
        FilterOp::IsNotEmpty => !cell.is_empty(),
        FilterOp::Is => match ty {
            PropertyType::Bool => {
                let target = cond.value.as_bool().unwrap_or(true);
                matches!(cell, CellValue::Bool(b) if b == target)
            }
            PropertyType::Number => match (cell.as_number(), cond.value.as_number()) {
                (Some(a), Some(b)) => (a - b).abs() < 1e-9,
                _ => false,
            },
            _ => {
                let lhs = cell.as_plain_text();
                let rhs = cond.value.as_text();
                lhs.trim().eq_ignore_ascii_case(rhs.trim())
            }
        },
        FilterOp::IsNot => !eval_condition_is(row, doc, cond),
        FilterOp::Contains => {
            let rhs = cond.value.as_text().trim().to_lowercase();
            if rhs.is_empty() {
                return true;
            }
            cell.as_plain_text().to_lowercase().contains(&rhs)
        }
        FilterOp::NotContains => {
            let rhs = cond.value.as_text().trim().to_lowercase();
            if rhs.is_empty() {
                return true;
            }
            !cell.as_plain_text().to_lowercase().contains(&rhs)
        }
        FilterOp::Gt | FilterOp::Ge | FilterOp::Lt | FilterOp::Le => {
            let Some(a) = cell.as_number() else {
                return false;
            };
            let Some(b) = cond.value.as_number() else {
                return false;
            };
            match cond.op {
                FilterOp::Gt => a > b,
                FilterOp::Ge => a >= b,
                FilterOp::Lt => a < b,
                FilterOp::Le => a <= b,
                _ => false,
            }
        }
        FilterOp::Before | FilterOp::After => {
            let lhs = cell.as_plain_text();
            let rhs = cond.value.as_text();
            let lhs = lhs.trim();
            let rhs = rhs.trim();
            if lhs.is_empty() || rhs.is_empty() {
                return false;
            }
            match cond.op {
                FilterOp::Before => lhs < rhs,
                FilterOp::After => lhs > rhs,
                _ => false,
            }
        }
        FilterOp::HasAny | FilterOp::HasAll | FilterOp::HasNone => {
            let targets: Vec<String> = cond
                .value
                .as_list()
                .into_iter()
                .map(|s| s.to_lowercase())
                .collect();
            if targets.is_empty() {
                return true;
            }
            let actual: BTreeSet<String> = match &cell {
                CellValue::List(items) => items.iter().map(|s| s.to_lowercase()).collect(),
                CellValue::Empty => BTreeSet::new(),
                other => {
                    let text = other.as_plain_text();
                    if text.is_empty() {
                        BTreeSet::new()
                    } else {
                        [text.to_lowercase()].into_iter().collect()
                    }
                }
            };
            match cond.op {
                FilterOp::HasAny => targets.iter().any(|t| actual.contains(t)),
                FilterOp::HasAll => targets.iter().all(|t| actual.contains(t)),
                FilterOp::HasNone => targets.iter().all(|t| !actual.contains(t)),
                _ => false,
            }
        }
    }
}

fn eval_condition_is(row: &DocumentRow, doc: &BaseDocument, cond: &FilterCondition) -> bool {
    let mut clone = cond.clone();
    clone.op = FilterOp::Is;
    eval_condition(row, doc, &clone)
}

pub fn format_relative_timestamp_ms(ts_ms: i64, now_ms: i64) -> String {
    if ts_ms <= 0 {
        return String::new();
    }
    let elapsed_secs = (now_ms - ts_ms).max(0) / 1000;
    let days = elapsed_secs / 86_400;
    let hours = (elapsed_secs % 86_400) / 3_600;
    if days < 7 {
        if days > 0 && hours > 0 {
            format!("{days}d {hours}h前")
        } else if days > 0 {
            format!("{days}d前")
        } else if hours > 0 {
            format!("{hours}h前")
        } else {
            "<1h前".to_owned()
        }
    } else if days < 30 {
        "7天前".to_owned()
    } else {
        "30天前".to_owned()
    }
}

pub fn format_relative_date_str(date_str: &str, today: NaiveDate) -> String {
    let trimmed = date_str.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let Some(parsed) = trimmed
        .get(..10)
        .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
    else {
        return trimmed.to_owned();
    };
    let diff = (today - parsed).num_days();
    if diff < 0 {
        trimmed.to_owned()
    } else if diff == 0 {
        "今天".to_owned()
    } else if diff < 7 {
        format!("{diff}d前")
    } else if diff < 30 {
        "7天前".to_owned()
    } else {
        "30天前".to_owned()
    }
}

#[derive(Default)]
struct FolderTreeNode {
    seg: String,
    full_path: Option<String>,
    min_len: usize,
    children: BTreeMap<String, FolderTreeNode>,
}

/// Sort directory paths by lowest common ancestor (tree pre-order):
/// within each group by character length ascending; across sibling subtrees by
/// the shortest path length inside each subtree.
pub fn sort_folders_by_lca<I>(paths: I) -> Vec<String>
where
    I: IntoIterator<Item = String>,
{
    let mut unique = BTreeSet::new();
    for p in paths {
        let trimmed = p.trim();
        if !trimmed.is_empty() {
            unique.insert(trimmed.to_owned());
        }
    }
    let mut root = FolderTreeNode {
        min_len: usize::MAX,
        ..Default::default()
    };
    for path in unique {
        let char_len = path.chars().count();
        let mut node = &mut root;
        node.min_len = node.min_len.min(char_len);
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            node = node
                .children
                .entry(seg.to_owned())
                .or_insert_with(|| FolderTreeNode {
                    seg: seg.to_owned(),
                    full_path: None,
                    min_len: usize::MAX,
                    children: BTreeMap::new(),
                });
            node.min_len = node.min_len.min(char_len);
        }
        node.full_path = Some(path);
    }

    fn collect(node: &FolderTreeNode, out: &mut Vec<String>) {
        if let Some(p) = &node.full_path {
            out.push(p.clone());
        }
        let mut children: Vec<&FolderTreeNode> = node.children.values().collect();
        children.sort_by(|a, b| {
            a.min_len
                .cmp(&b.min_len)
                .then_with(|| a.seg.chars().count().cmp(&b.seg.chars().count()))
                .then_with(|| a.seg.to_lowercase().cmp(&b.seg.to_lowercase()))
        });
        for child in children {
            collect(child, out);
        }
    }

    let mut out = Vec::new();
    collect(&root, &mut out);
    out
}

enum SortKeyPart {
    Empty,
    FolderRank(usize),
    Number(f64),
    NumberFallbackText(Box<str>),
    Bool(bool),
    Day(i32),
    TextExact(Box<str>),
    TextLower(Box<str>),
}

impl SortKeyPart {
    fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    fn from_row(
        row: &DocumentRow,
        col: &ColumnKey,
        ty: PropertyType,
        folder_ranks: &BTreeMap<String, usize>,
        date_cache: &mut LocalDateCache,
    ) -> Self {
        match col {
            ColumnKey::BuiltIn(BuiltInColumn::Modified) => {
                match date_cache.local_day_index(row.modified_ms) {
                    Some(day) => Self::Day(day),
                    None => Self::Empty,
                }
            }
            ColumnKey::BuiltIn(BuiltInColumn::Folder) => {
                if row.folder.is_empty() {
                    Self::Empty
                } else {
                    Self::FolderRank(
                        folder_ranks
                            .get(row.folder.trim())
                            .copied()
                            .unwrap_or(usize::MAX),
                    )
                }
            }
            ColumnKey::BuiltIn(BuiltInColumn::Title) => {
                if row.title.is_empty() {
                    Self::Empty
                } else {
                    Self::TextLower(row.title.to_lowercase().into_boxed_str())
                }
            }
            ColumnKey::BuiltIn(BuiltInColumn::Kind) => {
                Self::TextLower(file_kind_key(row.kind).into())
            }
            ColumnKey::BuiltIn(BuiltInColumn::Backlinks) => Self::Number(row.backlinks as f64),
            ColumnKey::BuiltIn(BuiltInColumn::Tags) => {
                if row.tags.is_empty() {
                    Self::Empty
                } else {
                    Self::TextLower(row.tags.join(", ").to_lowercase().into_boxed_str())
                }
            }
            ColumnKey::Property(_) => {
                let cell = row.cell_value(col, Some(ty));
                if cell.is_empty() {
                    return Self::Empty;
                }
                match ty {
                    PropertyType::Number => match cell.as_number() {
                        Some(n) => Self::Number(n),
                        None => Self::NumberFallbackText(
                            cell.as_plain_text().to_lowercase().into_boxed_str(),
                        ),
                    },
                    PropertyType::Bool => Self::Bool(matches!(cell, CellValue::Bool(true))),
                    PropertyType::Date => Self::TextExact(cell.as_plain_text().into_boxed_str()),
                    _ => Self::TextLower(cell.as_plain_text().to_lowercase().into_boxed_str()),
                }
            }
        }
    }

    fn cmp_key(&self, other: &Self, descending: bool) -> Ordering {
        match (self.is_empty(), other.is_empty()) {
            (true, true) => return Ordering::Equal,
            // Keep empty cells at the bottom regardless of sort direction.
            (true, false) => return Ordering::Greater,
            (false, true) => return Ordering::Less,
            (false, false) => {}
        }
        let ord = match (self, other) {
            (Self::FolderRank(a), Self::FolderRank(b)) => a.cmp(b),
            (Self::Day(a), Self::Day(b)) => a.cmp(b),
            (Self::Number(a), Self::Number(b)) => {
                a.partial_cmp(b).expect("finite database numbers")
            }
            // Compare numbers and text in separate ranges to preserve transitivity.
            (Self::Number(_), Self::NumberFallbackText(_)) => Ordering::Less,
            (Self::NumberFallbackText(_), Self::Number(_)) => Ordering::Greater,
            (Self::NumberFallbackText(a), Self::NumberFallbackText(b)) => a.cmp(b),
            (Self::Bool(a), Self::Bool(b)) => b.cmp(a),
            (Self::TextExact(a), Self::TextExact(b)) => a.cmp(b),
            (Self::TextLower(a), Self::TextLower(b)) => a.cmp(b),
            _ => Ordering::Equal,
        };
        if descending { ord.reverse() } else { ord }
    }
}

fn sort_indices_schwartzian(
    rows: &[DocumentRow],
    filtered_indices: &mut [usize],
    doc: &BaseDocument,
    sorts: &[SortRule],
    folder_ranks: &BTreeMap<String, usize>,
    date_cache: &mut LocalDateCache,
) {
    let n = filtered_indices.len();
    let rule_count = sorts.len();
    let rule_types: Vec<PropertyType> = sorts.iter().map(|r| doc.column_type(&r.column)).collect();

    let mut keys: Vec<SortKeyPart> = Vec::with_capacity(n * rule_count);
    let mut titles_lower: Vec<Box<str>> = Vec::with_capacity(n);
    for &idx in filtered_indices.iter() {
        let row = &rows[idx];
        for (rule, &ty) in sorts.iter().zip(&rule_types) {
            keys.push(SortKeyPart::from_row(
                row,
                &rule.column,
                ty,
                folder_ranks,
                date_cache,
            ));
        }
        titles_lower.push(row.title.to_lowercase().into_boxed_str());
    }

    let mut order: Vec<usize> = (0..n).collect();
    if rule_count == 1 {
        let desc = sorts[0].descending;
        order.sort_by(|&a, &b| {
            keys[a]
                .cmp_key(&keys[b], desc)
                .then_with(|| titles_lower[a].cmp(&titles_lower[b]))
        });
    } else {
        order.sort_by(|&a, &b| {
            let base_a = a * rule_count;
            let base_b = b * rule_count;
            for (r, rule) in sorts.iter().enumerate() {
                let ord = keys[base_a + r].cmp_key(&keys[base_b + r], rule.descending);
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            titles_lower[a].cmp(&titles_lower[b])
        });
    }

    let sorted: Vec<usize> = order.into_iter().map(|pos| filtered_indices[pos]).collect();
    filtered_indices.copy_from_slice(&sorted);
}

fn group_key_and_label(cell: &CellValue, col: &ColumnKey) -> (GroupKey, String) {
    if cell.is_empty() {
        let label = match col {
            ColumnKey::BuiltIn(BuiltInColumn::Folder) => "根目录",
            _ => "未设置",
        };
        return (GroupKey::Unset, label.to_owned());
    }
    match cell {
        CellValue::Bool(true) => (GroupKey::Value("true".to_owned()), "是 (true)".to_owned()),
        CellValue::Bool(false) => (GroupKey::Value("false".to_owned()), "否 (false)".to_owned()),
        other => {
            let s = other.as_plain_text();
            (GroupKey::Value(s.clone()), s)
        }
    }
}

/// Shared membership grouping collected by typed [`GroupKey`] so views (Table, Board, etc.)
/// can apply their own ordering, empty-group, and unset-lane policies.
pub struct GroupedMembers {
    pub values: BTreeMap<String, (String, Option<u8>, Vec<usize>)>,
    pub unset: Option<(String, Vec<usize>)>,
}

pub fn collect_group_members(
    rows: &[DocumentRow],
    indices: &[usize],
    doc: &BaseDocument,
    col: &ColumnKey,
) -> GroupedMembers {
    let ty = doc.column_type(col);
    let schema = match col {
        ColumnKey::Property(key) => doc.property_schema(key),
        _ => None,
    };

    let mut values: BTreeMap<String, (String, Option<u8>, Vec<usize>)> = BTreeMap::new();
    let mut unset: Option<(String, Vec<usize>)> = None;

    let mut add_member = |key: GroupKey, label: String, idx: usize| match key {
        GroupKey::Unset => {
            let (_, members) = unset.get_or_insert_with(|| (label, Vec::new()));
            if members.last() != Some(&idx) {
                members.push(idx);
            }
        }
        GroupKey::Value(raw) => {
            let (_, _, members) = values.entry(raw).or_insert_with_key(|k| {
                let color = schema.and_then(|s| s.option_color(k));
                (label, color, Vec::new())
            });
            // All memberships of a file are processed together, so repeated options count once.
            if members.last() != Some(&idx) {
                members.push(idx);
            }
        }
        GroupKey::All => {}
    };

    for &idx in indices {
        let cell = rows[idx].cell_value(col, Some(ty));
        match cell {
            CellValue::List(items) if !items.is_empty() => {
                for item in items {
                    add_member(GroupKey::Value(item.clone()), item, idx);
                }
            }
            _ => {
                let (key, label) = group_key_and_label(&cell, col);
                add_member(key, label, idx);
            }
        }
    }

    GroupedMembers { values, unset }
}

fn group_rows_table(
    rows: &[DocumentRow],
    indices: &[usize],
    doc: &BaseDocument,
    col: &ColumnKey,
) -> Vec<RowGroup> {
    let schema = match col {
        ColumnKey::Property(key) => doc.property_schema(key),
        _ => None,
    };
    let GroupedMembers {
        mut values,
        unset,
    } = collect_group_members(rows, indices, doc, col);

    let mut ordered = Vec::new();
    if let Some(schema) = schema {
        for opt in &schema.options {
            if let Some((label, color, row_indices)) = values.remove(&opt.value) {
                ordered.push(RowGroup {
                    group_key: GroupKey::Value(opt.value.clone()),
                    label,
                    color: color.or(Some(opt.color)),
                    row_indices,
                });
            }
        }
    }
    if *col == ColumnKey::BuiltIn(BuiltInColumn::Folder) {
        let sorted_keys = sort_folders_by_lca(values.keys().cloned());
        for key in sorted_keys {
            if let Some((label, color, row_indices)) = values.remove(&key) {
                ordered.push(RowGroup {
                    group_key: GroupKey::Value(key),
                    label,
                    color,
                    row_indices,
                });
            }
        }
    }
    for (key, (label, color, row_indices)) in values {
        ordered.push(RowGroup {
            group_key: GroupKey::Value(key),
            label,
            color,
            row_indices,
        });
    }
    if let Some((label, row_indices)) = unset {
        ordered.push(RowGroup {
            group_key: GroupKey::Unset,
            label,
            color: None,
            row_indices,
        });
    }
    ordered
}

fn compute_stats(
    rows: &[DocumentRow],
    indices: &[usize],
    doc: &BaseDocument,
    view: &BaseView,
) -> BTreeMap<ColumnKey, String> {
    let mut stats = BTreeMap::new();
    let Some(table) = view.table_config() else {
        return stats;
    };
    for col in &table.columns {
        if col.hidden || col.stat == ColumnStat::None {
            continue;
        }
        let ty = doc.column_type(&col.key);
        let value = match col.stat {
            ColumnStat::None => continue,
            ColumnStat::Count => format!("{}", indices.len()),
            ColumnStat::NonEmpty => {
                let count = indices
                    .iter()
                    .filter(|&&i| !rows[i].is_cell_empty(&col.key, Some(ty)))
                    .count();
                format!("{count}")
            }
            ColumnStat::Empty => {
                let count = indices
                    .iter()
                    .filter(|&&i| rows[i].is_cell_empty(&col.key, Some(ty)))
                    .count();
                format!("{count}")
            }
            ColumnStat::Sum | ColumnStat::Avg | ColumnStat::Min | ColumnStat::Max => {
                let nums: Vec<f64> = indices
                    .iter()
                    .filter_map(|&i| rows[i].cell_value(&col.key, Some(ty)).as_number())
                    .collect();
                if nums.is_empty() {
                    "—".to_owned()
                } else {
                    match col.stat {
                        ColumnStat::Sum => format_number(nums.iter().sum()),
                        ColumnStat::Avg => {
                            format_number(nums.iter().sum::<f64>() / nums.len() as f64)
                        }
                        ColumnStat::Min => format_number(
                            nums.iter().copied().fold(f64::INFINITY, f64::min),
                        ),
                        ColumnStat::Max => format_number(
                            nums.iter().copied().fold(f64::NEG_INFINITY, f64::max),
                        ),
                        _ => String::new(),
                    }
                }
            }
        };
        stats.insert(col.key.clone(), value);
    }
    stats
}

/// Derive initial Markdown Frontmatter properties for a newly created note inside a view/group.
pub fn default_properties_for_new_row(
    doc: &BaseDocument,
    view: &BaseView,
    group_value: Option<&str>,
) -> Vec<(String, FrontMatterValue)> {
    let group_key = group_value.map(GroupKey::from_protocol_str);
    default_properties_for_new_row_in_group(doc, view, group_key.as_ref())
}

pub fn default_properties_for_new_row_in_group(
    doc: &BaseDocument,
    view: &BaseView,
    group_key: Option<&GroupKey>,
) -> Vec<(String, FrontMatterValue)> {
    let mut map: BTreeMap<String, FrontMatterValue> = BTreeMap::new();

    if view.filters.logic == FilterLogic::And {
        for cond in &view.filters.conditions {
            if let ColumnKey::Property(key) = &cond.column
                && cond.op == FilterOp::Is
            {
                let ty = doc.column_type(&cond.column);
                let cell = CellValue::parse_for_type(&cond.value.as_text(), ty);
                if let Some(fm) = cell.to_frontmatter() {
                    map.insert(key.clone(), fm);
                }
            }
        }
    }

    if let (Some(GroupKey::Value(group_val)), Some(ColumnKey::Property(key))) =
        (group_key, view.group_by())
    {
        let ty = doc.column_type(&ColumnKey::Property(key.clone()));
        let cell = CellValue::parse_for_type(group_val, ty);
        if let Some(fm) = cell.to_frontmatter() {
            map.insert(key.clone(), fm);
        }
    } else if let (Some(GroupKey::Unset), Some(ColumnKey::Property(key))) =
        (group_key, view.group_by())
    {
        map.remove(key);
    }

    map.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FilterGroup, FilterValue};
    use folio_properties::{PropertySchema, SelectOption};

    fn sample_rows() -> Vec<DocumentRow> {
        vec![
            DocumentRow {
                path: "papers/attention.md".into(),
                title: "attention".into(),
                kind: DocumentKind::Markdown,
                folder: "papers".into(),
                modified_ms: 1_700_000_000_000,
                tags: vec!["Transformer".into(), "NLP".into()],
                backlinks: 3,
                properties: BTreeMap::from([
                    ("status".into(), CellValue::Text("已读".into())),
                    ("year".into(), CellValue::Number(2017.0)),
                    ("done".into(), CellValue::Bool(true)),
                ]),
            },
            DocumentRow {
                path: "papers/deepseek.pdf".into(),
                title: "deepseek".into(),
                kind: DocumentKind::Pdf,
                folder: "papers".into(),
                modified_ms: 1_710_000_000_000,
                tags: vec!["LLM".into()],
                backlinks: 1,
                properties: BTreeMap::from([
                    ("status".into(), CellValue::Text("精读中".into())),
                    ("year".into(), CellValue::Number(2024.0)),
                ]),
            },
            DocumentRow {
                path: "notes/idea.md".into(),
                title: "idea".into(),
                kind: DocumentKind::Markdown,
                folder: "notes".into(),
                modified_ms: 1_720_000_000_000,
                tags: vec![],
                backlinks: 0,
                properties: BTreeMap::new(),
            },
        ]
    }

    #[test]
    fn quick_filter_choices_stay_in_scope_without_hiding_alternatives() {
        let mut rows = sample_rows();
        rows[0].tags.push("nlp".into());
        let mut text = rows[0].clone();
        text.path = "papers/references.bib".into();
        text.kind = DocumentKind::Text;
        text.tags.clear();
        rows.insert(1, text);
        let mut doc = BaseDocument::default_for_folder(Some("papers"));
        doc.active_view_mut().filters.conditions.push(FilterCondition {
            column: ColumnKey::BuiltIn(BuiltInColumn::Title),
            op: FilterOp::Is,
            value: FilterValue::Text("attention".into()),
        });

        let tags =
            quick_filter_choices(&rows, &doc, &ColumnKey::BuiltIn(BuiltInColumn::Tags), |_| 2);
        assert!(tags.has_empty);
        assert_eq!(
            tags.values,
            [
                ("Transformer".into(), "Transformer".into(), Some(2)),
                ("NLP".into(), "NLP".into(), Some(2)),
                ("LLM".into(), "LLM".into(), Some(2)),
            ]
        );
        let kinds =
            quick_filter_choices(&rows, &doc, &ColumnKey::BuiltIn(BuiltInColumn::Kind), |_| 0);
        assert_eq!(kinds.values.last().unwrap().0, "others");
        assert_eq!(kinds.other_extensions, [".bib"]);
    }

    #[test]
    fn sorts_numbers_and_legacy_text_in_a_consistent_order() {
        let key = ColumnKey::Property("rating".into());
        let mut doc = BaseDocument::default();
        doc.properties
            .push(PropertySchema::new("rating", PropertyType::Number));
        doc.active_view_mut().sorts = vec![SortRule {
            column: key,
            descending: false,
        }];
        let mut rows = sample_rows();
        rows[0]
            .properties
            .insert("rating".into(), CellValue::Number(10.0));
        rows[1]
            .properties
            .insert("rating".into(), CellValue::Text("11x".into()));
        rows[2]
            .properties
            .insert("rating".into(), CellValue::Number(2.0));
        let result = execute_query(&rows[..3], &doc, doc.active_view(), "", &BTreeMap::new());
        assert_eq!(result.groups[0].row_indices, vec![2, 0, 1]);
    }

    #[test]
    fn filters_sorts_and_computes_stats() {
        let rows = sample_rows();
        let mut doc = BaseDocument::default_for_folder(Some("papers"));
        doc.properties.push(PropertySchema {
            key: "year".into(),
            label: None,
            ty: PropertyType::Number,
            options: vec![],
        });
        doc.sync_discovered_properties(&rows);

        let view = doc.active_view_mut();
        view.filters = FilterGroup {
            logic: FilterLogic::And,
            conditions: vec![FilterCondition {
                column: ColumnKey::Property("year".into()),
                op: FilterOp::Ge,
                value: FilterValue::Number(2017.0),
            }],
        };
        view.sorts = vec![SortRule {
            column: ColumnKey::Property("year".into()),
            descending: true,
        }];
        if let Some(year_col) = view
            .table_config_mut()
            .unwrap()
            .columns
            .iter_mut()
            .find(|c| c.key == ColumnKey::Property("year".into()))
        {
            year_col.stat = ColumnStat::Avg;
        }
        let view_clone = doc.active_view().clone();

        let matched = query_rows(&rows, &doc, &view_clone, "", &BTreeMap::new());
        assert_eq!(matched.total_rows, 2);
        assert_eq!(matched.row_indices, vec![1, 0]);

        let res = project_table(&rows, &doc, &view_clone, &matched);
        assert_eq!(res.total_rows, 2);
        assert_eq!(res.filtered_rows, 2);
        assert_eq!(res.groups.len(), 1);
        assert_eq!(res.groups[0].row_indices, vec![1, 0]);
        assert_eq!(
            res.stats
                .get(&ColumnKey::Property("year".into()))
                .map(String::as_str),
            Some("2020.5")
        );
    }

    #[test]
    fn groups_rows_and_derives_new_row_defaults() {
        let rows = sample_rows();
        let mut doc = BaseDocument::default_for_folder(Some("papers"));
        doc.properties.push(PropertySchema {
            key: "status".into(),
            label: None,
            ty: PropertyType::Select,
            options: vec![
                SelectOption {
                    value: "待读".into(),
                    color: 0,
                },
                SelectOption {
                    value: "精读中".into(),
                    color: 1,
                },
                SelectOption {
                    value: "已读".into(),
                    color: 2,
                },
            ],
        });
        doc.sync_discovered_properties(&rows);
        doc.active_view_mut().table_config_mut().unwrap().group_by =
            Some(ColumnKey::Property("status".into()));
        let view = doc.active_view().clone();

        let res = execute_query(&rows, &doc, &view, "", &BTreeMap::new());
        let keys: Vec<&str> = res.groups.iter().map(RowGroup::key).collect();
        assert_eq!(keys, vec!["精读中", "已读"]);
        assert_eq!(res.groups[0].row_indices, vec![1]);
        assert_eq!(res.groups[1].row_indices, vec![0]);

        let defaults = default_properties_for_new_row(&doc, &view, Some("待读"));
        assert_eq!(
            defaults,
            vec![("status".into(), FrontMatterValue::Text("待读".into()))]
        );
    }

    #[test]
    fn literal_unset_property_value_does_not_collide_with_missing_group() {
        let mut rows = sample_rows();
        rows[0]
            .properties
            .insert("status".into(), CellValue::Text(UNSET_GROUP_KEY.into()));
        rows[1].properties.remove("status");
        let mut doc = BaseDocument::default_for_folder(Some("papers"));
        doc.active_view_mut().table_config_mut().unwrap().group_by =
            Some(ColumnKey::Property("status".into()));

        let res = execute_query(&rows, &doc, doc.active_view(), "", &BTreeMap::new());
        assert_eq!(res.groups.len(), 2);
        assert_eq!(
            res.groups[0].group_key,
            GroupKey::Value(UNSET_GROUP_KEY.to_owned())
        );
        assert_eq!(res.groups[0].row_indices, vec![0]);
        assert_eq!(res.groups[1].group_key, GroupKey::Unset);
        assert_eq!(res.groups[1].row_indices, vec![1]);
        let board = BaseView::new_board("b", "Board", doc.active_view().group_by().cloned(), vec![]);
        let matched = query_rows(&rows, &doc, &board, "", &BTreeMap::new());
        let projection = project_board(&rows, &doc, &board, &matched);
        assert_ne!(projection.lanes[0].key(), projection.lanes[1].key());
        assert_eq!(
            default_properties_for_new_row_in_group(&doc, &board, Some(&projection.lanes[0].group_key)),
            [("status".into(), FrontMatterValue::Text(UNSET_GROUP_KEY.into()))]
        );
    }

    #[test]
    fn groups_files_under_each_tag_and_counts_each_file_once_per_group() {
        let mut rows = sample_rows();
        rows[0].tags = vec!["已学习".into(), "待复习".into(), "已学习".into()];
        rows[1].tags = vec!["待复习".into()];
        let mut doc = BaseDocument::default_for_folder(None);
        doc.active_view_mut().table_config_mut().unwrap().group_by =
            Some(ColumnKey::BuiltIn(BuiltInColumn::Tags));

        let result = execute_query(&rows, &doc, doc.active_view(), "", &BTreeMap::new());
        let groups: BTreeMap<_, _> = result
            .groups
            .iter()
            .map(|group| (group.key(), group.row_indices.as_slice()))
            .collect();

        assert_eq!(
            groups,
            BTreeMap::from([
                ("已学习", [0].as_slice()),
                ("待复习", [1, 0].as_slice()),
                (UNSET_GROUP_KEY, [2].as_slice()),
            ])
        );
        assert_eq!(result.filtered_rows, 3);
    }

    #[test]
    fn quick_filters_cover_all_categories_and_and_composition() {
        let mut rows = sample_rows();
        rows[0]
            .properties
            .insert("done".into(), CellValue::Bool(true));

        let mut doc = BaseDocument::default_for_folder(Some("papers"));
        doc.properties.push(PropertySchema {
            key: "done".into(),
            label: None,
            ty: PropertyType::Bool,
            options: Vec::new(),
        });
        doc.sync_discovered_properties(&rows);
        let view = doc.active_view().clone();

        let mut qf = BTreeMap::new();
        qf.insert(
            ColumnKey::Property("done".into()),
            ColumnQuickFilter::Bool(false),
        );
        let res = execute_query(&rows, &doc, &view, "", &qf);
        assert_eq!(res.groups[0].row_indices, vec![1]);

        qf.clear();
        qf.insert(
            ColumnKey::BuiltIn(BuiltInColumn::Tags),
            ColumnQuickFilter::Multi {
                values: ["Transformer".into(), "NLP".into()].into_iter().collect(),
                include_empty: false,
                mode: MultiFilterMode::All,
            },
        );
        let res = execute_query(&rows, &doc, &view, "", &qf);
        assert_eq!(res.groups[0].row_indices, vec![0]);

        qf.insert(
            ColumnKey::BuiltIn(BuiltInColumn::Tags),
            ColumnQuickFilter::Multi {
                values: ["Transformer".into(), "LLM".into()].into_iter().collect(),
                include_empty: false,
                mode: MultiFilterMode::Any,
            },
        );
        let res = execute_query(&rows, &doc, &view, "", &qf);
        assert_eq!(res.groups[0].row_indices, vec![1, 0]);

        qf.insert(
            ColumnKey::Property("year".into()),
            ColumnQuickFilter::NumberRange {
                min: Some(2020.0),
                max: Some(2024.0),
            },
        );
        let res = execute_query(&rows, &doc, &view, "", &qf);
        assert_eq!(res.groups[0].row_indices, vec![1]);

        doc.properties.push(PropertySchema {
            key: "due".into(),
            label: None,
            ty: PropertyType::Date,
            options: Vec::new(),
        });
        let today = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        let mut drow = rows[0].clone();
        drow.properties
            .insert("due".into(), CellValue::Text("2026-11-30".into()));
        let mut date_cache = LocalDateCache::default();
        assert!(eval_quick_filter_with_today(
            &drow,
            &doc,
            &ColumnKey::Property("due".into()),
            &ColumnQuickFilter::Date(DatePreset::Last7Days),
            today,
            &mut date_cache,
        ));
        drow.properties
            .insert("due".into(), CellValue::Text("2026-11-29".into()));
        assert!(!eval_quick_filter_with_today(
            &drow,
            &doc,
            &ColumnKey::Property("due".into()),
            &ColumnQuickFilter::Date(DatePreset::Last7Days),
            today,
            &mut date_cache,
        ));
    }

    #[test]
    fn sorts_folders_by_lca_and_shortest_length() {
        let ordered = sort_folders_by_lca(vec![
            "a/b2".into(),
            "a/b1/c1".into(),
            "a".into(),
            "a/b1".into(),
        ]);
        assert_eq!(ordered, vec!["a", "a/b1", "a/b1/c1", "a/b2"]);

        let ordered_real = sort_folders_by_lca(vec![
            "Notes/系统讲义/第一章/images".into(),
            "Notes/系统讲义/第一章".into(),
            "Notes/习题解析".into(),
            "Homework/第7次作业".into(),
            "Homework/第8次作业".into(),
            "Material".into(),
            "Exam".into(),
        ]);
        assert_eq!(
            ordered_real,
            vec![
                "Exam",
                "Material",
                "Notes/习题解析",
                "Notes/系统讲义/第一章",
                "Notes/系统讲义/第一章/images",
                "Homework/第7次作业",
                "Homework/第8次作业",
            ]
        );
    }

    #[test]
    fn relative_time_matches_hour_week_and_month_buckets() {
        let now_ms = 1_700_000_000_000_i64;
        assert_eq!(
            format_relative_timestamp_ms(now_ms - 1_800_000, now_ms),
            "<1h前"
        );
        assert_eq!(
            format_relative_timestamp_ms(now_ms - 5 * 3_600_000, now_ms),
            "5h前"
        );
        assert_eq!(
            format_relative_timestamp_ms(now_ms - (2 * 86_400 + 3 * 3_600) * 1000, now_ms),
            "2d 3h前"
        );
        assert_eq!(
            format_relative_timestamp_ms(now_ms - 10 * 86_400 * 1000, now_ms),
            "7天前"
        );
        assert_eq!(
            format_relative_timestamp_ms(now_ms - 35 * 86_400 * 1000, now_ms),
            "30天前"
        );
    }

    #[test]
    fn schwartzian_sort_preserves_empty_bottom_number_ranges_and_same_day_tiebreak() {
        let day1 = 1_760_000_000_000_i64;
        let day2 = day1 + 86_400_000;
        let rows = vec![
            DocumentRow {
                path: "b.md".into(),
                title: "Beta".into(),
                kind: DocumentKind::Markdown,
                folder: "dir".into(),
                modified_ms: day2 + 1000,
                tags: vec![],
                backlinks: 1,
                properties: BTreeMap::from([("score".into(), CellValue::Text("text-only".into()))]),
            },
            DocumentRow {
                path: "a.md".into(),
                title: "alpha".into(),
                kind: DocumentKind::Markdown,
                folder: "dir".into(),
                modified_ms: day2 + 5000,
                tags: vec![],
                backlinks: 2,
                properties: BTreeMap::from([("score".into(), CellValue::Number(10.0))]),
            },
            DocumentRow {
                path: "c.md".into(),
                title: "Gamma".into(),
                kind: DocumentKind::Markdown,
                folder: "dir".into(),
                modified_ms: 0,
                tags: vec![],
                backlinks: 0,
                properties: BTreeMap::new(),
            },
            DocumentRow {
                path: "d.md".into(),
                title: "Delta".into(),
                kind: DocumentKind::Markdown,
                folder: "dir".into(),
                modified_ms: day1,
                tags: vec![],
                backlinks: 3,
                properties: BTreeMap::from([("score".into(), CellValue::Number(2.0))]),
            },
        ];

        let mut doc = BaseDocument::default_for_folder(None);
        doc.properties
            .push(PropertySchema::new("score", PropertyType::Number));
        let res = execute_query(&rows, &doc, &doc.views[0], "", &BTreeMap::new());
        assert_eq!(res.groups[0].row_indices, vec![1, 0, 3, 2]);

        let mut num_view = doc.views[0].clone();
        num_view.sorts = vec![SortRule {
            column: ColumnKey::Property("score".into()),
            descending: false,
        }];
        let res_asc = execute_query(&rows, &doc, &num_view, "", &BTreeMap::new());
        assert_eq!(res_asc.groups[0].row_indices, vec![3, 1, 0, 2]);

        num_view.sorts[0].descending = true;
        let res_desc = execute_query(&rows, &doc, &num_view, "", &BTreeMap::new());
        assert_eq!(res_desc.groups[0].row_indices, vec![0, 1, 3, 2]);
    }

    #[test]
    fn project_board_preserves_empty_schema_lanes_hidden_collapsed_and_unset() {
        let rows = sample_rows();
        let mut doc = BaseDocument::default_for_folder(None);
        doc.properties.push(PropertySchema {
            key: "status".into(),
            label: None,
            ty: PropertyType::Select,
            options: vec![
                SelectOption { value: "待读".into(), color: 0 },
                SelectOption { value: "精读中".into(), color: 1 },
                SelectOption { value: "已读".into(), color: 2 },
                SelectOption { value: "已归档".into(), color: 3 },
            ],
        });
        let mut board = BaseView::new_board(
            "board",
            "看板",
            Some(ColumnKey::Property("status".into())),
            vec![ColumnKey::BuiltIn(BuiltInColumn::Tags)],
        );
        board.board_config_mut().unwrap().collapsed_lanes = vec!["已读".into()];
        board.board_config_mut().unwrap().hidden_lanes = vec!["已归档".into()];

        let matched = query_rows(&rows, &doc, &board, "", &BTreeMap::new());
        let proj = project_board(&rows, &doc, &board, &matched);
        let lane_keys: Vec<&str> = proj.lanes.iter().map(BoardLane::key).collect();
        assert_eq!(lane_keys, vec!["待读", "精读中", "已读", UNSET_GROUP_KEY]);
        assert!(proj.lanes[0].row_indices.is_empty());
        assert_eq!(proj.lanes[1].row_indices, vec![1]);
        assert_eq!(proj.lanes[2].row_indices, vec![0]);
        assert!(proj.lanes[2].collapsed);
        assert_eq!(proj.lanes[3].row_indices, vec![2]);
        assert_eq!(proj.hidden_lanes.len(), 1);
        assert_eq!(proj.hidden_lanes[0].key(), "已归档");
    }

    #[test]
    fn plan_board_move_validates_select_and_handles_unset_and_noop() {
        let rows = sample_rows();
        let mut doc = BaseDocument::default_for_folder(None);
        doc.properties.push(PropertySchema {
            key: "status".into(),
            label: None,
            ty: PropertyType::Select,
            options: vec![
                SelectOption { value: "待读".into(), color: 0 },
                SelectOption { value: "精读中".into(), color: 1 },
                SelectOption { value: "已读".into(), color: 2 },
            ],
        });
        let board = BaseView::new_board(
            "board",
            "看板",
            Some(ColumnKey::Property("status".into())),
            vec![],
        );

        let moved = plan_board_move(
            &rows[0],
            &doc,
            &board,
            &GroupKey::Value("已读".into()),
            &GroupKey::Value("精读中".into()),
        )
        .unwrap();
        assert_eq!(
            moved,
            SelectChange {
                path: "papers/attention.md".into(),
                key: "status".into(),
                before: CellValue::Text("已读".into()),
                value: CellValue::Text("精读中".into()),
            }
        );

        let cleared = plan_board_move(
            &rows[0],
            &doc,
            &board,
            &GroupKey::Value("已读".into()),
            &GroupKey::Unset,
        )
        .unwrap();
        assert_eq!(cleared.value, CellValue::Empty);

        assert_eq!(
            plan_board_move(
                &rows[0],
                &doc,
                &board,
                &GroupKey::Value("已读".into()),
                &GroupKey::Value("已读".into()),
            ),
            Err(BoardMoveError::NoChange)
        );
        assert_eq!(
            plan_board_move(
                &rows[2],
                &doc,
                &board,
                &GroupKey::Value("已读".into()),
                &GroupKey::Unset,
            ),
            Err(BoardMoveError::NoChange)
        );

        // Non-Select grouping column is rejected.
        let non_select_board = BaseView::new_board(
            "b2",
            "看板2",
            Some(ColumnKey::BuiltIn(BuiltInColumn::Folder)),
            vec![],
        );
        assert_eq!(
            plan_board_move(
                &rows[0],
                &doc,
                &non_select_board,
                &GroupKey::Value("papers".into()),
                &GroupKey::Value("notes".into()),
            ),
            Err(BoardMoveError::UnsupportedGroupColumn)
        );
    }

    #[test]
    fn unset_lane_filter_conflict_is_detected() {
        let mut board = BaseView::new_board(
            "board",
            "看板",
            Some(ColumnKey::Property("status".into())),
            vec![],
        );
        assert!(!unset_lane_conflicts_with_filter(&board));
        board.filters = FilterGroup {
            logic: FilterLogic::And,
            conditions: vec![FilterCondition {
                column: ColumnKey::Property("status".into()),
                op: FilterOp::Is,
                value: FilterValue::Text("进行中".into()),
            }],
        };
        assert!(unset_lane_conflicts_with_filter(&board));
        board.filters.logic = FilterLogic::Or;
        assert!(!unset_lane_conflicts_with_filter(&board));
    }
}
