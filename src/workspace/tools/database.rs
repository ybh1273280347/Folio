//! Workspace AI tool requests for `.base` views and document properties.

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{self, Write},
    path::{Component, Path, PathBuf},
};

use gpui_kit::{Context, Window};
use serde::Deserialize;
use serde_json::{Value, json};

use folio_properties::{CellValue, PropertySchema};
use super::super::{Workspace, documents::BaseSourceError};
use crate::{
    ai::{WorkspaceToolAction, WorkspaceToolRequest},
    database::{
        model::{
            BaseDocument, BaseSource, BaseSourceMode, BaseView, ColumnKey, FilterCondition,
            FilterGroup, FilterLogic, SortRule,
            file_kind_key, format_timestamp_iso_date,
        },
        query::{project_board, project_table, query_rows},
    },
    files,
};

#[derive(Debug)]
struct Failure {
    code: &'static str,
    message: String,
}

impl Failure {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn result(self) -> Value {
        json!({ "status": "error", "error": { "code": self.code, "message": self.message } })
    }
}

fn base_source_failure(error: BaseSourceError, io_code: &'static str) -> Failure {
    match error {
        BaseSourceError::Deleted => Failure::new("file_deleted", "数据库视图文件已被删除。"),
        BaseSourceError::OpenDraft => Failure::new("document_conflict", "请先处理已打开 .base 文件的草稿或冲突。"),
        BaseSourceError::DiskChanged => Failure::new("document_changed", "磁盘文件已变化，请重新读取后再试。"),
        BaseSourceError::Io(error) => Failure::new(io_code, error.to_string()),
    }
}

