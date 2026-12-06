//! Pure in-memory query engine for filtering, sorting, grouping, and summarizing document rows.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

use super::model::{
    BaseDocument, BaseView, BuiltInColumn, CellValue, ColumnKey, ColumnStat, DocumentRow,
    FilterCondition, FilterLogic, FilterOp, PropertyType, SortRule, ViewKind, format_number,
    row_matches_source,
};
use crate::markdown::frontmatter::FrontMatterValue;

pub const UNSET_GROUP_KEY: &str = "__unset__";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowGroup {
    pub key: String,
    pub label: String,
    pub color: Option<u8>,
    pub row_indices: Vec<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryResult {
    pub groups: Vec<RowGroup>,
    pub total_rows: usize,
    pub filtered_rows: usize,
    pub stats: BTreeMap<ColumnKey, String>,
}

pub fn execute_query(
    rows: &[DocumentRow],
    doc: &BaseDocument,
    view: &BaseView,
    search: &str,
) -> QueryResult {
    let source_indices: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row_matches_source(row, &doc.source))
        .map(|(idx, _)| idx)
        .collect();
    let total_rows = source_indices.len();

    let search_lower = search.trim().to_lowercase();
    let mut filtered_indices: Vec<usize> = source_indices
        .into_iter()
        .filter(|&idx| {
            let row = &rows[idx];
            if !search_lower.is_empty() && !row_matches_search(row, &search_lower) {
                return false;
            }
            row_matches_filters(row, doc, &view.filters)
        })
        .collect();
    let filtered_rows = filtered_indices.len();

    if !view.sorts.is_empty() {
        filtered_indices.sort_by(|&a, &b| compare_rows(&rows[a], &rows[b], doc, &view.sorts));
    }

    let stats = compute_stats(rows, &filtered_indices, doc, view);

    let group_col = match view.kind {
        ViewKind::Table => view.group_by.as_ref(),
        ViewKind::Kanban => view.kanban_group_by.as_ref(),
    };

    let groups = match (view.kind, group_col) {
        (ViewKind::Kanban, Some(col)) => {
            group_rows_kanban(rows, &filtered_indices, doc, view, col)
        }
        (ViewKind::Table, Some(col)) => group_rows_table(rows, &filtered_indices, doc, col),
        _ => vec![RowGroup {
            key: String::new(),
            label: String::new(),
            color: None,
            row_indices: filtered_indices,
        }],
    };

    QueryResult {
        groups,
        total_rows,
        filtered_rows,
        stats,
    }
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

fn row_matches_filters(
    row: &DocumentRow,
    doc: &BaseDocument,
    filters: &super::model::FilterGroup,
) -> bool {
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

fn compare_rows(
    a: &DocumentRow,
    b: &DocumentRow,
    doc: &BaseDocument,
    sorts: &[SortRule],
) -> Ordering {
    for rule in sorts {
        let ty = doc.column_type(&rule.column);
        let va = a.cell_value(&rule.column, Some(ty));
        let vb = b.cell_value(&rule.column, Some(ty));
        let ord = compare_cells(&va, &vb, ty);
        if ord != Ordering::Equal {
            // Keep empty cells at the bottom regardless of sort direction.
            if va.is_empty() || vb.is_empty() {
                return ord;
            }
            return if rule.descending { ord.reverse() } else { ord };
        }
    }
    a.title.to_lowercase().cmp(&b.title.to_lowercase())
}

fn compare_cells(a: &CellValue, b: &CellValue, ty: PropertyType) -> Ordering {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => return Ordering::Equal,
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        (false, false) => {}
    }
    match ty {
        PropertyType::Number => match (a.as_number(), b.as_number()) {
            (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
            _ => a
                .as_plain_text()
                .to_lowercase()
                .cmp(&b.as_plain_text().to_lowercase()),
        },
        PropertyType::Bool => {
            let ba = matches!(a, CellValue::Bool(true));
            let bb = matches!(b, CellValue::Bool(true));
            bb.cmp(&ba)
        }
        PropertyType::Date => a.as_plain_text().cmp(&b.as_plain_text()),
        _ => a
            .as_plain_text()
            .to_lowercase()
            .cmp(&b.as_plain_text().to_lowercase()),
    }
}

fn group_key_and_label(cell: &CellValue, col: &ColumnKey) -> (String, String) {
    if cell.is_empty() {
        let label = match col {
            ColumnKey::BuiltIn(BuiltInColumn::Folder) => "根目录",
            _ => "未设置",
        };
        return (UNSET_GROUP_KEY.to_owned(), label.to_owned());
    }
    match cell {
        CellValue::Bool(true) => ("true".to_owned(), "是 (true)".to_owned()),
        CellValue::Bool(false) => ("false".to_owned(), "否 (false)".to_owned()),
        CellValue::List(items) => {
            let first = items.first().cloned().unwrap_or_default();
            (first.clone(), first)
        }
        other => {
            let s = other.as_plain_text();
            (s.clone(), s)
        }
    }
}

fn group_rows_table(
    rows: &[DocumentRow],
    indices: &[usize],
    doc: &BaseDocument,
    col: &ColumnKey,
) -> Vec<RowGroup> {
    let ty = doc.column_type(col);
    let schema = match col {
        ColumnKey::Property(key) => doc.property_schema(key),
        _ => None,
    };

    let mut groups_map: BTreeMap<String, (String, Option<u8>, Vec<usize>)> = BTreeMap::new();
    for &idx in indices {
        let cell = rows[idx].cell_value(col, Some(ty));
        let (key, label) = group_key_and_label(&cell, col);
        let color = if key == UNSET_GROUP_KEY {
            None
        } else {
            schema.and_then(|s| s.option_color(&key))
        };
        groups_map
            .entry(key)
            .or_insert_with(|| (label, color, Vec::new()))
            .2
            .push(idx);
    }

    let mut ordered = Vec::new();
    if let Some(schema) = schema {
        for opt in &schema.options {
            if let Some((label, color, row_indices)) = groups_map.remove(&opt.value) {
                ordered.push(RowGroup {
                    key: opt.value.clone(),
                    label,
                    color: color.or(Some(opt.color)),
                    row_indices,
                });
            }
        }
    }
    let unset = groups_map.remove(UNSET_GROUP_KEY);
    for (key, (label, color, row_indices)) in groups_map {
        ordered.push(RowGroup {
            key,
            label,
            color,
            row_indices,
        });
    }
    if let Some((label, color, row_indices)) = unset {
        ordered.push(RowGroup {
            key: UNSET_GROUP_KEY.to_owned(),
            label,
            color,
            row_indices,
        });
    }
    ordered
}

fn group_rows_kanban(
    rows: &[DocumentRow],
    indices: &[usize],
    doc: &BaseDocument,
    view: &BaseView,
    col: &ColumnKey,
) -> Vec<RowGroup> {
    let ty = doc.column_type(col);
    let schema = match col {
        ColumnKey::Property(key) => doc.property_schema(key),
        _ => None,
    };

    let mut buckets: BTreeMap<String, (String, Option<u8>, Vec<usize>)> = BTreeMap::new();

    // Pre-seed known columns so empty statuses still render as drop targets.
    if ty == PropertyType::Bool {
        buckets.insert("false".into(), ("否 (false)".into(), Some(0), Vec::new()));
        buckets.insert("true".into(), ("是 (true)".into(), Some(2), Vec::new()));
    } else if let Some(schema) = schema {
        for opt in &schema.options {
            buckets.insert(
                opt.value.clone(),
                (opt.value.clone(), Some(opt.color), Vec::new()),
            );
        }
    }

    for &idx in indices {
        let cell = rows[idx].cell_value(col, Some(ty));
        let (key, label) = group_key_and_label(&cell, col);
        let color = if key == UNSET_GROUP_KEY {
            None
        } else {
            schema.and_then(|s| s.option_color(&key))
        };
        buckets
            .entry(key)
            .or_insert_with(|| (label, color, Vec::new()))
            .2
            .push(idx);
    }

    let mut ordered = Vec::new();
    let mut placed = BTreeSet::new();

    for key in &view.kanban_column_order {
        if key != UNSET_GROUP_KEY
            && let Some((label, color, row_indices)) = buckets.remove(key)
        {
            placed.insert(key.clone());
            ordered.push(RowGroup {
                key: key.clone(),
                label,
                color,
                row_indices,
            });
        }
    }

    if let Some(schema) = schema {
        for opt in &schema.options {
            if !placed.contains(&opt.value)
                && let Some((label, color, row_indices)) = buckets.remove(&opt.value)
            {
                ordered.push(RowGroup {
                    key: opt.value.clone(),
                    label,
                    color,
                    row_indices,
                });
            }
        }
    }

    let unset = buckets.remove(UNSET_GROUP_KEY);
    for (key, (label, color, row_indices)) in buckets {
        ordered.push(RowGroup {
            key,
            label,
            color,
            row_indices,
        });
    }
    if let Some((label, color, row_indices)) = unset
        && (!row_indices.is_empty() || ordered.is_empty())
    {
        ordered.push(RowGroup {
            key: UNSET_GROUP_KEY.to_owned(),
            label,
            color,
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
    for col in &view.columns {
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
                    .filter(|&&i| !rows[i].cell_value(&col.key, Some(ty)).is_empty())
                    .count();
                format!("{count}")
            }
            ColumnStat::Empty => {
                let count = indices
                    .iter()
                    .filter(|&&i| rows[i].cell_value(&col.key, Some(ty)).is_empty())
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

    let group_col = match view.kind {
        ViewKind::Kanban => view.kanban_group_by.as_ref(),
        ViewKind::Table => view.group_by.as_ref(),
    };
    if let (Some(group_val), Some(ColumnKey::Property(key))) = (group_value, group_col)
        && group_val != UNSET_GROUP_KEY
    {
        let ty = doc.column_type(&ColumnKey::Property(key.clone()));
        let cell = CellValue::parse_for_type(group_val, ty);
        if let Some(fm) = cell.to_frontmatter() {
            map.insert(key.clone(), fm);
        }
    }

    map.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        database::model::{FilterGroup, FilterValue, PropertySchema, SelectOption},
        files::FileKind,
    };

    fn sample_rows() -> Vec<DocumentRow> {
        vec![
            DocumentRow {
                path: "papers/attention.md".into(),
                title: "attention".into(),
                kind: FileKind::Markdown,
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
                kind: FileKind::Pdf,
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
                kind: FileKind::Markdown,
                folder: "notes".into(),
                modified_ms: 1_720_000_000_000,
                tags: vec![],
                backlinks: 0,
                properties: BTreeMap::new(),
            },
        ]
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
            .columns
            .iter_mut()
            .find(|c| c.key == ColumnKey::Property("year".into()))
        {
            year_col.stat = ColumnStat::Avg;
        }
        let view_clone = doc.active_view().clone();

        let res = execute_query(&rows, &doc, &view_clone, "");
        assert_eq!(res.total_rows, 2);
        assert_eq!(res.filtered_rows, 2);
        assert_eq!(res.groups.len(), 1);
        assert_eq!(res.groups[0].row_indices, vec![1, 0]);
        assert_eq!(
            res.stats.get(&ColumnKey::Property("year".into())).map(String::as_str),
            Some("2020.5")
        );
    }

    #[test]
    fn kanban_keeps_empty_declared_columns_and_derives_defaults() {
        let rows = sample_rows();
        let mut doc = BaseDocument::default_for_folder(Some("papers"));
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
        doc.sync_discovered_properties(&rows);

        let kanban = doc
            .views
            .iter()
            .find(|v| v.kind == ViewKind::Kanban)
            .unwrap()
            .clone();
        let res = execute_query(&rows, &doc, &kanban, "");
        let keys: Vec<&str> = res.groups.iter().map(|g| g.key.as_str()).collect();
        assert_eq!(keys, vec!["待读", "精读中", "已读"]);
        assert!(res.groups[0].row_indices.is_empty());
        assert_eq!(res.groups[1].row_indices, vec![1]);
        assert_eq!(res.groups[2].row_indices, vec![0]);

        let defaults = default_properties_for_new_row(&doc, &kanban, Some("待读"));
        assert_eq!(
            defaults,
            vec![("status".into(), FrontMatterValue::Text("待读".into()))]
        );
    }
}
