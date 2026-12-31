use super::*;

impl Workspace {
    pub(super) fn execute_restore(
        &mut self,
        database: &Path,
        root: &Path,
        current_session: &str,
        params: RestoreParams,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Value, Failure> {
        let mode_count = usize::from(params.files.is_some())
            + usize::from(params.checkpoint.is_some())
            + usize::from(params.turn.is_some());
        if mode_count != 1 {
            return Err(Failure::new(
                "invalid_request",
                "请在 `files`、`checkpoint`、`turn` 三种恢复目标中精确选择一种。",
            ));
        }

        struct PlannedRestore {
            path: String,
            target_ref: String,
            target: RestoreTarget,
            target_text: Option<String>,
            forced_expected_disk: Option<String>,
            pre_blocked: Option<String>,
            allow_recreate: bool,
        }

        let writer = turn_writer(database, params.turn.is_some())?;
        let plan: Vec<PlannedRestore> = with_history_opt(database, |db| {
            let Some(db) = db else {
                return Err(Failure::new("history_empty", "当前空间还没有本地历史记录。"));
            };
            let mut plan: Vec<PlannedRestore> = Vec::new();
            let mut seen = BTreeSet::new();

            if let Some(file_specs) = params.files {
                if file_specs.is_empty() || file_specs.len() > MAX_RESTORE_FILES {
                    return Err(Failure::new(
                        "invalid_request",
                        format!("`files` 必须包含 1 到 {MAX_RESTORE_FILES} 项。"),
                    ));
                }
                for spec in file_specs {
                    let path = normalize_rel_path(&spec.path)?;
                    if !seen.insert(path.clone()) {
                        return Err(Failure::new(
                            "invalid_request",
                            format!("恢复列表包含重复路径：{path}"),
                        ));
                    }
                    let rev_ref = RevisionRef::parse(&spec.rev)
                        .map_err(|e| Failure::new("invalid_revision", e.to_string()))?;
                    let resolved = db
                        .resolve_revision(&path, rev_ref)
                        .map_err(|e| Failure::new("revision_not_found", e.to_string()))?;
                    let text = db
                        .content_text(&resolved.hash)
                        .map_err(|e| Failure::new("content_unavailable", e.to_string()))?;
                    let label = canonical_ref(
                        resolved.entry_id,
                        resolved.checkpoint.as_deref(),
                        &resolved.hash,
                    );
                    plan.push(PlannedRestore {
                        path,
                        target_ref: format!("{} ({})", spec.rev.trim(), label),
                        target: RestoreTarget::Content(text.clone()),
                        target_text: Some(text),
                        forced_expected_disk: None,
                        pre_blocked: None,
                        allow_recreate: params.recreate_missing,
                    });
                }
            } else if let Some(cp_key) = params.checkpoint {
                let trimmed = cp_key
                    .trim()
                    .strip_prefix("cp:")
                    .or_else(|| cp_key.trim().strip_prefix("checkpoint:"))
                    .unwrap_or(cp_key.trim());
                let cp = db
                    .checkpoint(trimmed)
                    .map_err(|e| Failure::new("history_query_failed", e.to_string()))?
                    .ok_or_else(|| Failure::new("not_found", format!("未找到检查点：{trimmed}")))?;
                let subset: Option<BTreeSet<String>> = match params.paths {
                    Some(raw_list) if !raw_list.is_empty() => {
                        let mut set = BTreeSet::new();
                        for raw in raw_list {
                            set.insert(normalize_rel_path(&raw)?);
                        }
                        Some(set)
                    }
                    _ => None,
                };
                for file in cp.files {
                    if let Some(sub) = &subset
                        && !sub.contains(&file.path)
                    {
                        continue;
                    }
                    if plan.len() >= MAX_RESTORE_FILES {
                        return Err(Failure::new(
                            "too_many_files",
                            format!(
                                "单次最多恢复 {MAX_RESTORE_FILES} 个文件，请通过 `paths` 分批指定里程碑内的文件。"
                            ),
                        ));
                    }
                    let text = db
                        .content_text(&file.hash)
                        .map_err(|e| Failure::new("content_unavailable", e.to_string()))?;
                    plan.push(PlannedRestore {
                        path: file.path,
                        target_ref: format!("cp:{}", cp.name),
                        target: RestoreTarget::Content(text.clone()),
                        target_text: Some(text),
                        forced_expected_disk: None,
                        pre_blocked: None,
                        allow_recreate: params.recreate_missing,
                    });
                }
                if plan.is_empty() {
                    return Err(Failure::new(
                        "not_found",
                        "指定里程碑中没有匹配 `paths` 的文件。",
                    ));
                }
            } else if let Some(turn_spec) = params.turn {
                let (session, turn, _batch_id) = resolve_turn_target(
                    db,
                    turn_spec.session.as_deref(),
                    &turn_spec.turn,
                    current_session,
                )?;
                let subset: Option<BTreeSet<String>> = match turn_spec.paths {
                    Some(raw_list) if !raw_list.is_empty() => {
                        let mut set = BTreeSet::new();
                        for raw in raw_list {
                            set.insert(normalize_rel_path(&raw)?);
                        }
                        Some(set)
                    }
                    _ => None,
                };
                let segments = {
                    db.reconcile_turn(&session, &turn, root)
                        .map_err(|e| Failure::new("history_query_failed", e.to_string()))?;
                    db.segments(&session, &turn)
                        .map_err(|e| Failure::new("history_query_failed", e.to_string()))?
                };
                for seg in segments {
                    if let Some(sub) = &subset
                        && !sub.contains(&seg.path)
                    {
                        continue;
                    }
                    if plan.len() >= MAX_RESTORE_FILES {
                        return Err(Failure::new(
                            "too_many_files",
                            format!(
                                "单次最多撤回 {MAX_RESTORE_FILES} 个文件，请用 `paths` 分批处理。"
                            ),
                        ));
                    }
                    let (target, target_text, target_ref) = match &seg.before {
                        None => (
                            RestoreTarget::TrashCreated,
                            None,
                            format!("undo turn:{turn} (移入废纸篓)"),
                        ),
                        Some(before_hash) => {
                            let text = db
                                .content_text(before_hash)
                                .map_err(|e| Failure::new("content_unavailable", e.to_string()))?;
                            (
                                RestoreTarget::Content(text.clone()),
                                Some(text),
                                format!("undo turn:{turn} ({})", short_hash(before_hash)),
                            )
                        }
                    };
                    plan.push(PlannedRestore {
                        path: seg.path,
                        target_ref,
                        target,
                        target_text,
                        forced_expected_disk: Some(seg.after),
                        pre_blocked: seg
                            .conflict
                            .then(|| "写入交错、路径变化或记录未完成".to_owned()),
                        allow_recreate: false,
                    });
                }
                if plan.is_empty() {
                    return Err(Failure::new(
                        "not_found",
                        "该 AI 轮次没有记录到生效的文本修改。",
                    ));
                }
            }
            Ok(plan)
        })?;
        // apply_restore acquires the writer and then the connection again.
        drop(writer);

        let mut file_reports = Vec::with_capacity(plan.len());
        let mut ready_count = 0usize;
        let mut restored_count = 0usize;
        let mut already_matches_count = 0usize;
        let mut blocked_count = 0usize;
        let mut restored_paths = Vec::new();

        for item in plan {
            let disk_doc = match files::read_document(root, &item.path) {
                Ok(doc) => Ok(Some(doc)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(error),
            };
            let (current_text, current_revision) = match &disk_doc {
                Ok(Some(doc)) => (doc.text.as_str(), Some(doc.revision.clone())),
                Ok(None) | Err(_) => ("", None),
            };
            let stats = match &item.target_text {
                Some(target_text) => compute_diff_stats(current_text, target_text),
                None => compute_diff_stats(current_text, ""),
            };
            let action_label = match (&item.target, current_revision.is_none()) {
                (RestoreTarget::TrashCreated, _) => "trash_created",
                (RestoreTarget::Content(_), true) if item.allow_recreate => "recreate",
                (RestoreTarget::Content(_), _) => "restore",
            };

            if let Some(reason) = item.pre_blocked {
                blocked_count += 1;
                file_reports.push(json!({
                    "path": item.path,
                    "action": action_label,
                    "target_ref": item.target_ref,
                    "status": "blocked",
                    "reason": reason,
                    "current_revision": current_revision,
                    "added_lines": stats.added_lines,
                    "removed_lines": stats.removed_lines,
                    "hunks": stats.hunks,
                }));
                continue;
            }

            // Compute guard (honoring `expected_revisions` from confirmation preview when provided).
            let expected_override = params
                .expected_revisions
                .as_ref()
                .and_then(|map| map.get(&item.path));

            enum GuardOwned {
                StrictDisk(String),
                CreateMissing,
            }

            let guard_owned = if let Some(forced) = item.forced_expected_disk {
                GuardOwned::StrictDisk(forced)
            } else if let Some(expected_opt) = expected_override {
                match expected_opt {
                    Some(exp_rev) => GuardOwned::StrictDisk(exp_rev.clone()),
                    None if item.allow_recreate => GuardOwned::CreateMissing,
                    None => GuardOwned::StrictDisk(String::new()),
                }
            } else {
                match &current_revision {
                    Some(rev) => GuardOwned::StrictDisk(rev.clone()),
                    None if item.allow_recreate => GuardOwned::CreateMissing,
                    None => GuardOwned::StrictDisk(String::new()),
                }
            };

            let guard = match &guard_owned {
                GuardOwned::StrictDisk(rev) => RestoreGuard::StrictDisk {
                    expected_disk_revision: rev.as_str(),
                },
                GuardOwned::CreateMissing => RestoreGuard::CreateMissing,
            };

            if params.dry_run {
                let target_rev = item.target.revision();
                match self.preflight_restore(&item.path, database, target_rev.as_deref(), guard) {
                    RestorePreflight::Ready { .. } => {
                        ready_count += 1;
                        file_reports.push(json!({
                            "path": item.path,
                            "action": action_label,
                            "target_ref": item.target_ref,
                            "status": "ready",
                            "current_revision": current_revision,
                            "added_lines": stats.added_lines,
                            "removed_lines": stats.removed_lines,
                            "hunks": stats.hunks,
                        }));
                    }
                    RestorePreflight::AlreadyMatches => {
                        already_matches_count += 1;
                        file_reports.push(json!({
                            "path": item.path,
                            "action": action_label,
                            "target_ref": item.target_ref,
                            "status": "already_matches",
                            "current_revision": current_revision,
                            "added_lines": 0,
                            "removed_lines": 0,
                            "hunks": 0,
                        }));
                    }
                    RestorePreflight::Blocked(reason) => {
                        blocked_count += 1;
                        file_reports.push(json!({
                            "path": item.path,
                            "action": action_label,
                            "target_ref": item.target_ref,
                            "status": "blocked",
                            "reason": reason.message(),
                            "current_revision": current_revision,
                            "added_lines": stats.added_lines,
                            "removed_lines": stats.removed_lines,
                            "hunks": stats.hunks,
                        }));
                    }
                }
            } else {
                let path = item.path;
                let outcome = self.apply_restore(
                    RestoreRequest {
                        path: &path,
                        database,
                        target: item.target,
                        guard,
                    },
                    window,
                    cx,
                );
                match outcome {
                    Ok(RestoreOutcome::Restored) => {
                        restored_count += 1;
                        restored_paths.push(path.clone());
                        file_reports.push(json!({
                            "path": path,
                            "action": action_label,
                            "target_ref": item.target_ref,
                            "status": "restored",
                            "added_lines": stats.added_lines,
                            "removed_lines": stats.removed_lines,
                            "hunks": stats.hunks,
                        }));
                    }
                    Ok(RestoreOutcome::AlreadyMatches) => {
                        already_matches_count += 1;
                        file_reports.push(json!({
                            "path": path,
                            "action": action_label,
                            "target_ref": item.target_ref,
                            "status": "already_matches",
                            "added_lines": 0,
                            "removed_lines": 0,
                            "hunks": 0,
                        }));
                    }
                    Ok(RestoreOutcome::Blocked(reason)) => {
                        blocked_count += 1;
                        file_reports.push(json!({
                            "path": path,
                            "action": action_label,
                            "target_ref": item.target_ref,
                            "status": "blocked",
                            "reason": reason.message(),
                        }));
                    }
                    Err(error) => {
                        blocked_count += 1;
                        file_reports.push(json!({
                            "path": path,
                            "action": action_label,
                            "target_ref": item.target_ref,
                            "status": "blocked",
                            "reason": error.to_string(),
                        }));
                    }
                }
            }
        }

        if !params.dry_run && !restored_paths.is_empty() {
            self.refresh_open_history_drawer_if_affected(&restored_paths, cx);
        }

        let status = if blocked_count == 0 {
            "ok"
        } else if (params.dry_run && (ready_count > 0 || already_matches_count > 0))
            || (!params.dry_run && (restored_count > 0 || already_matches_count > 0))
        {
            "partial"
        } else {
            "error"
        };

        let mut out = json!({
            "status": status,
            "dry_run": params.dry_run,
            "ready_count": ready_count,
            "restored_count": restored_count,
            "already_matches_count": already_matches_count,
            "blocked_count": blocked_count,
            "files": file_reports,
        });
        if status == "error" {
            out["error"] = json!({
                "code": "restore_blocked",
                "message": "所有目标文件均被安全护栏阻止恢复，请查看 files 中的 reason。",
                "retryable": false,
            });
        }
        Ok(out)
    }
}
