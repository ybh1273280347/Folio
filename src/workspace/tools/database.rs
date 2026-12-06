//! Structured workspace tool handler for document databases (`.base` views and properties).

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Component, Path, PathBuf},
};

use gpui_kit::{Context, Window};
use serde::Deserialize;
use serde_json::{Value, json};

use super::super::Workspace;
use crate::{
    ai::{WorkspaceToolAction, WorkspaceToolRequest},
    database::{
        model::{
            BaseDocument, BaseSource, BaseView, CellValue, ColumnKey, FilterCondition,
            FilterGroup, FilterLogic, PropertySchema, PropertyType, SortRule,
            file_kind_key, format_timestamp_iso_date,
        },
        query::execute_query,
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
                self.tool_database_get_properties(&root, &paths)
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
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn tool_database_query(
        &self,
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
            let text = if let Some(buf) = self.documents.open_buffer(&rel) {
                if buf.is_deleted() {
                    return Err(Failure::new("file_deleted", "数据库视图文件已被删除。"));
                }
                buf.text().to_owned()
            } else {
                let full = files::project_path(root, &rel)
                    .map_err(|e| Failure::new("not_found", e.to_string()))?;
                fs::read_to_string(full).map_err(|e| Failure::new("read_failed", e.to_string()))?
            };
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
        doc.sync_discovered_properties(&rows);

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

        let result = execute_query(&rows, &doc, &view, search, &std::collections::BTreeMap::new());
        let mut serialized_rows = Vec::new();
        let mut emitted = 0usize;
        for group in &result.groups {
            for &row_idx in &group.row_indices {
                if emitted >= limit {
                    break;
                }
                serialized_rows.push(serialize_document_row(&rows[row_idx], &doc, Some(&group.key)));
                emitted += 1;
            }
        }

        Ok(json!({
            "status": "ok",
            "total_rows": result.total_rows,
            "filtered_rows": result.filtered_rows,
            "returned_rows": serialized_rows.len(),
            "view": {
                "id": view.id,
                "name": view.name,
                "kind": "table",
            },
            "properties": doc.properties,
            "groups": result.groups.iter().map(|g| json!({
                "key": g.key,
                "label": g.label,
                "count": g.row_indices.len(),
            })).collect::<Vec<_>>(),
            "rows": serialized_rows,
        }))
    }

    fn tool_database_get_properties(
        &self,
        root: &Path,
        paths: &[String],
    ) -> Result<Value, Failure> {
        let rows = self
            .scan_database_rows()
            .map_err(|e| Failure::new("scan_failed", e))?;
        let by_path: HashMap<String, &crate::database::model::DocumentRow> = rows
            .iter()
            .map(|r| (normalize_cmp_path(&r.path), r))
            .collect();
        let doc = BaseDocument::default();

        let mut documents = Vec::new();
        let mut missing = Vec::new();
        for raw in paths {
            let rel = normalize_project_rel_path(raw)?;
            let _ = files::project_path(root, &rel)
                .map_err(|_| Failure::new("not_found", format!("找不到文件：{rel}")));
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
            if files::project_path(root, &rel).is_err() {
                errors.push(json!({ "path": rel, "error": "文件不存在或超出项目目录" }));
                continue;
            }

            let mut item_failed = false;
            for key in &item.remove {
                if let Err(err) = self.apply_database_property_write(&rel, key, &CellValue::Empty, cx)
                {
                    errors.push(json!({ "path": rel, "key": key, "error": err }));
                    item_failed = true;
                    break;
                }
            }
            if item_failed {
                continue;
            }

            for (key, json_val) in &item.set {
                if key.eq_ignore_ascii_case("tags") {
                    let list = json_value_to_string_list(json_val);
                    if let Err(err) = self.sync_tags_from_tool(&rel, &list, cx) {
                        errors.push(json!({ "path": rel, "key": key, "error": err }));
                        item_failed = true;
                        break;
                    }
                    continue;
                }
                let cell = json_value_to_cell(json_val);
                if let Err(err) = self.apply_database_property_write(&rel, key, &cell, cx) {
                    errors.push(json!({ "path": rel, "key": key, "error": err }));
                    item_failed = true;
                    break;
                }
            }
            if item_failed {
                continue;
            }

            if let Some(tag_list) = &item.tags
                && let Err(err) = self.sync_tags_from_tool(&rel, tag_list, cx)
            {
                errors.push(json!({ "path": rel, "key": "tags", "error": err }));
                continue;
            }

            updated.push(rel);
        }

        self.mark_database_dirty(cx);
        cx.notify();

        Ok(json!({
            "status": "ok",
            "updated_count": updated.len(),
            "updated": updated,
            "errors": errors,
        }))
    }

    fn sync_tags_from_tool(
        &mut self,
        rel_path: &str,
        next_tags: &[String],
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let store = self.tag_store().map_err(|e| e.to_string())?;
        if let Some(snapshot) = store
            .sync_file_tags(rel_path, next_tags)
            .map_err(|e| e.to_string())?
        {
            self.publish_tag_edit(snapshot, &[rel_path.to_owned()], cx);
        }
        Ok(())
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
        let canonical_root =
            dunce::canonicalize(root).map_err(|e| Failure::new("io_error", e.to_string()))?;
        let full = resolve_creatable_target(&canonical_root, &rel)?;
        if full.exists() && !overwrite {
            return Err(Failure::new(
                "already_exists",
                format!("目标 .base 文件已存在：{rel}（如需覆盖请传 overwrite=true）"),
            ));
        }
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).map_err(|e| Failure::new("io_error", e.to_string()))?;
        }

        let mut doc = BaseDocument::default_for_folder(source.as_ref().and_then(|s| s.folder.as_deref()));
        if let Some(src) = source {
            doc.source = src;
        }
        if !properties.is_empty() {
            doc.properties = properties;
        }
        if !views.is_empty() {
            doc.views = views;
            doc.active_view_id = doc.views.first().map(|v| v.id.clone());
        }
        let json = doc
            .to_json()
            .map_err(|e| Failure::new("serialize_error", e))?;
        fs::write(&full, &json).map_err(|e| Failure::new("write_failed", e.to_string()))?;

        if let Some(buf) = self.documents.open_buffer(&rel) {
            let _ = buf;
            self.edit_base_document(&rel, json.clone(), cx);
        }
        let _ = self.tree.reload_files(root);
        self.expand_ancestors(&rel);
        self.mark_database_dirty(cx);
        cx.notify();

        Ok(json!({
            "status": "ok",
            "path": rel,
            "view_count": doc.views.len(),
        }))
    }
}