#[derive(Debug, Deserialize)]
#[serde(
    tag = "operation",
    content = "params",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum DatabaseToolRequest {
    Query {
        #[serde(default)]
        base_path: Option<String>,
        #[serde(default)]
        view_id: Option<String>,
        #[serde(default)]
        folder: Option<String>,
        #[serde(default)]
        include_subfolders: Option<bool>,
        #[serde(default)]
        tags: Vec<String>,
        #[serde(default)]
        file_kinds: Vec<String>,
        #[serde(default)]
        filter_logic: Option<FilterLogic>,
        #[serde(default)]
        filters: Vec<FilterCondition>,
        #[serde(default)]
        sorts: Vec<SortRule>,
        #[serde(default)]
        search: Option<String>,
        #[serde(default)]
        limit: Option<usize>,
    },
    GetProperties {
        paths: Vec<String>,
    },
    SetProperties {
        updates: Vec<DocumentPropertyUpdate>,
    },
    CreateBase {
        path: String,
        #[serde(default)]
        source: Option<BaseSource>,
        #[serde(default)]
        properties: Vec<PropertySchema>,
        #[serde(default)]
        views: Vec<BaseView>,
        #[serde(default)]
        overwrite: bool,
    },
    UpdateBaseFiles {
        path: String,
        #[serde(default)]
        mode: Option<BaseSourceMode>,
        #[serde(default)]
        add_files: Vec<String>,
        #[serde(default)]
        remove_files: Vec<String>,
        #[serde(default)]
        set_files: Option<Vec<String>>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentPropertyUpdate {
    path: String,
    #[serde(default)]
    set: BTreeMap<String, Value>,
    #[serde(default)]
    remove: Vec<String>,
    #[serde(default)]
    tags: Option<Vec<String>>,
}

impl Workspace {
    pub(super) fn database_request(
        &mut self,
        request: &WorkspaceToolRequest,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if request.action == WorkspaceToolAction::Cancel {
            return;
        }
        let result = self
            .execute_database_request(request, cx)
            .unwrap_or_else(Failure::result);
        self.ai.read(cx).respond_workspace_tool(request, result);
    }

    fn execute_database_request(
        &mut self,
        request: &WorkspaceToolRequest,
        cx: &mut Context<Self>,
    ) -> Result<Value, Failure> {
        let parsed: DatabaseToolRequest = serde_json::from_value(request.arguments.clone())
            .map_err(|error| Failure::new("invalid_request", error.to_string()))?;
        let root = self
            .tool_project(request)
            .map_err(|error| {
                let (code, message) = error.channel_details(
                    (
                        "project_not_active",
                        "数据库工具需要当前项目或默认空间。",
                    ),
                    "AI 会话所属项目已切换，请在当前项目重试。",
                );
                Failure::new(code, message)
            })?
            .root;
        self.ensure_project_property_schemas_loaded(cx);

        match parsed {
            DatabaseToolRequest::Query {
                base_path,
                view_id,
                folder,
                include_subfolders,
                tags,
                file_kinds,
                filter_logic,
                filters,
                sorts,
                search,
                limit,
            } => self.tool_database_query(
                &root,
                base_path.as_deref(),
                view_id.as_deref(),
                folder.as_deref(),
                include_subfolders,
                tags,
                file_kinds,
                filter_logic,
                filters,
                sorts,
                search.as_deref().unwrap_or(""),
                limit.unwrap_or(100).clamp(1, 500),
            ),
            DatabaseToolRequest::GetProperties { paths } => {
                self.tool_database_get_properties(&paths)
            }
            DatabaseToolRequest::SetProperties { updates } => {
                self.tool_database_set_properties(&root, &updates, cx)
            }
            DatabaseToolRequest::CreateBase {
                path,
                source,
                properties,
                views,
                overwrite,
            } => self.tool_database_create_base(
                &root,
                &path,
                source,
                properties,
                views,
                overwrite,
                cx,
            ),
            DatabaseToolRequest::UpdateBaseFiles {
                path,
                mode,
                add_files,
                remove_files,
                set_files,
            } => self.tool_database_update_base_files(
                &root,
                &path,
                mode,
                &add_files,
                &remove_files,
                set_files.as_deref(),
                cx,
            ),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn tool_database_query(
        &mut self,
        root: &Path,
        base_path: Option<&str>,
        view_id: Option<&str>,
        folder: Option<&str>,
        include_subfolders: Option<bool>,
        tags: Vec<String>,
        file_kinds: Vec<String>,
        filter_logic: Option<FilterLogic>,
        filters: Vec<FilterCondition>,
        sorts: Vec<SortRule>,
        search: &str,
        limit: usize,
    ) -> Result<Value, Failure> {
        let mut doc = if let Some(raw_base) = base_path {
            let rel = normalize_base_rel_path(raw_base)?;
            let full = files::project_path(root, &rel)
                .map_err(|e| Failure::new("not_found", e.to_string()))?;
            let text = self.read_base_source(&full).map_err(|error| base_source_failure(error, "read_failed"))?;
            BaseDocument::from_json(&text)
                .map_err(|e| Failure::new("parse_error", format!(".base 解析失败：{e}")))?
        } else {
            let mut d = BaseDocument::default_for_folder(folder);
            if let Some(inc) = include_subfolders {
                d.source.include_subfolders = inc;
            }
            d.source.tags = tags;
            d.source.file_kinds = file_kinds;
            d
        };

        let rows = self
            .scan_database_rows()
            .map_err(|e| Failure::new("scan_failed", e))?;
        doc.sync_discovered_properties_with_project(&rows, &self.project_property_schemas());

        let mut view = if let Some(vid) = view_id {
            doc.views
                .iter()
                .find(|v| v.id == vid)
                .cloned()
                .ok_or_else(|| Failure::new("view_not_found", format!("未找到视图：{vid}")))?
        } else {
            doc.active_view().clone()
        };

        if !filters.is_empty() || filter_logic.is_some() {
            view.filters = FilterGroup {
                logic: filter_logic.unwrap_or(view.filters.logic),
                conditions: if filters.is_empty() {
                    view.filters.conditions
                } else {
                    filters
                },
            };
        }
        if !sorts.is_empty() {
            view.sorts = sorts;
        }

        let matched = query_rows(&rows, &doc, &view, search, &std::collections::BTreeMap::new());
        let (groups_json, serialized_rows) = if view.is_board() {
            let board = project_board(&rows, &doc, &view, &matched);
            let rows_out: Vec<_> = board
                .lanes
                .iter()
                .flat_map(|lane| lane.row_indices.iter().map(move |&idx| (idx, lane.key())))
                .take(limit)
                .map(|(idx, lane_key)| serialize_document_row(&rows[idx], &doc, Some(lane_key)))
                .collect();
            let groups_out: Vec<_> = board
                .lanes
                .iter()
                .map(|lane| {
                    json!({
                        "key": lane.key(),
                        "label": lane.label,
                        "count": lane.row_indices.len(),
                        "collapsed": lane.collapsed,
                    })
                })
                .collect();
            (groups_out, rows_out)
        } else if view.is_table() {
            let result = project_table(&rows, &doc, &view, &matched);
            let rows_out: Vec<_> = result
                .groups
                .iter()
                .flat_map(|group| group.row_indices.iter().map(move |&idx| (idx, group.key())))
                .take(limit)
                .map(|(idx, group)| serialize_document_row(&rows[idx], &doc, Some(group)))
                .collect();
            let groups_out: Vec<_> = result
                .groups
                .iter()
                .map(|g| {
                    json!({
                        "key": g.key(),
                        "label": g.label,
                        "count": g.row_indices.len(),
                    })
                })
                .collect();
            (groups_out, rows_out)
        } else {
            let rows_out: Vec<_> = matched
                .row_indices
                .iter()
                .take(limit)
                .map(|&idx| serialize_document_row(&rows[idx], &doc, None))
                .collect();
            (Vec::new(), rows_out)
        };

        Ok(json!({
            "status": "ok",
            "total_rows": matched.total_rows,
            "filtered_rows": matched.filtered_rows(),
            "returned_rows": serialized_rows.len(),
            "view": {
                "id": view.id,
                "name": view.name,
                "kind": view.kind_str(),
            },
            "properties": doc.properties,
            "groups": groups_json,
            "rows": serialized_rows,
        }))
    }

    fn tool_database_get_properties(
        &mut self,
        paths: &[String],
    ) -> Result<Value, Failure> {
        let rows = self
            .scan_database_rows()
            .map_err(|e| Failure::new("scan_failed", e))?;
        let by_path: HashMap<String, &crate::database::model::DocumentRow> = rows
            .iter()
            .map(|r| (normalize_cmp_path(&r.path), r))
            .collect();
        let mut doc = BaseDocument::default();
        doc.sync_discovered_properties_with_project(&rows, &self.project_property_schemas());

        let mut documents = Vec::new();
        let mut missing = Vec::new();
        for raw in paths {
            let rel = normalize_project_rel_path(raw)?;
            if let Some(row) = by_path.get(&normalize_cmp_path(&rel)) {
                documents.push(serialize_document_row(row, &doc, None));
            } else {
                missing.push(rel);
            }
        }

        Ok(json!({
            "status": "ok",
            "documents": documents,
            "missing": missing,
        }))
    }

    fn tool_database_set_properties(
        &mut self,
        root: &Path,
        updates: &[DocumentPropertyUpdate],
        cx: &mut Context<Self>,
    ) -> Result<Value, Failure> {
        let mut updated = Vec::new();
        let mut errors = Vec::new();

        for item in updates {
            let rel = match normalize_project_rel_path(&item.path) {
                Ok(r) => r,
                Err(e) => {
                    errors.push(json!({ "path": item.path, "error": e.message }));
                    continue;
                }
            };
            let full = match files::project_path(root, &rel) {
                Ok(full) if full.is_file() && !files::is_base(&full.to_string_lossy()) => full,
                _ => {
                    errors.push(json!({ "path": rel, "error": "找不到可编辑属性的项目文件" }));
                    continue;
                }
            };
            let rel = full.strip_prefix(root).expect("resolved project file").to_string_lossy().replace('\\', "/");
            let mut changes = Vec::new();
            let mut tags = None;
            for key in &item.remove {
                if key.trim().eq_ignore_ascii_case("tags") {
                    tags = Some(Vec::new());
                } else {
                    changes.push((key.trim(), CellValue::Empty));
                }
            }
            for (key, value) in &item.set {
                if key.trim().eq_ignore_ascii_case("tags") {
                    tags = Some(json_value_to_string_list(value));
                } else {
                    changes.push((key.trim(), json_value_to_cell(value)));
                }
            }
            if let Some((key, _)) = changes.iter().find(|(key, _)| key.is_empty() || key.starts_with('$')) {
                errors.push(json!({ "path": rel, "key": key, "error": "无效的自定义属性名" }));
                continue;
            }
            if let Err(err) = self.apply_database_property_changes(&rel, &changes, cx) {
                errors.push(json!({ "path": rel, "error": err }));
                continue;
            }
            if let Some(tag_list) = item.tags.as_ref().or(tags.as_ref())
                && let Err(err) = self.apply_database_tags_write(&rel, tag_list, cx)
            {
                errors.push(json!({ "path": rel, "key": "tags", "error": err.to_string() }));
                continue;
            }

            updated.push(rel);
        }

        cx.notify();

        Ok(json!({
            "status": "ok",
            "updated_count": updated.len(),
            "updated": updated,
            "errors": errors,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    fn tool_database_create_base(
        &mut self,
        root: &Path,
        raw_path: &str,
        source: Option<BaseSource>,
        properties: Vec<PropertySchema>,
        views: Vec<BaseView>,
        overwrite: bool,
        cx: &mut Context<Self>,
    ) -> Result<Value, Failure> {
        let rel = normalize_base_rel_path(raw_path)?;
        let full = resolve_creatable_target(root, &rel)?;
        if !files::is_base(&full.to_string_lossy()) {
            return Err(Failure::new("invalid_path", "目标文件必须使用 .base 扩展名。"));
        }
        if self.documents.is_document_deleted(&rel) {
            return Err(Failure::new("file_deleted", "数据库视图文件已被删除。"));
        }

        let mut doc = BaseDocument::default_for_folder(source.as_ref().and_then(|s| s.folder.as_deref()));
        if let Some(mut src) = source {
            let mut validated_files = Vec::with_capacity(src.files.len());
            for raw in &src.files {
                let rel_file = normalize_project_rel_path(raw)?;
                if !files::is_base(&rel_file) {
                    validated_files.push(rel_file);
                }
            }
            src.set_files(validated_files);
            doc.source = src;
        }
        if !properties.is_empty() {
            doc.properties = properties;
        }
        if !views.is_empty() {
            for view in &views {
                if view.is_unknown() {
                    return Err(Failure::new(
                        "invalid_view_kind",
                        format!(
                            "不支持的视图类型：{}（当前仅支持 table / board）。",
                            view.kind_str()
                        ),
                    ));
                }
            }
            doc.views = views;
            doc.validate_view_ids().map_err(|e| Failure::new("invalid_view_id", e))?;
            doc.active_view_id = doc.views.first().map(|v| v.id.clone());
        }
        let json = doc
            .to_json()
            .map_err(|e| Failure::new("serialize_error", e))?;
        let write_error = |error: io::Error| Failure::new("write_failed", error.to_string());
        if overwrite && full.exists() {
            let snapshot = self.writable_base_snapshot(&full)
                .map_err(|error| base_source_failure(error, "read_failed"))?;
            self.overwrite_base_source(&full, &json, &snapshot.revision, cx)
                .map_err(|error| base_source_failure(error, "write_failed"))?;
        } else {
            fs::create_dir_all(full.parent().expect(".base file has a parent")).map_err(write_error)?;
            let mut file = tempfile::NamedTempFile::new_in(full.parent().unwrap()).map_err(write_error)?;
            file.write_all(json.as_bytes()).map_err(write_error)?;
            file.persist_noclobber(&full)
                .map_err(|error| {
                    let error = error.error;
                    if error.kind() == io::ErrorKind::AlreadyExists {
                        Failure::new("already_exists", format!("目标 .base 文件已存在：{rel}（如需覆盖请传 overwrite=true）"))
                    } else {
                        write_error(error)
                    }
                })?;
        }
        self.tree.insert_file(crate::files::ProjectFile {
            kind: crate::files::FileKind::Base,
            path: rel.clone(),
        });
        self.documents.record_local_tree_path(&full);
        self.expand_ancestors(&rel);
        self.mark_database_dirty(cx);
        self.schedule_rag_sync();
        cx.notify();

        Ok(json!({
            "status": "ok",
            "path": rel,
            "view_count": doc.views.len(),
        }))
    }

    #[allow(clippy::too_many_arguments)]
    fn tool_database_update_base_files(
        &mut self,
        root: &Path,
        raw_path: &str,
        mode: Option<BaseSourceMode>,
        add_files: &[String],
        remove_files: &[String],
        set_files: Option<&[String]>,
        cx: &mut Context<Self>,
    ) -> Result<Value, Failure> {
        let rel = normalize_base_rel_path(raw_path)?;
        let full = files::project_path(root, &rel)
            .map_err(|e| Failure::new("not_found", e.to_string()))?;
        let snapshot = self
            .writable_base_snapshot(&full)
            .map_err(|error| base_source_failure(error, "read_failed"))?;
        let mut doc = BaseDocument::from_json(&snapshot.text)
            .map_err(|e| Failure::new("parse_error", format!(".base 解析失败：{e}")))?;
        let previous = doc.source.clone();

        let validate_list = |items: &[String]| -> Result<Vec<String>, Failure> {
            let mut out = Vec::with_capacity(items.len());
            for raw in items {
                let path = normalize_project_rel_path(raw)?;
                if files::is_base(&path) || BaseSource::normalize_tracked_path(&path).is_none() {
                    return Err(Failure::new("invalid_path", format!("不能跟踪此路径：{raw}")));
                }
                out.push(path);
            }
            Ok(out)
        };

        let validated_set = set_files.map(validate_list).transpose()?;
        let validated_add = validate_list(add_files)?;
        let validated_remove = validate_list(remove_files)?;

        if let Some(next_mode) = mode {
            doc.source.mode = next_mode;
        } else if validated_set.is_some() || !validated_add.is_empty() {
            doc.source.mode = BaseSourceMode::Manual;
        }
        if let Some(list) = validated_set {
            doc.source.set_files(list);
        } else {
            doc.source.add_files(validated_add);
            doc.source.remove_files(validated_remove);
        }
        let (added, removed) = doc.source.membership_delta(&previous);
        if doc.source != previous {
            let next_json = doc.source.patch_json(&snapshot.text, &previous)
                .map_err(|e| Failure::new("serialize_error", e))?;
            self.overwrite_base_source(&full, &next_json, &snapshot.revision, cx)
                .map_err(|error| base_source_failure(error, "write_failed"))?;
            cx.notify();
        }

        Ok(json!({
            "status": "ok",
            "path": rel,
            "mode": doc.source.mode,
            "added": added,
            "removed": removed,
            "tracked_count": doc.source.files.len(),
            "files": doc.source.files,
        }))
    }
}

fn serialize_document_row(
    row: &crate::database::model::DocumentRow,
    doc: &BaseDocument,
    group_key: Option<&str>,
) -> Value {
    let mut props = serde_json::Map::new();
    for key in row.properties.keys() {
        let column = ColumnKey::Property(key.clone());
        let cell = row.cell_value(&column, Some(doc.column_type(&column)));
        props.insert(key.clone(), cell_to_json(&cell));
    }
    json!({
        "path": row.path,
        "title": row.title,
        "kind": file_kind_key(row.kind),
        "folder": row.folder,
        "modified": format_timestamp_iso_date(row.modified_ms),
        "tags": row.tags,
        "backlinks": row.backlinks,
        "group": group_key,
        "properties": Value::Object(props),
    })
}

fn cell_to_json(cell: &CellValue) -> Value {
    match cell {
        CellValue::Empty => Value::Null,
        CellValue::Text(s) | CellValue::Date(s) | CellValue::Url(s) => Value::String(s.clone()),
        CellValue::Number(n) => json!(n),
        CellValue::Bool(b) => Value::Bool(*b),
        CellValue::List(items) => json!(items),
    }
}

fn json_value_to_cell(v: &Value) -> CellValue {
    match v {
        Value::Null => CellValue::Empty,
        Value::Bool(b) => CellValue::Bool(*b),
        Value::Number(n) => n
            .as_f64()
            .map(CellValue::Number)
            .unwrap_or_else(|| CellValue::Text(n.to_string())),
        Value::String(s) => {
            if s.trim().is_empty() {
                CellValue::Empty
            } else {
                CellValue::Text(s.trim().to_owned())
            }
        }
        Value::Array(_) => {
            let items = json_value_to_string_list(v);
            if items.is_empty() {
                CellValue::Empty
            } else {
                CellValue::List(items)
            }
        }
        Value::Object(_) => CellValue::Text(v.to_string()),
    }
}

fn json_value_to_string_list(v: &Value) -> Vec<String> {
    match v {
        Value::Array(arr) => arr
            .iter()
            .filter_map(|item| item.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned))
            .collect(),
        Value::String(s) => s
            .split([',', '，'])
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

fn normalize_cmp_path(path: &str) -> String {
    let slash = path.replace('\\', "/");
    if cfg!(windows) {
        slash.to_lowercase()
    } else {
        slash
    }
}

fn normalize_project_rel_path(raw: &str) -> Result<String, Failure> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return Err(Failure::new("invalid_path", "路径不能为空。"));
    }
    let path = Path::new(&trimmed);
    if path.is_absolute()
        || path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(Failure::new(
            "invalid_path",
            "只允许使用当前项目目录内的相对路径。",
        ));
    }
    Ok(trimmed.trim_start_matches("./").to_owned())
}

fn normalize_base_rel_path(raw: &str) -> Result<String, Failure> {
    let rel = normalize_project_rel_path(raw)?;
    if !files::is_base(&rel) {
        return Err(Failure::new(
            "invalid_path",
            "数据库视图文件必须以 .base 结尾。",
        ));
    }
    Ok(rel)
}

fn resolve_creatable_target(canonical_root: &Path, rel: &str) -> Result<PathBuf, Failure> {
    let target = canonical_root.join(rel);
    for ancestor in target.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(_) => {
                let resolved = dunce::canonicalize(ancestor)
                    .map_err(|e| Failure::new("io_error", e.to_string()))?;
                if !resolved.starts_with(canonical_root) {
                    return Err(Failure::new("invalid_path", "目标路径超出项目根目录。"));
                }
                let suffix = target.strip_prefix(ancestor).expect("ancestor");
                return if suffix.as_os_str().is_empty() { Ok(resolved) } else { Ok(resolved.join(suffix)) };
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(Failure::new("io_error", error.to_string())),
        }
    }
    Err(Failure::new("invalid_path", "项目目录已不存在。"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_schema_projects_legacy_cells_into_tool_values() {
        let doc = BaseDocument::from_json(r#"{"properties":[
            {"key":"rating","ty":"number"},{"key":"legacy","ty":"number"},
            {"key":"done","ty":"bool"},{"key":"due","ty":"date"},
            {"key":"topics","ty":"multi_select"},{"key":"missing"},{"key":"empty"}
        ]}"#).unwrap();
        let row = crate::database::model::DocumentRow {
            path: "a.md".into(), title: "a".into(), kind: crate::database::model::DocumentKind::Markdown,
            folder: String::new(), modified_ms: 0, tags: vec![], backlinks: 0,
            properties: BTreeMap::from([
                ("rating".into(), CellValue::Text("4.5".into())),
                ("legacy".into(), CellValue::Text("NaN".into())),
                ("done".into(), CellValue::Text("false".into())),
                ("due".into(), CellValue::Text("2026-12-31".into())),
                ("topics".into(), CellValue::Text("Rust, GPUI".into())),
                ("empty".into(), CellValue::Text(String::new())),
                ("removed".into(), json_value_to_cell(&Value::Null)),
            ]),
        };
        assert_eq!(serialize_document_row(&row, &doc, None)["properties"], json!({
            "rating":4.5, "legacy":"NaN", "done":false, "due":"2026-12-31",
            "topics":["Rust","GPUI"], "empty":"", "removed":null
        }));
    }

    #[test]
    fn validates_relative_and_base_paths() {
        assert_eq!(
            normalize_base_rel_path("papers/reading.base").unwrap(),
            "papers/reading.base"
        );
        assert!(normalize_base_rel_path("../escape.base").is_err());
        assert!(normalize_base_rel_path("papers/reading.md").is_err());
        assert!(normalize_project_rel_path("C:/abs/file.md").is_err());
    }

    #[test]
    fn deserializes_database_tool_requests() {
        let req: DatabaseToolRequest = serde_json::from_value(json!({
            "operation": "set_properties",
            "params": {
                "updates": [{
                    "path": "papers/a.md",
                    "set": { "status": "已读", "year": 2024, "done": true },
                    "remove": ["draft"],
                    "tags": ["LLM"]
                }]
            }
        }))
        .unwrap();
        match req {
            DatabaseToolRequest::SetProperties { updates } => {
                assert_eq!(updates.len(), 1);
                assert_eq!(updates[0].path, "papers/a.md");
                assert_eq!(updates[0].remove, vec!["draft".to_owned()]);
                assert_eq!(updates[0].tags, Some(vec!["LLM".to_owned()]));
            }
            _ => panic!("expected SetProperties"),
        }

        let update_req: DatabaseToolRequest = serde_json::from_value(json!({
            "operation": "update_base_files",
            "params": {
                "path": "reading.base",
                "mode": "manual",
                "add_files": ["papers/a.pdf", "drafts/main.tex"],
                "remove_files": ["old.md"]
            }
        }))
        .unwrap();
        match update_req {
            DatabaseToolRequest::UpdateBaseFiles { path, mode, add_files, remove_files, .. } => {
                assert_eq!(path, "reading.base");
                assert_eq!(mode, Some(BaseSourceMode::Manual));
                assert_eq!(add_files.len(), 2);
                assert_eq!(remove_files, vec!["old.md".to_owned()]);
            }
            _ => panic!("expected UpdateBaseFiles"),
        }

        let create_board_req: DatabaseToolRequest = serde_json::from_value(json!({
            "operation": "create_base",
            "params": {
                "path": "kanban.base",
                "properties": [{
                    "key": "status",
                    "ty": "select",
                    "options": [{"value": "未开始", "color": 0}, {"value": "进行中", "color": 1}]
                }],
                "views": [{
                    "id": "board",
                    "name": "看板",
                    "kind": "board",
                    "group_by": "status",
                    "card_fields": ["$tags"],
                    "show_unset_lane": true
                }]
            }
        }))
        .unwrap();
        match create_board_req {
            DatabaseToolRequest::CreateBase { views, .. } => {
                assert_eq!(views.len(), 1);
                assert!(views[0].is_board());
                assert_eq!(views[0].kind_str(), "board");
                assert_eq!(
                    views[0].board_config().unwrap().group_by,
                    Some(ColumnKey::Property("status".into()))
                );
            }
            _ => panic!("expected CreateBase"),
        }
    }
}
