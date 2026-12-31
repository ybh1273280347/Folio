//! Workspace AI tool handlers for Folio local history (`folio_history_*`).
//!
//! Exposes Git-like version inspection, diffing, searching, milestone checkpoints,
//! and guarded restoration on top of `folio_history` and `workspace::documents::restore`.

use super::{
    ToolProjectError,
    super::{
        Workspace,
        documents::{
            RestoreGuard, RestoreOutcome, RestorePreflight, RestoreRequest, RestoreTarget,
        },
    },
};
use crate::{
    ai::{WorkspaceToolAction, WorkspaceToolRequest},
    files, storage,
};
use chrono::{DateTime, Local, NaiveDate, TimeZone, Utc};
use folio_history::{
    BatchFilter, CheckpointFileInput, CheckpointInput, History, RevisionKind, RevisionRef,
    SearchScope,
};
use gpui_kit::{AppContext, Context, Window};
use regex::RegexBuilder;
use serde::Deserialize;
use serde_json::{Value, json};
use similar::{ChangeTag, DiffTag, TextDiff};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io,
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const DEFAULT_LOG_LIMIT: usize = 20;
const MAX_LOG_LIMIT: usize = 100;
const DEFAULT_SHOW_LINES: usize = 200;
const MAX_SHOW_LINES: usize = 500;
const DEFAULT_DIFF_CONTEXT: usize = 3;
const MAX_DIFF_CONTEXT: usize = 20;
const DEFAULT_DIFF_MAX_CHARS: usize = 12_000;
const MAX_DIFF_MAX_CHARS: usize = 40_000;
const DEFAULT_SEARCH_LIMIT: usize = 30;
const MAX_SEARCH_LIMIT: usize = 200;
const MAX_CHECKPOINT_FILES: usize = 200;
const MAX_RESTORE_FILES: usize = 50;

#[derive(Debug)]
struct Failure {
    code: &'static str,
    message: String,
    details: Option<Value>,
}

impl Failure {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: None,
        }
    }

    fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    fn result(self) -> Value {
        let mut obj = json!({
            "status": "error",
            "error": {
                "code": self.code,
                "message": self.message,
                "retryable": false,
            }
        });
        if let Some(details) = self.details {
            obj["details"] = details;
        }
        obj
    }
}

fn project_failure(error: ToolProjectError) -> Failure {
    let (code, message) = error.channel_details(
        (
            "directory_workspace_required",
            "需要打开项目目录或默认空间才能使用本地历史工具。",
        ),
        "活动项目已切换，请重试。",
    );
    Failure::new(code, message)
}

#[derive(Clone, Debug)]
struct OpenBufferInfo {
    dirty: bool,
    deleted: bool,
    conflict: bool,
    draft_text: String,
    draft_revision: String,
}

#[derive(Clone, Debug)]
struct ResolvedFileContent {
    text: String,
    missing: bool,
    label: String,
    meta: Value,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DiffStats {
    added_lines: usize,
    removed_lines: usize,
    hunks: usize,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
enum HistoryOperation {
    Log {
        #[serde(default)]
        params: LogParams,
    },
    Show {
        params: ShowParams,
    },
    Diff {
        #[serde(default)]
        params: DiffParams,
    },
    Search {
        params: SearchParams,
    },
    Checkpoint {
        params: CheckpointParams,
    },
    Restore {
        params: RestoreParams,
    },
}

#[derive(Debug, Default, Deserialize)]
struct LogParams {
    path: Option<String>,
    path_prefix: Option<String>,
    #[serde(default)]
    sources: Vec<String>,
    session: Option<String>,
    #[serde(default)]
    turns_only: bool,
    since: Option<Value>,
    until: Option<Value>,
    limit: Option<usize>,
    cursor: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct ShowParams {
    rev: String,
    path: Option<String>,
    session: Option<String>,
    start_line: Option<usize>,
    end_line: Option<usize>,
    #[serde(default = "default_true")]
    include_stat: bool,
}

#[derive(Debug, Default, Deserialize)]
struct DiffParams {
    path: Option<String>,
    from: Option<String>,
    to: Option<String>,
    batch_id: Option<i64>,
    session: Option<String>,
    turn: Option<String>,
    stat_only: Option<bool>,
    context_lines: Option<usize>,
    max_chars: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct SearchParams {
    query: String,
    #[serde(default)]
    regex: bool,
    #[serde(default)]
    case_sensitive: bool,
    path: Option<String>,
    path_prefix: Option<String>,
    #[serde(default)]
    sources: Vec<String>,
    since: Option<Value>,
    until: Option<Value>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct CheckpointParams {
    action: String,
    name: Option<String>,
    name_or_id: Option<String>,
    new_name: Option<String>,
    note: Option<String>,
    pinned: Option<bool>,
    paths: Option<Vec<String>>,
    scope: Option<String>,
    #[serde(default)]
    include_unsaved: bool,
    path: Option<String>,
    limit: Option<usize>,
    cursor: Option<Value>,
}

#[derive(Debug, Deserialize)]
struct RestoreFileSpec {
    path: String,
    rev: String,
}

#[derive(Debug, Deserialize)]
struct RestoreTurnSpec {
    session: Option<String>,
    turn: String,
    paths: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
struct RestoreParams {
    files: Option<Vec<RestoreFileSpec>>,
    checkpoint: Option<String>,
    paths: Option<Vec<String>>,
    turn: Option<RestoreTurnSpec>,
    #[serde(default)]
    dry_run: bool,
    #[serde(default)]
    recreate_missing: bool,
    expected_revisions: Option<HashMap<String, Option<String>>>,
}

fn default_true() -> bool {
    true
}

fn normalize_rel_path(raw: &str) -> Result<String, Failure> {
    let trimmed = raw.trim().replace('\\', "/");
    let trimmed = trimmed.strip_prefix("./").unwrap_or(&trimmed);
    if trimmed.is_empty()
        || trimmed.starts_with('/')
        || trimmed.ends_with('/')
        || trimmed.chars().any(|ch| ch.is_control())
    {
        return Err(Failure::new(
            "invalid_path",
            format!("无效的项目相对文件路径：{raw}"),
        ));
    }
    let path = Path::new(trimmed);
    if path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(Failure::new(
            "invalid_path",
            format!("文件路径不能越出当前项目目录：{raw}"),
        ));
    }
    Ok(trimmed.to_owned())
}

fn normalize_prefix(raw: &str) -> Result<Option<String>, Failure> {
    let trimmed = raw.trim().replace('\\', "/");
    let trimmed = trimmed.strip_prefix("./").unwrap_or(&trimmed);
    let trimmed = trimmed.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return Ok(None);
    }
    if trimmed.starts_with('/') || trimmed.chars().any(|ch| ch.is_control()) {
        return Err(Failure::new(
            "invalid_path",
            format!("无效的目录前缀：{raw}"),
        ));
    }
    let path = Path::new(trimmed);
    if path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(Failure::new(
            "invalid_path",
            format!("目录前缀不能越出当前项目目录：{raw}"),
        ));
    }
    Ok(Some(trimmed.to_owned()))
}

fn parse_time_bound(value: Option<&Value>, is_until: bool) -> Result<Option<i64>, Failure> {
    let Some(value) = value else {
        return Ok(None);
    };
    if let Some(secs) = value.as_i64() {
        return Ok(Some(secs));
    }
    let Some(text) = value.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
        return Err(Failure::new(
            "invalid_request",
            "时间参数必须为 Unix 秒数或 ISO-8601 日期/时间字符串。",
        ));
    };
    if let Ok(secs) = text.parse::<i64>() {
        return Ok(Some(secs));
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(text) {
        return Ok(Some(dt.timestamp()));
    }
    if let Ok(date) = NaiveDate::parse_from_str(text, "%Y-%m-%d") {
        let naive = if is_until {
            date.and_hms_opt(23, 59, 59)
        } else {
            date.and_hms_opt(0, 0, 0)
        }
        .expect("valid day boundary");
        let ts = Local
            .from_local_datetime(&naive)
            .earliest()
            .map(|dt| dt.timestamp())
            .unwrap_or_else(|| Utc.from_utc_datetime(&naive).timestamp());
        return Ok(Some(ts));
    }
    Err(Failure::new(
        "invalid_request",
        format!("无法解析时间参数：{text}（支持 Unix 秒数、YYYY-MM-DD 或 RFC3339）"),
    ))
}

fn parse_cursor_i64(value: Option<&Value>) -> Result<Option<i64>, Failure> {
    let Some(value) = value else {
        return Ok(None);
    };
    if let Some(id) = value.as_i64() {
        return Ok(Some(id));
    }
    if let Some(text) = value.as_str().map(str::trim) {
        if text.is_empty() {
            return Ok(None);
        }
        if let Ok(id) = text.parse::<i64>() {
            return Ok(Some(id));
        }
    }
    Err(Failure::new("invalid_request", "无效的分页游标 cursor。"))
}

fn parse_cursor_usize(value: Option<&Value>) -> Result<usize, Failure> {
    let Some(value) = value else {
        return Ok(0);
    };
    if let Some(n) = value.as_u64() {
        return Ok(n as usize);
    }
    if let Some(text) = value.as_str().map(str::trim) {
        if text.is_empty() {
            return Ok(0);
        }
        if let Ok(n) = text.parse::<usize>() {
            return Ok(n);
        }
    }
    Err(Failure::new("invalid_request", "无效的分页游标 cursor。"))
}

fn short_hash(hash: &str) -> &str {
    &hash[..hash.len().min(8)]
}

fn format_timestamp(epoch: i64) -> String {
    DateTime::from_timestamp(epoch, 0)
        .map(|utc| utc.with_timezone(&Local).to_rfc3339())
        .unwrap_or_else(|| epoch.to_string())
}

fn canonical_ref(entry_id: Option<i64>, checkpoint: Option<&str>, hash: &str) -> String {
    if let Some(id) = entry_id {
        format!("entry:{id}")
    } else if let Some(cp) = checkpoint {
        format!("cp:{cp}")
    } else {
        short_hash(hash).to_owned()
    }
}

fn revision_kind_label(kind: RevisionKind) -> &'static str {
    match kind {
        RevisionKind::Snapshot => "snapshot",
        RevisionKind::InterruptedBefore => "interrupted_before",
        RevisionKind::GapBefore => "gap_before",
        RevisionKind::Baseline => "baseline",
    }
}

fn resolve_session_filter<'a>(
    spec: Option<&'a str>,
    current_session: &'a str,
) -> Option<&'a str> {
    let trimmed = spec.map(str::trim).filter(|s| !s.is_empty())?;
    if trimmed.eq_ignore_ascii_case("current") {
        Some(current_session)
    } else {
        Some(trimmed)
    }
}