fn serialize_document_row(
    row: &crate::database::model::DocumentRow,
    doc: &BaseDocument,
    group_key: Option<&str>,
) -> Value {
    let mut props = serde_json::Map::new();
    for (k, v) in &row.properties {
        let ty = doc.column_type(&ColumnKey::Property(k.clone()));
        let coerced = crate::database::model::coerce_cell_for_type(v, Some(ty));
        props.insert(k.clone(), cell_to_json(&coerced, ty));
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

fn cell_to_json(cell: &CellValue, _ty: PropertyType) -> Value {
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
        Value::Array(arr) => {
            let items = json_value_to_string_list(&Value::Array(arr.clone()));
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
    if !rel.to_ascii_lowercase().ends_with(".base") {
        return Err(Failure::new(
            "invalid_path",
            "数据库视图文件必须以 .base 结尾。",
        ));
    }
    Ok(rel)
}

fn resolve_creatable_target(canonical_root: &Path, rel: &str) -> Result<PathBuf, Failure> {
    let target = canonical_root.join(rel);
    if let Some(parent) = target.parent()
        && parent.exists()
    {
        let canonical_parent =
            dunce::canonicalize(parent).map_err(|e| Failure::new("io_error", e.to_string()))?;
        if !canonical_parent.starts_with(canonical_root) {
            return Err(Failure::new("invalid_path", "目标路径超出项目根目录。"));
        }
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}
