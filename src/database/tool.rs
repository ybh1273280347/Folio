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

use super::super::Workspace;
use crate::{
    ai::{WorkspaceToolAction, WorkspaceToolRequest},
    database::{
        model::{
            BaseDocument, BaseSource, BaseView, CellValue, ColumnKey, FilterCondition,
            FilterGroup, FilterLogic, PropertySchema, SortRule,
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
                cx,
            ),
            DatabaseToolRequest::GetProperties { paths } => {
                self.tool_database_get_properties(&paths, cx)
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
        cx: &mut Context<Self>,
    ) -> Result<Value, Failure> {
        let mut doc = if let Some(raw_base) = base_path {
            let rel = normalize_base_rel_path(raw_base)?;
            let full = files::project_path(root, &rel)
                .map_err(|e| Failure::new("not_found", e.to_string()))?;
            let text = if let Some((_, buf)) = self.documents.open_buffer_at(&full) {
                if buf.is_deleted() {
                    return Err(Failure::new("file_deleted", "数据库视图文件已被删除。"));
                }
                buf.text().to_owned()
            } else {
                files::read_document_at(&full)
                    .map_err(|e| Failure::new("read_failed", e.to_string()))?.text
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
            .scan_database_rows(cx)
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

        let result = execute_query(&rows, &doc, &view, search, &std::collections::BTreeMap::new());
        let serialized_rows: Vec<_> = result.groups.iter()
            .flat_map(|group| group.row_indices.iter().map(move |&idx| (idx, group.key.as_str())))
            .take(limit)
            .map(|(idx, group)| serialize_document_row(&rows[idx], &doc, Some(group)))
            .collect();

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
        &mut self,
        paths: &[String],
        cx: &mut Context<Self>,
    ) -> Result<Value, Failure> {
        let rows = self
            .scan_database_rows(cx)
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
        if self.documents.open_buffer(&rel).is_some_and(|buffer| buffer.is_deleted()) {
            return Err(Failure::new("file_deleted", "数据库视图文件已被删除。"));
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
        let write_error = |error: io::Error| Failure::new("write_failed", error.to_string());
        if overwrite && full.exists() {
            let open = self.documents.open_buffer_at(&full);
            let revision = if let Some((_, buffer)) = open {
                if buffer.is_dirty() || buffer.is_deleted() || buffer.conflict().is_some() {
                    return Err(Failure::new("document_conflict", "请先处理已打开 .base 文件的草稿或冲突。"));
                }
                buffer.saved().revision.clone()
            } else {
                files::read_document_at(&full).map_err(write_error)?.revision
            };
            let saved = files::save_document_at(&full, &json, &revision).map_err(write_error)?
                .map_err(|_| Failure::new("document_changed", "磁盘文件已变化，请重新读取后再试。"))?;
            if let Some((key, _)) = open {
                let key = key.to_owned();
                self.replace_saved_base_document(&key, saved, cx);
            }
        } else {
            fs::create_dir_all(full.parent().expect(".base file has a parent")).map_err(write_error)?;
            let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&full)
                .map_err(|error| {
                    if error.kind() == io::ErrorKind::AlreadyExists {
                        Failure::new("already_exists", format!("目标 .base 文件已存在：{rel}（如需覆盖请传 overwrite=true）"))
                    } else {
                        write_error(error)
                    }
                })?;
            file.write_all(json.as_bytes()).map_err(write_error)?;
        }
        self.tree.reload_files(root).map_err(|e| Failure::new("refresh_failed", e.to_string()))?;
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
        props.insert(k.clone(), cell_to_json(&coerced));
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
