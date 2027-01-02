//! Commit card moves and source-scoped option renames across drafts, files and metadata.
use super::*;
use crate::database::model::PreparedSource;
use crate::database::pane::PaneMode;
use crate::database::query::SelectChange;

impl Workspace {
    pub(super) fn rename_database_option(
        &mut self,
        pane: &Entity<DatabasePane>,
        key: &str,
        old: &str,
        new: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let mut document = pane.read(cx).document().clone();
        if !document.rename_select_option(key, old, new) {
            return Ok(());
        }
        let schema = document.property_schema(key).unwrap().clone();
        let instant = match &pane.read(cx).mode {
            PaneMode::Instant { scope_key, .. } => Some((scope_key.clone(), document.to_json()?)),
            PaneMode::File(_) => None,
        };
        let source = PreparedSource::new(&document.source);
        let before = CellValue::Text(old.into());
        let after = CellValue::Text(new.into());
        let changes: Vec<_> = self
            .scan_database_rows()?
            .into_iter()
            .filter(|row| source.matches(row) && row.properties.get(key) == Some(&before))
            .map(|row| SelectChange {
                path: row.path,
                key: key.to_owned(),
                before: before.clone(),
                value: after.clone(),
            })
            .collect();
        self.commit_select_changes(
            &changes,
            std::slice::from_ref(&schema),
            instant
                .as_ref()
                .map(|(scope, json)| (scope.as_str(), json.as_str())),
            cx,
        )?;
        self.publish_project_schema(schema, cx);
        pane.update(cx, |pane, cx| {
            pane.document = document;
            pane.recompute_query();
            if let Some((_, json)) = instant {
                pane.last_synced_json = json;
            } else {
                pane.emit_document_change(cx);
            }
            cx.notify();
        });
        Ok(())
    }

    pub(super) fn commit_select_changes(
        &mut self,
        changes: &[SelectChange],
        schemas: &[PropertySchema],
        instant: Option<(&str, &str)>,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let project = self
            .projects
            .directory()
            .map(crate::model::Project::root_path);
        let db = match &project {
            Some(root) => storage::project_metadata_path(root),
            None => storage::loose_metadata_path().map_err(|e| e.to_string())?,
        };
        let mut files_to_write = Vec::new();
        let mut custom = Vec::new();
        for change in changes {
            let path = &change.path;
            if files::is_markdown(path)
                || (files::is_pdf(Path::new(path))
                    && folio_pdf::ops::is_standard_metadata_key(&change.key))
            {
                if let Some(open) = self.documents.open_key_for_row(path)
                    && let Some(buffer) = self.documents.open_buffer(open)
                    && (buffer.is_deleted() || buffer.conflict().is_some())
                {
                    return Err(format!(
                        "{path}：{}",
                        crate::i18n::tags::ERR_ANN_DOC_CONFLICT.get()
                    ));
                }
                files_to_write.push(change);
            } else {
                let full = match &project {
                    Some(root) => files::project_path(root, path).map_err(|e| e.to_string())?,
                    None => PathBuf::from(path),
                };
                if !full.is_file() {
                    return Err(crate::i18n::workspace::err_file_not_found(&full));
                }
                custom.push(change);
            }
        }

        let mut written = Vec::new();
        let result = (|| {
            for change in files_to_write {
                let SelectChange {
                    path,
                    key,
                    before,
                    value,
                } = change;
                if self
                    .write_database_properties(
                        path,
                        &[(key, value.clone())],
                        Some((key, before)),
                        cx,
                    )
                    .map_err(|err| format!("{path}：{err}"))?
                {
                    written.push(change);
                }
            }
            let schemas = if project.is_some() { schemas } else { &[] };
            store::commit_property_changes(&db, schemas, &custom, instant)
        })();
        if let Err(mut error) = result {
            for SelectChange {
                path,
                key,
                before,
                value,
            } in written.into_iter().rev()
            {
                if let Err(restore) = self.write_database_properties(
                    path,
                    &[(key, before.clone())],
                    Some((key, value)),
                    cx,
                ) {
                    error.push_str(&format!("；恢复 {path} 失败：{restore}"));
                }
            }
            self.mark_database_dirty(cx);
            return Err(error);
        }
        for change in custom {
            self.documents.keep_document(&change.path);
            self.mark_database_file_dirty(&change.path, cx);
        }
        Ok(())
    }
}