fn compute_diff_stats(old: &str, new: &str) -> DiffStats {
    if old == new {
        return DiffStats::default();
    }
    let diff = TextDiff::configure()
        .timeout(Duration::from_millis(200))
        .diff_lines(old, new);
    let hunks = diff
        .ops()
        .iter()
        .filter(|op| op.tag() != DiffTag::Equal)
        .count();
    let mut added_lines = 0usize;
    let mut removed_lines = 0usize;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => added_lines += 1,
            ChangeTag::Delete => removed_lines += 1,
            ChangeTag::Equal => {}
        }
    }
    DiffStats {
        added_lines,
        removed_lines,
        hunks,
    }
}

fn build_unified_diff(
    old_label: &str,
    new_label: &str,
    old: &str,
    new: &str,
    context_lines: usize,
    max_chars: usize,
) -> (DiffStats, String, bool) {
    if old == new {
        return (DiffStats::default(), String::new(), false);
    }
    let diff = TextDiff::configure()
        .timeout(Duration::from_millis(200))
        .diff_lines(old, new);
    let hunks = diff
        .ops()
        .iter()
        .filter(|op| op.tag() != DiffTag::Equal)
        .count();
    let mut added_lines = 0usize;
    let mut removed_lines = 0usize;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => added_lines += 1,
            ChangeTag::Delete => removed_lines += 1,
            ChangeTag::Equal => {}
        }
    }
    let stats = DiffStats {
        added_lines,
        removed_lines,
        hunks,
    };
    let rendered = diff
        .unified_diff()
        .context_radius(context_lines)
        .header(old_label, new_label)
        .to_string();
    let mut out = String::new();
    let mut count = 0usize;
    let mut truncated = false;
    for ch in rendered.chars() {
        if count >= max_chars {
            truncated = true;
            break;
        }
        out.push(ch);
        count += 1;
    }
    if truncated {
        out.push_str("\n... [diff truncated]");
    }
    (stats, out, truncated)
}

fn with_history_opt<T>(
    database: &Path,
    op: impl FnOnce(Option<&mut History>) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let mut op = Some(op);
    let mut outcome: Option<Result<T, Failure>> = None;
    let found = folio_history::with_history_if_exists(database, |db| {
        outcome = Some((op.take().expect("op called once"))(Some(db)));
        Ok(())
    })
    .map_err(|e| Failure::new("history_unavailable", e.to_string()))?;
    if found.is_some() {
        outcome.expect("pooled history callback executed")
    } else {
        (op.take().expect("op called once"))(None)
    }
}

