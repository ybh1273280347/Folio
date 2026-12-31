use super::*;

impl Workspace {
    fn expand_history_paths(&self, requested: &[String]) -> Result<Vec<String>, Failure> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        let tree_files = self.tree.files();
        let tree_folders = self.tree.folders();

        for raw in requested {
            let trimmed = raw.trim().replace('\\', "/");
            let trimmed = trimmed.strip_prefix("./").unwrap_or(&trimmed);
            let folder_key = trimmed.trim_end_matches('/');
            if folder_key == "." {
                for file in tree_files {
                    if files::supports_history(Path::new(&file.path))
                        && seen.insert(file.path.clone())
                    {
                        out.push(file.path.clone());
                    }
                }
                continue;
            }
            if tree_folders.iter().any(|f| f == folder_key) {
                let prefix = format!("{folder_key}/");
                for file in tree_files.iter().filter(|f| f.path.starts_with(&prefix)) {
                    if files::supports_history(Path::new(&file.path))
                        && seen.insert(file.path.clone())
                    {
                        out.push(file.path.clone());
                    }
                }
                continue;
            }
            let normalized = normalize_rel_path(raw)?;
            if !files::supports_history(Path::new(&normalized)) {
                return Err(Failure::new(
                    "unsupported_file",
                    format!("文件类型不支持本地历史快照：{normalized}"),
                ));
            }
            if seen.insert(normalized.clone()) {
                out.push(normalized);
            }
        }
        Ok(out)
    }

    pub(super) fn execute_checkpoint(
        &mut self,
        database: &Path,
        root: &Path,
        current_session: &str,
        params: CheckpointParams,
        cx: &mut Context<Self>,
    ) -> Result<Value, Failure> {
        match params.action.trim() {
            "list" => {
                let limit = params.limit.unwrap_or(50).clamp(1, 200);
                let cursor = parse_cursor_i64(params.cursor.as_ref())?;
                let path_filter = match params.path.as_deref().filter(|p| !p.trim().is_empty()) {
                    Some(raw) => Some(normalize_rel_path(raw)?),
                    None => None,
                };
                let page = with_history_opt(database, |db| {
                    let Some(db) = db else {
                        return Ok(None);
                    };
                    db.list_checkpoints(path_filter.as_deref(), limit, cursor)
                        .map(Some)
                        .map_err(|e| Failure::new("history_query_failed", e.to_string()))
                })?;
                let Some(page) = page else {
                    return Ok(json!({
                        "status": "ok",
                        "action": "list",
                        "checkpoints": [],
                        "next_cursor": Value::Null,
                    }));
                };
                let checkpoints: Vec<Value> = page
                    .items
                    .into_iter()
                    .map(|cp| {
                        json!({
                            "ref": format!("cp:{}", cp.name),
                            "id": cp.id,
                            "name": cp.name,
                            "note": cp.note,
                            "created": cp.created,
                            "time": format_timestamp(cp.created),
                            "source": cp.source,
                            "pinned": cp.pinned,
                            "file_count": cp.file_count,
                            "paths": cp.paths,
                        })
                    })
                    .collect();
                Ok(json!({
                    "status": "ok",
                    "action": "list",
                    "checkpoints": checkpoints,
                    "next_cursor": page.next_cursor.map(|id| id.to_string()),
                }))
            }
            "get" => {
                let key = params
                    .name_or_id
                    .as_deref()
                    .or(params.name.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        Failure::new("invalid_request", "请提供检查点名称或编号 name_or_id。")
                    })?;
                let cp = with_history_opt(database, |db| {
                    let Some(db) = db else {
                        return Err(Failure::new("not_found", format!("未找到检查点：{key}")));
                    };
                    db.checkpoint(key)
                        .map_err(|e| Failure::new("history_query_failed", e.to_string()))?
                        .ok_or_else(|| Failure::new("not_found", format!("未找到检查点：{key}")))
                })?;
                let files: Vec<Value> = cp
                    .files
                    .into_iter()
                    .map(|f| {
                        json!({
                            "path": f.path,
                            "hash": f.hash,
                            "short_hash": short_hash(&f.hash),
                            "size": f.size,
                        })
                    })
                    .collect();
                Ok(json!({
                    "status": "ok",
                    "action": "get",
                    "ref": format!("cp:{}", cp.name),
                    "id": cp.id,
                    "name": cp.name,
                    "note": cp.note,
                    "created": cp.created,
                    "time": format_timestamp(cp.created),
                    "source": cp.source,
                    "pinned": cp.pinned,
                    "file_count": files.len(),
                    "files": files,
                }))
            }
            "create" => {
                let name = params
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| Failure::new("invalid_request", "创建检查点必须提供 name。"))?;
                let note = params.note.as_deref().unwrap_or("");
                let pinned = params.pinned.unwrap_or(true);

                let target_paths = if let Some(paths) = params.paths.as_deref()
                    && !paths.is_empty()
                {
                    self.expand_history_paths(paths)?
                } else if params.scope.as_deref() == Some("recent_turn") {
                    let latest = with_history_opt(database, |db| {
                        let Some(db) = db else {
                            return Err(Failure::new(
                                "not_found",
                                "当前会话还没有可归档的历史轮次修改。",
                            ));
                        };
                        let page = db
                            .list_turns(Some(current_session), 1, None)
                            .map_err(|e| Failure::new("history_query_failed", e.to_string()))?;
                        page.items.into_iter().next().ok_or_else(|| {
                            Failure::new("not_found", "当前会话还没有记录到 AI 修改轮次。")
                        })
                    })?;
                    latest
                        .paths
                        .into_iter()
                        .filter(|p| files::supports_history(Path::new(p)))
                        .collect()
                } else {
                    return Err(Failure::new(
                        "invalid_request",
                        "请提供要快照的 `paths`（文件或目录列表），或指定 `scope: \"recent_turn\"`。",
                    ));
                };

                if target_paths.is_empty() {
                    return Err(Failure::new(
                        "invalid_request",
                        "指定范围内没有支持本地历史的文本或 Markdown 文件。",
                    ));
                }
                if target_paths.len() > MAX_CHECKPOINT_FILES {
                    return Err(Failure::new(
                        "too_many_files",
                        format!(
                            "单个里程碑最多包含 {MAX_CHECKPOINT_FILES} 个文件（当前匹配 {} 个），请缩小范围。",
                            target_paths.len()
                        ),
                    ));
                }

                let mut unsaved_paths = Vec::new();
                let mut blocked_paths = Vec::new();
                let mut captured: Vec<(String, Vec<u8>)> = Vec::with_capacity(target_paths.len());
                let mut captured_from_draft = Vec::new();

                for path in &target_paths {
                    if let Some(buffer) = self.documents.open_buffer(path) {
                        if buffer.is_deleted() || buffer.conflict().is_some() {
                            blocked_paths.push(path.clone());
                            continue;
                        }
                        if buffer.is_dirty() {
                            if params.include_unsaved {
                                captured.push((path.clone(), buffer.text().as_bytes().to_vec()));
                                captured_from_draft.push(path.clone());
                            } else {
                                unsaved_paths.push(path.clone());
                            }
                            continue;
                        }
                    }
                    let doc = files::read_document(root, path).map_err(|e| {
                        Failure::new("file_unavailable", format!("读取 {path} 失败：{e}"))
                    })?;
                    captured.push((path.clone(), doc.text.into_bytes()));
                }

                if !blocked_paths.is_empty() {
                    return Err(Failure::new(
                        "conflict_or_deleted",
                        format!(
                            "以下文件存在外部冲突或已被删除，无法创建里程碑：{}",
                            blocked_paths.join(", ")
                        ),
                    )
                    .with_details(json!({ "blocked_paths": blocked_paths })));
                }
                if !unsaved_paths.is_empty() {
                    return Err(Failure::new(
                        "unsaved_drafts",
                        format!(
                            "以下文件在编辑器中有未保存草稿，请先保存，或显式传 include_unsaved: true 直接抓取草稿快照：{}",
                            unsaved_paths.join(", ")
                        ),
                    )
                    .with_details(json!({ "unsaved_paths": unsaved_paths })));
                }

                let detail = {
                    let file_inputs: Vec<CheckpointFileInput<'_>> = captured
                        .iter()
                        .map(|(path, bytes)| CheckpointFileInput {
                            path: path.as_str(),
                            content: bytes.as_slice(),
                        })
                        .collect();
                    folio_history::with_history(database, |db| {
                        db.create_checkpoint(&CheckpointInput {
                            name,
                            note,
                            source: "agent",
                            pinned,
                            files: file_inputs,
                        })
                    })
                    .map_err(|e| Failure::new("checkpoint_failed", e.to_string()))?
                };

                self.refresh_open_history_drawer_if_affected(&target_paths, cx);

                Ok(json!({
                    "status": "ok",
                    "action": "create",
                    "ref": format!("cp:{}", detail.name),
                    "id": detail.id,
                    "name": detail.name,
                    "note": detail.note,
                    "pinned": detail.pinned,
                    "source": detail.source,
                    "created": detail.created,
                    "time": format_timestamp(detail.created),
                    "file_count": detail.files.len(),
                    "paths": detail.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
                    "captured_from_draft": captured_from_draft,
                }))
            }
            "update" => {
                let key = params
                    .name_or_id
                    .as_deref()
                    .or(params.name.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        Failure::new("invalid_request", "请提供要修改的检查点 name_or_id。")
                    })?;
                let (updated, affected_paths) = {
                    with_history_opt(database, |db| {
                        let Some(db) = db else {
                            return Err(Failure::new("not_found", format!("未找到检查点：{key}")));
                        };
                        let existing = db
                            .checkpoint(key)
                            .map_err(|e| Failure::new("history_query_failed", e.to_string()))?
                            .ok_or_else(|| {
                                Failure::new("not_found", format!("未找到检查点：{key}"))
                            })?;
                        let next_name = params
                            .new_name
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(&existing.name);
                        let next_note = params.note.as_deref().unwrap_or(&existing.note);
                        let next_pinned = params.pinned.unwrap_or(existing.pinned);
                        let updated = db
                            .update_checkpoint(existing.id, next_name, next_note, next_pinned)
                            .map_err(|e| Failure::new("checkpoint_failed", e.to_string()))?;
                        let paths: Vec<String> =
                            updated.files.iter().map(|f| f.path.clone()).collect();
                        Ok((updated, paths))
                    })?
                };
                self.refresh_open_history_drawer_if_affected(&affected_paths, cx);
                Ok(json!({
                    "status": "ok",
                    "action": "update",
                    "ref": format!("cp:{}", updated.name),
                    "id": updated.id,
                    "name": updated.name,
                    "note": updated.note,
                    "pinned": updated.pinned,
                    "file_count": updated.files.len(),
                }))
            }
            "delete" => {
                let key = params
                    .name_or_id
                    .as_deref()
                    .or(params.name.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        Failure::new("invalid_request", "请提供要删除的检查点 name_or_id。")
                    })?;
                let (deleted_name, deleted_id, affected_paths) = {
                    with_history_opt(database, |db| {
                        let Some(db) = db else {
                            return Err(Failure::new("not_found", format!("未找到检查点：{key}")));
                        };
                        let existing = db
                            .checkpoint(key)
                            .map_err(|e| Failure::new("history_query_failed", e.to_string()))?
                            .ok_or_else(|| {
                                Failure::new("not_found", format!("未找到检查点：{key}"))
                            })?;
                        let paths: Vec<String> =
                            existing.files.iter().map(|f| f.path.clone()).collect();
                        db.delete_checkpoint(existing.id)
                            .map_err(|e| Failure::new("checkpoint_failed", e.to_string()))?;
                        Ok((existing.name, existing.id, paths))
                    })?
                };
                self.refresh_open_history_drawer_if_affected(&affected_paths, cx);
                Ok(json!({
                    "status": "ok",
                    "action": "delete",
                    "deleted": true,
                    "id": deleted_id,
                    "name": deleted_name,
                }))
            }
            other => Err(Failure::new(
                "invalid_request",
                format!("不支持的 checkpoint action：{other}（支持 create/list/get/update/delete）"),
            )),
        }
    }
}