fn resolve_file_content(
    db: Option<&History>,
    root: &Path,
    open_buffers: &HashMap<String, OpenBufferInfo>,
    path: &str,
    spec: &str,
) -> Result<ResolvedFileContent, Failure> {
    let trimmed = spec.trim();
    if trimmed.eq_ignore_ascii_case("WORKTREE") || trimmed.eq_ignore_ascii_case("CURRENT") {
        let open = open_buffers.get(path);
        return match files::read_document(root, path) {
            Ok(doc) => Ok(ResolvedFileContent {
                text: doc.text,
                missing: false,
                label: format!("WORKTREE:{path}"),
                meta: json!({
                    "kind": "worktree",
                    "hash": doc.revision,
                    "short_hash": short_hash(&doc.revision),
                    "has_unsaved_draft": open.is_some_and(|b| b.dirty),
                    "has_conflict": open.is_some_and(|b| b.conflict),
                }),
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(ResolvedFileContent {
                text: String::new(),
                missing: true,
                label: format!("WORKTREE:{path} (deleted)"),
                meta: json!({
                    "kind": "worktree",
                    "missing": true,
                    "has_unsaved_draft": open.is_some_and(|b| b.dirty),
                }),
            }),
            Err(error) => Err(Failure::new("io_error", error.to_string())),
        };
    }
    if trimmed.eq_ignore_ascii_case("DRAFT") {
        let Some(open) = open_buffers.get(path) else {
            return Err(Failure::new(
                "draft_not_open",
                format!("文件 {path} 当前未在编辑器中打开，没有可读取的 DRAFT 草稿（请改用 WORKTREE 或历史引用）。"),
            ));
        };
        return Ok(ResolvedFileContent {
            text: open.draft_text.clone(),
            missing: false,
            label: format!("DRAFT:{path}"),
            meta: json!({
                "kind": "draft",
                "hash": open.draft_revision,
                "short_hash": short_hash(&open.draft_revision),
                "dirty": open.dirty,
                "conflict": open.conflict,
                "deleted_on_disk": open.deleted,
            }),
        });
    }

    let Some(db) = db else {
        return Err(Failure::new(
            "history_empty",
            format!("当前空间还没有本地历史记录，无法解析引用 {trimmed}。"),
        ));
    };
    let reference =
        RevisionRef::parse(trimmed).map_err(|e| Failure::new("invalid_revision", e.to_string()))?;
    let resolved = db
        .resolve_revision(path, reference)
        .map_err(|e| Failure::new("revision_not_found", e.to_string()))?;
    let text = db
        .content_text(&resolved.hash)
        .map_err(|e| Failure::new("content_unavailable", e.to_string()))?;
    let canon = canonical_ref(
        resolved.entry_id,
        resolved.checkpoint.as_deref(),
        &resolved.hash,
    );
    Ok(ResolvedFileContent {
        text,
        missing: false,
        label: format!("{canon}:{path}"),
        meta: json!({
            "kind": "history",
            "ref": canon,
            "hash": resolved.hash,
            "short_hash": short_hash(&resolved.hash),
            "started": resolved.started,
            "time": resolved.started.map(format_timestamp),
            "source": resolved.source,
            "entry_id": resolved.entry_id,
            "batch_id": resolved.batch_id,
            "checkpoint": resolved.checkpoint,
            "interrupted": resolved.interrupted,
        }),
    })
}

fn resolve_turn_target(
    db: &History,
    session_spec: Option<&str>,
    turn_spec: &str,
    current_session: &str,
) -> Result<(String, String, i64), Failure> {
    let trimmed = turn_spec.trim();
    if let Some(batch_str) = trimmed.strip_prefix("batch:") {
        let batch_id = batch_str
            .parse::<i64>()
            .map_err(|_| Failure::new("invalid_request", format!("无效的批次编号：{trimmed}")))?;
        let detail = db
            .batch_detail(batch_id)
            .map_err(|e| Failure::new("history_query_failed", e.to_string()))?
            .ok_or_else(|| Failure::new("not_found", format!("未找到批次 batch:{batch_id}")))?;
        let (Some(session), Some(turn)) = (detail.session, detail.turn) else {
            return Err(Failure::new(
                "invalid_request",
                format!("批次 batch:{batch_id} 不是 AI 对话轮次（source={}）。", detail.source),
            ));
        };
        return Ok((session, turn, batch_id));
    }
    let session = resolve_session_filter(session_spec, current_session).unwrap_or(current_session);
    if trimmed.eq_ignore_ascii_case("latest") {
        let page = db
            .list_turns(Some(session), 1, None)
            .map_err(|e| Failure::new("history_query_failed", e.to_string()))?;
        let Some(latest) = page.items.into_iter().next() else {
            return Err(Failure::new(
                "not_found",
                "指定会话还没有记录到 AI 文本修改轮次。",
            ));
        };
        return Ok((latest.session, latest.turn, latest.batch_id));
    }
    let page = db
        .list_turns(Some(session), 200, None)
        .map_err(|e| Failure::new("history_query_failed", e.to_string()))?;
    if let Some(found) = page.items.into_iter().find(|t| t.turn == trimmed) {
        return Ok((found.session, found.turn, found.batch_id));
    }
    Ok((session.to_owned(), trimmed.to_owned(), 0))
}

fn slice_text_lines(text: &str, start_line: usize, end_line: usize) -> Value {
    let lines: Vec<&str> = text.lines().collect();
    let total_lines = lines.len();
    if total_lines == 0 || start_line > total_lines {
        return json!({
            "total_lines": total_lines,
            "start_line": start_line,
            "end_line": start_line.saturating_sub(1),
            "truncated": false,
            "text": "",
        });
    }
    let clamped_end = end_line.min(total_lines);
    json!({
        "total_lines": total_lines,
        "start_line": start_line,
        "end_line": clamped_end,
        "truncated": clamped_end < total_lines,
        "text": lines[start_line - 1..clamped_end].join("\n"),
    })
}

fn execute_log(
    database: &Path,
    root: &Path,
    open_buffers: &HashMap<String, OpenBufferInfo>,
    current_session: &str,
    params: LogParams,
) -> Result<Value, Failure> {
    let limit = params
        .limit
        .unwrap_or(DEFAULT_LOG_LIMIT)
        .clamp(1, MAX_LOG_LIMIT);
    let since = parse_time_bound(params.since.as_ref(), false)?;
    let until = parse_time_bound(params.until.as_ref(), true)?;
    with_history_opt(database, |db| {
        execute_log_with_db(db.as_deref(), root, open_buffers, current_session, params, limit, since, until)
    })
}

#[allow(clippy::too_many_arguments)]
fn execute_log_with_db(
    db: Option<&History>,
    root: &Path,
    open_buffers: &HashMap<String, OpenBufferInfo>,
    current_session: &str,
    params: LogParams,
    limit: usize,
    since: Option<i64>,
    until: Option<i64>,
) -> Result<Value, Failure> {

    if let Some(raw_path) = params.path.as_deref().filter(|p| !p.trim().is_empty())
        && !params.turns_only
    {
        let path = normalize_rel_path(raw_path)?;
        let offset = parse_cursor_usize(params.cursor.as_ref())?;
        let open = open_buffers.get(&path);
        let worktree_disk = match files::read_document(root, &path) {
            Ok(doc) => Some(doc.revision),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(Failure::new("io_error", error.to_string())),
        };

        let Some(db) = db else {
            return Ok(json!({
                "status": "ok",
                "mode": "file_timeline",
                "path": path,
                "worktree_status": {
                    "disk_exists": worktree_disk.is_some(),
                    "worktree_revision": worktree_disk.as_deref().map(short_hash),
                    "head_revision": Value::Null,
                    "matches_head": false,
                    "has_unsaved_draft": open.is_some_and(|b| b.dirty),
                    "has_conflict": open.is_some_and(|b| b.conflict),
                    "deleted_in_editor": open.is_some_and(|b| b.deleted),
                },
                "total_revisions": 0,
                "revisions": [],
                "pinned_only_checkpoints": [],
                "next_cursor": Value::Null,
            }));
        };

        let timeline = db
            .timeline(&path)
            .map_err(|e| Failure::new("history_query_failed", e.to_string()))?;
        let head_hash = timeline.first().map(|r| r.hash.clone());

        // Map checkpoints pointing to this file in ONE SQL query (no N+1 lookups).
        let mut cp_by_hash: HashMap<String, Vec<String>> = HashMap::new();
        let mut all_cp_for_file: Vec<(String, String, i64, String, bool)> = Vec::new();
        let file_cps = db
            .file_checkpoints(&path, 200)
            .map_err(|e| Failure::new("history_query_failed", e.to_string()))?;
        for cp in file_cps {
            cp_by_hash
                .entry(cp.hash.clone())
                .or_default()
                .push(cp.name.clone());
            all_cp_for_file.push((cp.name, cp.hash, cp.created, cp.note, cp.pinned));
        }
        let timeline_hashes: BTreeSet<&str> = timeline.iter().map(|r| r.hash.as_str()).collect();
        let pinned_only_checkpoints: Vec<Value> = all_cp_for_file
            .into_iter()
            .filter(|(_, hash, _, _, _)| !timeline_hashes.contains(hash.as_str()))
            .map(|(name, hash, created, note, pinned)| {
                json!({
                    "ref": format!("cp:{name}"),
                    "name": name,
                    "note": note,
                    "pinned": pinned,
                    "created": created,
                    "time": format_timestamp(created),
                    "hash": hash,
                    "short_hash": short_hash(&hash),
                })
            })
            .collect();

        // Filter timeline entries by optional source/time while preserving exact HEAD~N offsets!
        let filtered: Vec<(usize, &folio_history::Revision)> = timeline
            .iter()
            .enumerate()
            .filter(|(_, rev)| {
                if !params.sources.is_empty() && !params.sources.iter().any(|s| s == &rev.source) {
                    return false;
                }
                if let Some(s) = since
                    && rev.started < s
                {
                    return false;
                }
                if let Some(u) = until
                    && rev.started > u
                {
                    return false;
                }
                true
            })
            .collect();

        let total = filtered.len();
        let page_slice = if offset >= total {
            &[][..]
        } else {
            &filtered[offset..(offset + limit).min(total)]
        };
        let next_cursor = (offset + page_slice.len() < total).then(|| (offset + page_slice.len()).to_string());

        let revisions: Vec<Value> = page_slice
            .iter()
            .map(|(idx, rev)| {
                let offset_ref = if *idx == 0 {
                    "HEAD".to_owned()
                } else {
                    format!("HEAD~{idx}")
                };
                let cps = cp_by_hash.get(&rev.hash).cloned().unwrap_or_default();
                let canon = canonical_ref(rev.entry_id, cps.first().map(String::as_str), &rev.hash);
                json!({
                    "offset_ref": offset_ref,
                    "ref": canon,
                    "entry_id": rev.entry_id,
                    "batch_id": rev.batch_id,
                    "started": rev.started,
                    "time": format_timestamp(rev.started),
                    "source": rev.source,
                    "kind": revision_kind_label(rev.kind),
                    "hash": rev.hash,
                    "short_hash": short_hash(&rev.hash),
                    "checkpoints": cps,
                })
            })
            .collect();

        let matches_head = worktree_disk.is_some() && worktree_disk == head_hash;
        return Ok(json!({
            "status": "ok",
            "mode": "file_timeline",
            "path": path,
            "worktree_status": {
                "disk_exists": worktree_disk.is_some(),
                "worktree_revision": worktree_disk.as_deref().map(short_hash),
                "head_revision": head_hash.as_deref().map(short_hash),
                "matches_head": matches_head,
                "has_unsaved_draft": open.is_some_and(|b| b.dirty),
                "draft_differs_from_disk": open.is_some_and(|b| b.dirty && worktree_disk.as_deref() != Some(b.draft_revision.as_str())),
                "has_conflict": open.is_some_and(|b| b.conflict),
                "deleted_in_editor": open.is_some_and(|b| b.deleted),
            },
            "total_revisions": total,
            "revisions": revisions,
            "pinned_only_checkpoints": pinned_only_checkpoints,
            "next_cursor": next_cursor,
        }));
    }

    let cursor_id = parse_cursor_i64(params.cursor.as_ref())?;
    let session_filter = resolve_session_filter(params.session.as_deref(), current_session);

    let Some(db) = db else {
        return Ok(if params.turns_only {
            json!({ "status": "ok", "mode": "turns", "turns": [], "next_cursor": Value::Null })
        } else {
            json!({ "status": "ok", "mode": "batches", "batches": [], "next_cursor": Value::Null })
        });
    };

    if params.turns_only {
        let page = db
            .list_turns(session_filter, limit, cursor_id)
            .map_err(|e| Failure::new("history_query_failed", e.to_string()))?;
        let turns: Vec<Value> = page
            .items
            .into_iter()
            .map(|t| {
                json!({
                    "ref": format!("batch:{}", t.batch_id),
                    "batch_id": t.batch_id,
                    "session": t.session,
                    "turn": t.turn,
                    "started": t.started,
                    "time": format_timestamp(t.started),
                    "file_count": t.file_count,
                    "paths": t.paths,
                })
            })
            .collect();
        return Ok(json!({
            "status": "ok",
            "mode": "turns",
            "turns": turns,
            "next_cursor": page.next_cursor.map(|id| id.to_string()),
        }));
    }

    let path_prefix = match params.path_prefix.as_deref() {
        Some(raw) => normalize_prefix(raw)?,
        None => None,
    };
    let page = db
        .list_batches(&BatchFilter {
            path: None,
            path_prefix,
            sources: params.sources,
            session: session_filter.map(str::to_owned),
            since,
            until,
            limit,
            before_batch_id: cursor_id,
        })
        .map_err(|e| Failure::new("history_query_failed", e.to_string()))?;
    let batches: Vec<Value> = page
        .items
        .into_iter()
        .map(|b| {
            json!({
                "ref": format!("batch:{}", b.id),
                "batch_id": b.id,
                "source": b.source,
                "started": b.started,
                "time": format_timestamp(b.started),
                "session": b.session,
                "turn": b.turn,
                "file_count": b.file_count,
                "paths": b.paths,
            })
        })
        .collect();
    Ok(json!({
        "status": "ok",
        "mode": "batches",
        "batches": batches,
        "next_cursor": page.next_cursor.map(|id| id.to_string()),
    }))
}

fn execute_show(
    database: &Path,
    root: &Path,
    open_buffers: &HashMap<String, OpenBufferInfo>,
    current_session: &str,
    params: ShowParams,
) -> Result<Value, Failure> {
    let rev = params.rev.trim().to_owned();
    if rev.is_empty() {
        return Err(Failure::new("invalid_request", "rev 不能为空。"));
    }
    with_history_opt(database, |db| {
        execute_show_with_db(db, root, open_buffers, current_session, params, &rev)
    })
}

fn execute_show_with_db(
    db: Option<&mut History>,
    root: &Path,
    open_buffers: &HashMap<String, OpenBufferInfo>,
    current_session: &str,
    params: ShowParams,
    rev: &str,
) -> Result<Value, Failure> {
    if let Some(raw_path) = params.path.as_deref().filter(|p| !p.trim().is_empty()) {
        let path = normalize_rel_path(raw_path)?;
        let resolved = resolve_file_content(db.as_deref(), root, open_buffers, &path, rev)?;
        if resolved.missing {
            return Err(Failure::new(
                "file_not_found",
                format!("工作区中不存在文件：{path}"),
            ));
        }
        let start_line = params.start_line.unwrap_or(1).max(1);
        let default_end = start_line.saturating_add(DEFAULT_SHOW_LINES - 1);
        let requested_end = params.end_line.unwrap_or(default_end);
        if requested_end < start_line {
            return Err(Failure::new(
                "invalid_request",
                "end_line 不能小于 start_line。",
            ));
        }
        let clamped_end = requested_end.min(start_line.saturating_add(MAX_SHOW_LINES - 1));
        let slice = slice_text_lines(&resolved.text, start_line, clamped_end);
        return Ok(json!({
            "status": "ok",
            "mode": "file",
            "path": path,
            "rev": rev,
            "resolved": resolved.meta,
            "total_lines": slice["total_lines"],
            "start_line": slice["start_line"],
            "end_line": slice["end_line"],
            "truncated": slice["truncated"],
            "text": slice["text"],
        }));
    }

    let Some(db) = db else {
        return Err(Failure::new("history_empty", "当前空间还没有本地历史记录。"));
    };

    if let Some(batch_str) = rev.strip_prefix("batch:") {
        let batch_id = batch_str
            .parse::<i64>()
            .map_err(|_| Failure::new("invalid_revision", format!("无效的批次引用：{rev}")))?;
        let detail = db
            .batch_detail(batch_id)
            .map_err(|e| Failure::new("history_query_failed", e.to_string()))?
            .ok_or_else(|| Failure::new("not_found", format!("未找到批次 batch:{batch_id}")))?;
        let mut entries = Vec::with_capacity(detail.entries.len());
        for entry in detail.entries {
            let stats = if params.include_stat {
                let old = if entry.created || entry.before.is_empty() {
                    String::new()
                } else {
                    db.content_text(&entry.before).unwrap_or_default()
                };
                let new = db.content_text(&entry.after).unwrap_or_default();
                Some(compute_diff_stats(&old, &new))
            } else {
                None
            };
            entries.push(json!({
                "entry_id": entry.id,
                "ref": format!("entry:{}", entry.id),
                "path": entry.path,
                "original_path": entry.original_path,
                "created": entry.created,
                "interrupted": entry.interrupted,
                "before_short": if entry.before.is_empty() { Value::Null } else { json!(short_hash(&entry.before)) },
                "after_short": short_hash(&entry.after),
                "added_lines": stats.map(|s| s.added_lines),
                "removed_lines": stats.map(|s| s.removed_lines),
                "hunks": stats.map(|s| s.hunks),
            }));
        }
        return Ok(json!({
            "status": "ok",
            "mode": "batch",
            "ref": format!("batch:{}", detail.id),
            "batch_id": detail.id,
            "source": detail.source,
            "started": detail.started,
            "time": format_timestamp(detail.started),
            "session": detail.session,
            "turn": detail.turn,
            "entries": entries,
        }));
    }

    if let Some(cp_name) = rev
        .strip_prefix("cp:")
        .or_else(|| rev.strip_prefix("checkpoint:"))
    {
        let cp = db
            .checkpoint(cp_name.trim())
            .map_err(|e| Failure::new("history_query_failed", e.to_string()))?
            .ok_or_else(|| Failure::new("not_found", format!("未找到检查点：{cp_name}")))?;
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
        return Ok(json!({
            "status": "ok",
            "mode": "checkpoint",
            "ref": format!("cp:{}", cp.name),
            "id": cp.id,
            "name": cp.name,
            "note": cp.note,
            "source": cp.source,
            "pinned": cp.pinned,
            "created": cp.created,
            "time": format_timestamp(cp.created),
            "file_count": files.len(),
            "files": files,
        }));
    }

    if let Some(turn_spec) = rev.strip_prefix("turn:") {
        let (session, turn, batch_id) =
            resolve_turn_target(db, params.session.as_deref(), turn_spec, current_session)?;
        let segments = {
            let _guard = folio_history::WRITER.lock().unwrap();
            db.reconcile_turn(&session, &turn, root)
                .map_err(|e| Failure::new("history_query_failed", e.to_string()))?;
            db.segments(&session, &turn)
                .map_err(|e| Failure::new("history_query_failed", e.to_string()))?
        };
        let mut files = Vec::with_capacity(segments.len());
        for seg in segments {
            let stats = if params.include_stat {
                let old = seg
                    .before
                    .as_deref()
                    .and_then(|h| db.content_text(h).ok())
                    .unwrap_or_default();
                let new = db.content_text(&seg.after).unwrap_or_default();
                Some(compute_diff_stats(&old, &new))
            } else {
                None
            };
            files.push(json!({
                "path": seg.path,
                "created": seg.before.is_none(),
                "conflict": seg.conflict,
                "before_short": seg.before.as_deref().map(short_hash),
                "after_short": short_hash(&seg.after),
                "added_lines": stats.map(|s| s.added_lines),
                "removed_lines": stats.map(|s| s.removed_lines),
                "hunks": stats.map(|s| s.hunks),
            }));
        }
        return Ok(json!({
            "status": "ok",
            "mode": "turn",
            "session": session,
            "turn": turn,
            "batch_id": (batch_id > 0).then_some(batch_id),
            "file_count": files.len(),
            "files": files,
        }));
    }

    Err(Failure::new(
        "invalid_request",
        format!(
            "查看具体文件历史内容（如 `{rev}`）请同时传入 `path`；不传 `path` 时仅支持 `batch:<id>`、`cp:<name>` 或 `turn:<id|latest>`。"
        ),
    ))
}

fn execute_diff(
    database: &Path,
    root: &Path,
    open_buffers: &HashMap<String, OpenBufferInfo>,
    current_session: &str,
    params: DiffParams,
) -> Result<Value, Failure> {
    let context_lines = params
        .context_lines
        .unwrap_or(DEFAULT_DIFF_CONTEXT)
        .min(MAX_DIFF_CONTEXT);
    let max_chars = params
        .max_chars
        .unwrap_or(DEFAULT_DIFF_MAX_CHARS)
        .clamp(500, MAX_DIFF_MAX_CHARS);
    let path_filter = match params.path.as_deref().filter(|p| !p.trim().is_empty()) {
        Some(raw) => Some(normalize_rel_path(raw)?),
        None => None,
    };

    with_history_opt(database, |db| {
        execute_diff_with_db(
            db,
            root,
            open_buffers,
            current_session,
            params,
            context_lines,
            max_chars,
            path_filter,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn execute_diff_with_db(
    mut db: Option<&mut History>,
    root: &Path,
    open_buffers: &HashMap<String, OpenBufferInfo>,
    current_session: &str,
    params: DiffParams,
    context_lines: usize,
    max_chars: usize,
    path_filter: Option<String>,
) -> Result<Value, Failure> {
    // Mode A: Batch or Turn diff
    if params.batch_id.is_some() || params.turn.is_some() {
        let Some(db) = db.as_deref_mut() else {
            return Err(Failure::new("history_empty", "当前空间还没有本地历史记录。"));
        };
        let mut pairs: Vec<(String, String, String, String, String, bool)> = Vec::new();
        let header_meta = if let Some(batch_id) = params.batch_id {
            let detail = db
                .batch_detail(batch_id)
                .map_err(|e| Failure::new("history_query_failed", e.to_string()))?
                .ok_or_else(|| Failure::new("not_found", format!("未找到批次 batch:{batch_id}")))?;
            // Collapse multiple entries of the same file within one batch to net before -> after.
            let mut by_path: BTreeMap<String, (String, String, bool)> = BTreeMap::new();
            for entry in detail.entries {
                if let Some(filter) = path_filter.as_deref()
                    && entry.path != filter
                {
                    continue;
                }
                by_path
                    .entry(entry.path.clone())
                    .and_modify(|item| {
                        item.1 = entry.after.clone();
                    })
                    .or_insert_with(|| {
                        let before = if entry.created {
                            String::new()
                        } else {
                            entry.before.clone()
                        };
                        (before, entry.after.clone(), entry.created)
                    });
            }
            for (path, (before_h, after_h, created)) in by_path {
                let old = if before_h.is_empty() {
                    String::new()
                } else {
                    db.content_text(&before_h).unwrap_or_default()
                };
                let new = db.content_text(&after_h).unwrap_or_default();
                pairs.push((
                    path.clone(),
                    format!("a/{path}"),
                    format!("b/{path}"),
                    old,
                    new,
                    created,
                ));
            }
            json!({
                "mode": "batch_diff",
                "batch_id": detail.id,
                "source": detail.source,
                "started": detail.started,
                "time": format_timestamp(detail.started),
            })
        } else {
            let turn_spec = params.turn.as_deref().unwrap_or("latest");
            let (session, turn, batch_id) =
                resolve_turn_target(db, params.session.as_deref(), turn_spec, current_session)?;
            let segments = {
                let _guard = folio_history::WRITER.lock().unwrap();
                db.reconcile_turn(&session, &turn, root)
                    .map_err(|e| Failure::new("history_query_failed", e.to_string()))?;
                db.segments(&session, &turn)
                    .map_err(|e| Failure::new("history_query_failed", e.to_string()))?
            };
            for seg in segments {
                if let Some(filter) = path_filter.as_deref()
                    && seg.path != filter
                {
                    continue;
                }
                let old = seg
                    .before
                    .as_deref()
                    .and_then(|h| db.content_text(h).ok())
                    .unwrap_or_default();
                let new = db.content_text(&seg.after).unwrap_or_default();
                pairs.push((
                    seg.path.clone(),
                    format!("a/{}", seg.path),
                    format!("b/{}", seg.path),
                    old,
                    new,
                    seg.before.is_none(),
                ));
            }
            json!({
                "mode": "turn_diff",
                "session": session,
                "turn": turn,
                "batch_id": (batch_id > 0).then_some(batch_id),
            })
        };

        let stat_only = params
            .stat_only
            .unwrap_or_else(|| pairs.len() > 1 && path_filter.is_none());
        return Ok(render_multi_file_diff(
            header_meta,
            pairs,
            stat_only,
            context_lines,
            max_chars,
        ));
    }

    // Mode B: Multi-file checkpoint diff when `path` is omitted and `from` is a checkpoint
    if path_filter.is_none()
        && let Some(from_spec) = params.from.as_deref()
        && let Some(cp_name) = from_spec
            .trim()
            .strip_prefix("cp:")
            .or_else(|| from_spec.trim().strip_prefix("checkpoint:"))
    {
        let Some(db) = db.as_deref() else {
            return Err(Failure::new("history_empty", "当前空间还没有本地历史记录。"));
        };
        let from_cp = db
            .checkpoint(cp_name.trim())
            .map_err(|e| Failure::new("history_query_failed", e.to_string()))?
            .ok_or_else(|| Failure::new("not_found", format!("未找到检查点：{cp_name}")))?;
        let to_spec = params.to.as_deref().unwrap_or("WORKTREE").trim();
        let to_cp = to_spec
            .strip_prefix("cp:")
            .or_else(|| to_spec.strip_prefix("checkpoint:"))
            .map(|name| {
                db.checkpoint(name.trim())
                    .map_err(|e| Failure::new("history_query_failed", e.to_string()))?
                    .ok_or_else(|| Failure::new("not_found", format!("未找到检查点：{name}")))
            })
            .transpose()?;

        let mut all_paths: BTreeSet<String> =
            from_cp.files.iter().map(|f| f.path.clone()).collect();
        if let Some(cp) = &to_cp {
            for f in &cp.files {
                all_paths.insert(f.path.clone());
            }
        }
        let from_map: HashMap<&str, &str> = from_cp
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.hash.as_str()))
            .collect();
        let to_map: HashMap<&str, &str> = to_cp
            .as_ref()
            .map(|cp| {
                cp.files
                    .iter()
                    .map(|f| (f.path.as_str(), f.hash.as_str()))
                    .collect()
            })
            .unwrap_or_default();

        let stat_only = params.stat_only.unwrap_or(all_paths.len() > 1);
        let mut remaining_chars = max_chars;
        let mut files_out = Vec::with_capacity(all_paths.len());
        let mut total_added = 0usize;
        let mut total_removed = 0usize;
        let mut changed_files = 0usize;

        for path in all_paths {
            let from_text = from_map
                .get(path.as_str())
                .map(|h| db.content_text(h).unwrap_or_default());
            let (to_text, to_missing) = if to_cp.is_some() {
                match to_map.get(path.as_str()) {
                    Some(h) => (Some(db.content_text(h).unwrap_or_default()), false),
                    None => (None, true),
                }
            } else {
                let resolved = resolve_file_content(Some(db), root, open_buffers, &path, to_spec)?;
                if resolved.missing {
                    (None, true)
                } else {
                    (Some(resolved.text), false)
                }
            };

            let file_status = match (&from_text, &to_text, to_missing) {
                (None, Some(_), _) => "added_in_target",
                (Some(_), None, true) => "deleted_in_target",
                (Some(a), Some(b), _) if a == b => "unchanged",
                _ => "modified",
            };
            let old_s = from_text.as_deref().unwrap_or("");
            let new_s = to_text.as_deref().unwrap_or("");
            let (stats, diff_text, truncated) = if stat_only || file_status == "unchanged" {
                (compute_diff_stats(old_s, new_s), String::new(), false)
            } else if remaining_chars > 0 {
                let (st, text, trunc) = build_unified_diff(
                    &format!("cp:{}:{path}", from_cp.name),
                    &format!("{to_spec}:{path}"),
                    old_s,
                    new_s,
                    context_lines,
                    remaining_chars,
                );
                remaining_chars = remaining_chars.saturating_sub(text.chars().count());
                (st, text, trunc)
            } else {
                (compute_diff_stats(old_s, new_s), String::new(), true)
            };
            if file_status != "unchanged" {
                changed_files += 1;
            }
            total_added += stats.added_lines;
            total_removed += stats.removed_lines;
            let mut item = json!({
                "path": path,
                "status": file_status,
                "added_lines": stats.added_lines,
                "removed_lines": stats.removed_lines,
                "hunks": stats.hunks,
            });
            if !stat_only && file_status != "unchanged" {
                item["diff"] = json!(diff_text);
                item["truncated"] = json!(truncated);
            }
            files_out.push(item);
        }

        return Ok(json!({
            "status": "ok",
            "mode": "checkpoint_diff",
            "from": format!("cp:{}", from_cp.name),
            "to": to_spec,
            "stat_only": stat_only,
            "changed_files": changed_files,
            "total_added_lines": total_added,
            "total_removed_lines": total_removed,
            "files": files_out,
        }));
    }

    // Mode C: Single file diff
    let Some(path) = path_filter else {
        return Err(Failure::new(
            "invalid_request",
            "请提供 `path`（单文件对比）、`batch_id` / `turn`（批次或轮次对比），或以 `from: \"cp:<名称>\"` 对比里程碑。",
        ));
    };

    let (from_spec, to_spec) = match (params.from.as_deref(), params.to.as_deref()) {
        (Some(f), Some(t)) => (f.trim().to_owned(), t.trim().to_owned()),
        (Some(f), None) => (f.trim().to_owned(), "WORKTREE".to_owned()),
        (None, Some(t)) => ("HEAD".to_owned(), t.trim().to_owned()),
        (None, None) => {
            // Smart Git-like default: compare HEAD vs WORKTREE if modified, else HEAD vs DRAFT if dirty, else HEAD~1 vs HEAD.
            let head_hash = db
                .as_deref()
                .and_then(|d| d.resolve_revision(&path, RevisionRef::TimelineOffset(0)).ok())
                .map(|r| r.hash);
            let disk_hash = files::read_document(root, &path).ok().map(|d| d.revision);
            let open = open_buffers.get(&path);
            if head_hash.is_some() && disk_hash != head_hash {
                ("HEAD".to_owned(), "WORKTREE".to_owned())
            } else if open.is_some_and(|b| b.dirty) {
                ("HEAD".to_owned(), "DRAFT".to_owned())
            } else {
                ("HEAD~1".to_owned(), "HEAD".to_owned())
            }
        }
    };

    let from_content = resolve_file_content(db.as_deref(), root, open_buffers, &path, &from_spec)?;
    let to_content = resolve_file_content(db.as_deref(), root, open_buffers, &path, &to_spec)?;
    let stat_only = params.stat_only.unwrap_or(false);
    let (stats, diff_text, truncated) = if stat_only {
        (
            compute_diff_stats(&from_content.text, &to_content.text),
            String::new(),
            false,
        )
    } else {
        build_unified_diff(
            &from_content.label,
            &to_content.label,
            &from_content.text,
            &to_content.text,
            context_lines,
            max_chars,
        )
    };
    let identical = !from_content.missing
        && !to_content.missing
        && from_content.text == to_content.text;

    let mut out = json!({
        "status": "ok",
        "mode": "file_diff",
        "path": path,
        "from": from_spec,
        "to": to_spec,
        "from_meta": from_content.meta,
        "to_meta": to_content.meta,
        "identical": identical,
        "added_lines": stats.added_lines,
        "removed_lines": stats.removed_lines,
        "hunks": stats.hunks,
    });
    if !stat_only {
        out["diff"] = json!(diff_text);
        out["truncated"] = json!(truncated);
    }
    Ok(out)
}

fn render_multi_file_diff(
    mut header: Value,
    pairs: Vec<(String, String, String, String, String, bool)>,
    stat_only: bool,
    context_lines: usize,
    max_chars: usize,
) -> Value {
    let mut remaining_chars = max_chars;
    let mut files = Vec::with_capacity(pairs.len());
    let mut total_added = 0usize;
    let mut total_removed = 0usize;

    for (path, old_label, new_label, old, new, created) in pairs {
        let (stats, diff_text, truncated) = if stat_only || old == new {
            (compute_diff_stats(&old, &new), String::new(), false)
        } else if remaining_chars > 0 {
            let (st, text, trunc) =
                build_unified_diff(&old_label, &new_label, &old, &new, context_lines, remaining_chars);
            remaining_chars = remaining_chars.saturating_sub(text.chars().count());
            (st, text, trunc)
        } else {
            (compute_diff_stats(&old, &new), String::new(), true)
        };
        total_added += stats.added_lines;
        total_removed += stats.removed_lines;
        let mut item = json!({
            "path": path,
            "created": created,
            "added_lines": stats.added_lines,
            "removed_lines": stats.removed_lines,
            "hunks": stats.hunks,
        });
        if !stat_only && old != new {
            item["diff"] = json!(diff_text);
            item["truncated"] = json!(truncated);
        }
        files.push(item);
    }

    if let Some(obj) = header.as_object_mut() {
        obj.insert("status".into(), json!("ok"));
        obj.insert("stat_only".into(), json!(stat_only));
        obj.insert("file_count".into(), json!(files.len()));
        obj.insert("total_added_lines".into(), json!(total_added));
        obj.insert("total_removed_lines".into(), json!(total_removed));
        obj.insert("files".into(), json!(files));
    }
    header
}

fn execute_search_bg(
    database: &Path,
    params: SearchParams,
    cancelled: &AtomicBool,
) -> Result<Value, Failure> {
    if cancelled.load(Ordering::Relaxed) {
        return Err(Failure::new("cancelled", "操作已取消。"));
    }
    if params.query.is_empty() {
        return Err(Failure::new("invalid_request", "搜索关键词 query 不能为空。"));
    }
    let path = match params.path.as_deref().filter(|p| !p.trim().is_empty()) {
        Some(raw) => Some(normalize_rel_path(raw)?),
        None => None,
    };
    let path_prefix = match params.path_prefix.as_deref() {
        Some(raw) => normalize_prefix(raw)?,
        None => None,
    };
    let since = parse_time_bound(params.since.as_ref(), false)?;
    let until = parse_time_bound(params.until.as_ref(), true)?;
    let limit = params
        .limit
        .unwrap_or(DEFAULT_SEARCH_LIMIT)
        .clamp(1, MAX_SEARCH_LIMIT);

    let compiled_regex = if params.regex {
        let re = RegexBuilder::new(&params.query)
            .case_insensitive(!params.case_sensitive)
            .size_limit(2 * 1024 * 1024)
            .build()
            .map_err(|e| Failure::new("invalid_regex", format!("正则表达式无效：{e}")))?;
        Some(re)
    } else {
        None
    };

    let scope = SearchScope {
        path,
        path_prefix,
        sources: params.sources,
        since,
        until,
    };

    let result = with_history_opt(database, |db| {
        let Some(db) = db else {
            return Ok(folio_history::SearchResult {
                matches: Vec::new(),
                scanned_snapshots: 0,
                truncated: false,
            });
        };
        if let Some(re) = &compiled_regex {
            db.search_lines_with(&scope, limit, |line| {
                !cancelled.load(Ordering::Relaxed) && re.is_match(line)
            })
        } else {
            db.search_text_with_cancel(&scope, &params.query, params.case_sensitive, limit, || {
                cancelled.load(Ordering::Relaxed)
            })
        }
        .map_err(|e| Failure::new("history_query_failed", e.to_string()))
    })?;

    if cancelled.load(Ordering::Relaxed) {
        return Err(Failure::new("cancelled", "操作已取消。"));
    }

    let matches: Vec<Value> = result
        .matches
        .into_iter()
        .map(|m| {
            let rev = canonical_ref(m.entry_id, m.checkpoint.as_deref(), &m.hash);
            json!({
                "path": m.path,
                "rev": rev,
                "hash": m.hash,
                "short_hash": short_hash(&m.hash),
                "entry_id": m.entry_id,
                "batch_id": m.batch_id,
                "checkpoint": m.checkpoint,
                "started": m.started,
                "time": format_timestamp(m.started),
                "source": m.source,
                "line_number": m.line_number,
                "line_text": m.line_text,
            })
        })
        .collect();

    Ok(json!({
        "status": "ok",
        "query": params.query,
        "regex": params.regex,
        "matches": matches,
        "scanned_snapshots": result.scanned_snapshots,
        "truncated": result.truncated,
    }))
}

impl Workspace {
    pub(super) fn history_request(
        &mut self,
        request: &WorkspaceToolRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if request.action == WorkspaceToolAction::Cancel {
            if let Some(token) = self.tool_requests.history_requests.remove(&request.id) {
                token.store(true, Ordering::Relaxed);
            }
            return;
        }
        let operation: HistoryOperation = match serde_json::from_value(request.arguments.clone()) {
            Ok(op) => op,
            Err(error) => {
                self.ai.read(cx).respond_workspace_tool(
                    request,
                    Failure::new("invalid_request", error.to_string()).result(),
                );
                return;
            }
        };

        let (project_id, root) = match self.tool_project(request) {
            Ok(active) => (active.project.id.clone(), active.root),
            Err(error) => {
                self.ai
                    .read(cx)
                    .respond_workspace_tool(request, project_failure(error).result());
                return;
            }
        };
        let database = match storage::history_path(Some(&project_id)) {
            Ok(path) => path,
            Err(error) => {
                self.ai.read(cx).respond_workspace_tool(
                    request,
                    Failure::new("history_unavailable", error.to_string()).result(),
                );
                return;
            }
        };

        match operation {
            HistoryOperation::Search { params } => {
                self.start_history_search(request, database, params, cx);
            }
            HistoryOperation::Log { params } => {
                let open_buffers = match params.path.as_deref().filter(|p| !p.trim().is_empty()) {
                    Some(raw) if !params.turns_only => self.snapshot_open_buffers(Some(raw)),
                    _ => HashMap::new(),
                };
                let payload = execute_log(&database, &root, &open_buffers, &request.session_id, params)
                    .unwrap_or_else(Failure::result);
                self.ai.read(cx).respond_workspace_tool(request, payload);
            }
            HistoryOperation::Show { params } => {
                let open_buffers = match params.path.as_deref().filter(|p| !p.trim().is_empty()) {
                    Some(raw) => self.snapshot_open_buffers(Some(raw)),
                    None => HashMap::new(),
                };
                let payload = execute_show(&database, &root, &open_buffers, &request.session_id, params)
                    .unwrap_or_else(Failure::result);
                self.ai.read(cx).respond_workspace_tool(request, payload);
            }
            HistoryOperation::Diff { params } => {
                let target_path = params.path.as_deref().filter(|p| !p.trim().is_empty());
                let open_buffers = if params.batch_id.is_some() || params.turn.is_some() {
                    HashMap::new()
                } else {
                    self.snapshot_open_buffers(target_path)
                };
                let payload = execute_diff(&database, &root, &open_buffers, &request.session_id, params)
                    .unwrap_or_else(Failure::result);
                self.ai.read(cx).respond_workspace_tool(request, payload);
            }
            HistoryOperation::Checkpoint { params } => {
                let payload = self
                    .execute_checkpoint(&database, &root, &request.session_id, params, cx)
                    .unwrap_or_else(Failure::result);
                self.ai.read(cx).respond_workspace_tool(request, payload);
            }
            HistoryOperation::Restore { params } => {
                let payload = self
                    .execute_restore(&database, &root, &request.session_id, params, window, cx)
                    .unwrap_or_else(Failure::result);
                self.ai.read(cx).respond_workspace_tool(request, payload);
            }
        }
    }

    fn snapshot_open_buffers(&self, only_path: Option<&str>) -> HashMap<String, OpenBufferInfo> {
        let normalized_target = only_path.and_then(|raw| normalize_rel_path(raw).ok());
        self.documents
            .open_buffers()
            .filter(|(path, _)| {
                normalized_target
                    .as_deref()
                    .is_none_or(|target| *path == target)
            })
            .map(|(path, buffer)| {
                let dirty = buffer.is_dirty();
                let draft_text = buffer.text().to_owned();
                // Clean buffers already have their exact SHA-256 cached in `saved().revision`.
                let draft_revision = if dirty {
                    files::sha256_hex(draft_text.as_bytes())
                } else {
                    buffer.saved().revision.clone()
                };
                (
                    path.to_owned(),
                    OpenBufferInfo {
                        dirty,
                        deleted: buffer.is_deleted(),
                        conflict: buffer.conflict().is_some(),
                        draft_text,
                        draft_revision,
                    },
                )
            })
            .collect()
    }

    fn refresh_open_history_drawer_if_affected(
        &mut self,
        affected_paths: &[String],
        cx: &mut Context<Self>,
    ) {
        let Some(drawer_path) = self.documents.history_drawer_path() else {
            return;
        };
        if affected_paths.is_empty() || affected_paths.iter().any(|p| p == drawer_path) {
            let _ = self.refresh_history_versions(None, cx);
        }
    }

    fn start_history_search(
        &mut self,
        request: &WorkspaceToolRequest,
        database: PathBuf,
        params: SearchParams,
        cx: &mut Context<Self>,
    ) {
        let cancelled = Arc::new(AtomicBool::new(false));
        if let Some(previous) = self
            .tool_requests
            .history_requests
            .insert(request.id.clone(), cancelled.clone())
        {
            previous.store(true, Ordering::Relaxed);
        }
        let worker_cancelled = cancelled.clone();
        let task = cx.background_spawn(async move {
            execute_search_bg(&database, params, &worker_cancelled)
        });
        let request = request.clone();
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |app, cx| {
                if !app.tool_requests.finish_history_request(&request.id, &cancelled) {
                    return;
                }
                let payload = if cancelled.load(Ordering::Relaxed) {
                    json!({
                        "status": "cancelled",
                        "error": { "code": "cancelled", "message": "操作已取消。" }
                    })
                } else {
                    app.tool_project(&request)
                        .map_err(project_failure)
                        .and(outcome)
                        .unwrap_or_else(Failure::result)
                };
                app.ai.read(cx).respond_workspace_tool(&request, payload);
            });
        })
        .detach();
    }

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

    fn execute_checkpoint(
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
                    let _guard = folio_history::WRITER.lock().unwrap();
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
                    let _guard = folio_history::WRITER.lock().unwrap();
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
                    let _guard = folio_history::WRITER.lock().unwrap();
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

    fn execute_restore(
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

        // Release the pooled DB guard BEFORE calling `self.apply_restore` to avoid re-entrant pool locking.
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
                    let _guard = folio_history::WRITER.lock().unwrap();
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

#[cfg(test)]
mod tests {
    use super::*;
    use folio_history::Source;
    use std::fs;
    use tempfile::tempdir;

    fn seed_history() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempdir().unwrap();
        let root = dir.path().join("project");
        fs::create_dir_all(root.join("notes")).unwrap();
        let db_path = dir.path().join("history.sqlite3");

        fs::write(root.join("notes/a.md"), "line 1\nline 2\nline 3\n").unwrap();
        let mut db = History::open(&db_path).unwrap();
        let id1 = db
            .prepare("notes/a.md", Source::Save, b"line 1\nold 2\n", b"line 1\nline 2\n")
            .unwrap();
        db.finish(id1).unwrap();
        let id2 = db
            .prepare(
                "notes/a.md",
                Source::Agent {
                    session: "s1",
                    turn: "t1",
                    created: false,
                },
                b"line 1\nline 2\n",
                b"line 1\nline 2\nline 3\n",
            )
            .unwrap();
        db.finish(id2).unwrap();
        db.create_checkpoint(&CheckpointInput {
            name: "v1",
            note: "初稿",
            source: "agent",
            pinned: true,
            files: vec![CheckpointFileInput {
                path: "notes/a.md",
                content: b"line 1\nline 2\n",
            }],
        })
        .unwrap();

        (dir, root, db_path)
    }

    #[test]
    fn log_show_diff_and_regex_search_cover_git_like_workflows() {
        let (_dir, root, db_path) = seed_history();
        let open = HashMap::new();

        // 1. File timeline log with worktree status & checkpoint attachment
        let log = execute_log(
            &db_path,
            &root,
            &open,
            "s1",
            LogParams {
                path: Some("notes/a.md".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(log["status"], "ok");
        assert_eq!(log["mode"], "file_timeline");
        assert_eq!(log["worktree_status"]["matches_head"], true);
        let revs = log["revisions"].as_array().unwrap();
        assert_eq!(revs.len(), 3);
        assert_eq!(revs[0]["offset_ref"], "HEAD");
        assert_eq!(revs[1]["offset_ref"], "HEAD~1");
        assert_eq!(revs[1]["checkpoints"][0], "v1");

        // 2. Show file slice at checkpoint and batch/turn summary
        let shown = execute_show(
            &db_path,
            &root,
            &open,
            "s1",
            ShowParams {
                rev: "cp:v1".into(),
                path: Some("notes/a.md".into()),
                session: None,
                start_line: Some(1),
                end_line: Some(2),
                include_stat: true,
            },
        )
        .unwrap();
        assert_eq!(shown["text"], "line 1\nline 2");

        let turn_shown = execute_show(
            &db_path,
            &root,
            &open,
            "s1",
            ShowParams {
                rev: "turn:latest".into(),
                path: None,
                session: Some("current".into()),
                start_line: None,
                end_line: None,
                include_stat: true,
            },
        )
        .unwrap();
        assert_eq!(turn_shown["mode"], "turn");
        assert_eq!(turn_shown["files"][0]["path"], "notes/a.md");
        assert_eq!(turn_shown["files"][0]["added_lines"], 1);

        // 3. Diff checkpoint vs WORKTREE (smart multi-file and single-file)
        let cp_diff = execute_diff(
            &db_path,
            &root,
            &open,
            "s1",
            DiffParams {
                from: Some("cp:v1".into()),
                to: Some("WORKTREE".into()),
                stat_only: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(cp_diff["mode"], "checkpoint_diff");
        assert_eq!(cp_diff["changed_files"], 1);
        assert!(cp_diff["files"][0]["diff"].as_str().unwrap().contains("+line 3"));

        // 4. Regex search across history snapshots
        let cancel = AtomicBool::new(false);
        let found = execute_search_bg(
            &db_path,
            SearchParams {
                query: r"old\s+\d+".into(),
                regex: true,
                case_sensitive: false,
                path: None,
                path_prefix: Some("notes".into()),
                sources: vec![],
                since: None,
                until: None,
                limit: Some(10),
            },
            &cancel,
        )
        .unwrap();
        assert_eq!(found["status"], "ok");
        assert_eq!(found["matches"].as_array().unwrap().len(), 1);
        assert_eq!(found["matches"][0]["line_text"], "old 2");
    }

    #[test]
    fn diff_supports_unsaved_draft_and_smart_default() {
        let (_dir, root, db_path) = seed_history();
        let mut open = HashMap::new();
        let draft = "line 1\nline 2\nline 3\nunsaved 4\n".to_owned();
        open.insert(
            "notes/a.md".to_owned(),
            OpenBufferInfo {
                dirty: true,
                deleted: false,
                conflict: false,
                draft_revision: files::sha256_hex(draft.as_bytes()),
                draft_text: draft,
            },
        );

        let diff = execute_diff(
            &db_path,
            &root,
            &open,
            "s1",
            DiffParams {
                path: Some("notes/a.md".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(diff["from"], "HEAD");
        assert_eq!(diff["to"], "DRAFT");
        assert_eq!(diff["added_lines"], 1);
        assert!(diff["diff"].as_str().unwrap().contains("+unsaved 4"));
    }

    #[test]
    fn path_and_time_parsers_reject_traversal_and_parse_iso_dates() {
        assert!(normalize_rel_path("../secret.md").is_err());
        assert!(normalize_rel_path("/abs.md").is_err());
        assert_eq!(normalize_rel_path("./notes\\a.md").unwrap(), "notes/a.md");
        assert!(parse_time_bound(Some(&json!("2026-12-31")), false).unwrap().is_some());
        assert!(
            parse_time_bound(Some(&json!("2026-12-31T12:00:00+08:00")), false)
                .unwrap()
                .is_some()
        );
        assert!(parse_time_bound(Some(&json!("not-a-date")), false).is_err());
    }
}
