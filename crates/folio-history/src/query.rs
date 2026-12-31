//! Space-wide queries, cursor pagination, revision resolution, line slices, and content search.
use crate::{Entry, History, Page, RevisionKind};
use anyhow::{Result, bail, ensure};
use rusqlite::{OptionalExtension, params_from_iter, types::Value};
use std::collections::{HashMap, HashSet};

const MIN_HASH_PREFIX_LEN: usize = 7;

#[derive(Clone, Debug, Default)]
pub struct BatchFilter {
    pub path: Option<String>,
    pub path_prefix: Option<String>,
    pub sources: Vec<String>,
    pub session: Option<String>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub limit: usize,
    pub before_batch_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchSummary {
    pub id: i64,
    pub source: String,
    pub started: i64,
    pub session: Option<String>,
    pub turn: Option<String>,
    pub file_count: usize,
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchEntry {
    pub id: i64,
    pub path: String,
    pub original_path: Option<String>,
    pub before: String,
    pub after: String,
    pub created: bool,
    pub interrupted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchDetail {
    pub id: i64,
    pub source: String,
    pub started: i64,
    pub session: Option<String>,
    pub turn: Option<String>,
    pub entries: Vec<BatchEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnSummary {
    pub batch_id: i64,
    pub session: String,
    pub turn: String,
    pub started: i64,
    pub file_count: usize,
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RevisionRef<'a> {
    TimelineOffset(usize),
    Entry(i64),
    Batch(i64),
    Checkpoint(&'a str),
    HashPrefix(&'a str),
}

impl<'a> RevisionRef<'a> {
    /// Parse a Git-like historical reference: `HEAD`, `HEAD~N`, `#<entry_id>`, `entry:<id>`,
    /// `batch:<id>`, `cp:<name>` / `checkpoint:<name>`, or a 7..=64 hex SHA-256 prefix.
    pub fn parse(spec: &'a str) -> Result<Self> {
        let trimmed = spec.trim();
        ensure!(!trimmed.is_empty(), "版本引用不能为空");
        if trimmed == "HEAD" {
            return Ok(Self::TimelineOffset(0));
        }
        if let Some(rest) = trimmed.strip_prefix("HEAD~") {
            let offset = rest
                .parse::<usize>()
                .map_err(|_| anyhow::anyhow!("无效的相对版本引用：{trimmed}"))?;
            return Ok(Self::TimelineOffset(offset));
        }
        if let Some(rest) = trimmed
            .strip_prefix("entry:")
            .or_else(|| trimmed.strip_prefix('#'))
        {
            let id = rest
                .parse::<i64>()
                .map_err(|_| anyhow::anyhow!("无效的历史条目编号：{trimmed}"))?;
            ensure!(id > 0, "无效的历史条目编号：{trimmed}");
            return Ok(Self::Entry(id));
        }
        if let Some(rest) = trimmed.strip_prefix("batch:") {
            let id = rest
                .parse::<i64>()
                .map_err(|_| anyhow::anyhow!("无效的批次编号：{trimmed}"))?;
            ensure!(id > 0, "无效的批次编号：{trimmed}");
            return Ok(Self::Batch(id));
        }
        if let Some(rest) = trimmed
            .strip_prefix("cp:")
            .or_else(|| trimmed.strip_prefix("checkpoint:"))
        {
            let name = rest.trim();
            ensure!(!name.is_empty(), "检查点引用不能为空");
            return Ok(Self::Checkpoint(name));
        }
        if (MIN_HASH_PREFIX_LEN..=64).contains(&trimmed.len())
            && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Ok(Self::HashPrefix(trimmed));
        }
        bail!("无法解析的版本引用：{trimmed}");
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedRevision {
    pub hash: String,
    pub started: Option<i64>,
    pub source: Option<String>,
    pub entry_id: Option<i64>,
    pub batch_id: Option<i64>,
    pub checkpoint: Option<String>,
    pub interrupted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentSlice {
    pub total_lines: usize,
    pub start_line: usize,
    pub end_line: usize,
    pub text: String,
    pub truncated: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SearchScope {
    pub path: Option<String>,
    pub path_prefix: Option<String>,
    pub sources: Vec<String>,
    pub since: Option<i64>,
    pub until: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    pub path: String,
    pub hash: String,
    pub entry_id: Option<i64>,
    pub batch_id: Option<i64>,
    pub checkpoint: Option<String>,
    pub started: i64,
    pub source: String,
    pub line_number: usize,
    pub line_text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchResult {
    pub matches: Vec<SearchMatch>,
    pub scanned_snapshots: usize,
    pub truncated: bool,
}

fn normalize_path_filter(path: &str) -> String {
    let normalized = path.trim().replace('\\', "/");
    normalized
        .strip_prefix("./")
        .unwrap_or(&normalized)
        .to_owned()
}

fn normalize_prefix_filter(prefix: &str) -> Option<String> {
    let normalized = prefix.trim().replace('\\', "/");
    let normalized = normalized.strip_prefix("./").unwrap_or(&normalized);
    let normalized = normalized.trim_end_matches('/');
    if normalized.is_empty() || normalized == "." {
        None
    } else {
        Some(normalized.to_owned())
    }
}

fn append_entry_filters(
    sql: &mut String,
    params: &mut Vec<Value>,
    path: Option<&str>,
    path_prefix: Option<&str>,
    sources: &[String],
    since: Option<i64>,
    until: Option<i64>,
    entry_alias: &str,
    batch_alias: &str,
) {
    if let Some(path) = path.map(normalize_path_filter).filter(|p| !p.is_empty()) {
        sql.push_str(&format!(" AND {entry_alias}.path = ?"));
        params.push(Value::Text(path));
    }
    if let Some(prefix) = path_prefix.and_then(normalize_prefix_filter) {
        sql.push_str(&format!(
            " AND ({entry_alias}.path = ? OR substr({entry_alias}.path, 1, length(?) + 1) = ? || '/')"
        ));
        params.push(Value::Text(prefix.clone()));
        params.push(Value::Text(prefix.clone()));
        params.push(Value::Text(prefix));
    }
    if !sources.is_empty() {
        let placeholders = vec!["?"; sources.len()].join(",");
        sql.push_str(&format!(" AND {batch_alias}.source IN ({placeholders})"));
        for source in sources {
            params.push(Value::Text(source.clone()));
        }
    }
    if let Some(since) = since {
        sql.push_str(&format!(" AND {batch_alias}.started >= ?"));
        params.push(Value::Integer(since));
    }
    if let Some(until) = until {
        sql.push_str(&format!(" AND {batch_alias}.started <= ?"));
        params.push(Value::Integer(until));
    }
}

impl History {
    /// Paginated raw entries for a single file, newest first.
    pub fn entries_page(
        &self,
        path: &str,
        limit: usize,
        before_entry_id: Option<i64>,
    ) -> Result<Page<Entry>> {
        let limit = limit.clamp(1, 200);
        let fetch = (limit + 1) as i64;
        let mut stmt = self.0.prepare(
            "SELECT e.id,b.started,b.source,e.before,e.after,e.state='interrupted'
             FROM entries e JOIN batches b ON e.batch=b.id
             WHERE e.path=?1 AND e.state!='pending' AND (?2 IS NULL OR e.id < ?2)
             ORDER BY e.id DESC
             LIMIT ?3",
        )?;
        let mut items: Vec<Entry> = stmt
            .query_map(rusqlite::params![path, before_entry_id, fetch], |r| {
                Ok(Entry {
                    id: r.get(0)?,
                    started: r.get(1)?,
                    source: r.get(2)?,
                    before: r.get(3)?,
                    after: r.get(4)?,
                    interrupted: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let has_more = items.len() > limit;
        if has_more {
            items.truncate(limit);
        }
        let next_cursor = has_more.then(|| items.last().map(|e| e.id)).flatten();
        Ok(Page { items, next_cursor })
    }

    /// Query space-wide, directory-scoped, or single-file history batches with cursor pagination.
    pub fn list_batches(&self, filter: &BatchFilter) -> Result<Page<BatchSummary>> {
        let limit = if filter.limit == 0 {
            50
        } else {
            filter.limit.clamp(1, 200)
        };
        let fetch = (limit + 1) as i64;

        let mut sql = String::from(
            "SELECT b.id, b.source, b.started, t.session, t.turn
             FROM batches b
             LEFT JOIN turns t ON t.batch = b.id
             WHERE EXISTS (
                 SELECT 1 FROM entries e
                 WHERE e.batch = b.id AND e.state != 'pending'",
        );
        let mut params: Vec<Value> = Vec::new();
        append_entry_filters(
            &mut sql,
            &mut params,
            filter.path.as_deref(),
            filter.path_prefix.as_deref(),
            &[],
            None,
            None,
            "e",
            "b",
        );
        sql.push(')');

        if !filter.sources.is_empty() {
            let placeholders = vec!["?"; filter.sources.len()].join(",");
            sql.push_str(&format!(" AND b.source IN ({placeholders})"));
            for source in &filter.sources {
                params.push(Value::Text(source.clone()));
            }
        }
        if let Some(session) = &filter.session {
            sql.push_str(" AND t.session = ?");
            params.push(Value::Text(session.clone()));
        }
        if let Some(since) = filter.since {
            sql.push_str(" AND b.started >= ?");
            params.push(Value::Integer(since));
        }
        if let Some(until) = filter.until {
            sql.push_str(" AND b.started <= ?");
            params.push(Value::Integer(until));
        }
        if let Some(before) = filter.before_batch_id {
            sql.push_str(" AND b.id < ?");
            params.push(Value::Integer(before));
        }
        sql.push_str(" ORDER BY b.id DESC LIMIT ?");
        params.push(Value::Integer(fetch));

        let mut stmt = self.0.prepare(&sql)?;
        let mut raw: Vec<(i64, String, i64, Option<String>, Option<String>)> = stmt
            .query_map(params_from_iter(params), |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<rusqlite::Result<_>>()?;

        let has_more = raw.len() > limit;
        if has_more {
            raw.truncate(limit);
        }
        let next_cursor = has_more.then(|| raw.last().map(|r| r.0)).flatten();

        let mut paths_stmt = self.0.prepare(
            "SELECT DISTINCT path FROM entries WHERE batch=? AND state!='pending' ORDER BY path ASC",
        )?;
        let mut items = Vec::with_capacity(raw.len());
        for (id, source, started, session, turn) in raw {
            let paths: Vec<String> = paths_stmt
                .query_map([id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let file_count = paths.len();
            items.push(BatchSummary {
                id,
                source,
                started,
                session,
                turn,
                file_count,
                paths,
            });
        }
        Ok(Page { items, next_cursor })
    }

    /// Return all non-pending entries belonging to a specific batch.
    pub fn batch_detail(&self, batch_id: i64) -> Result<Option<BatchDetail>> {
        let header = self
            .0
            .query_row(
                "SELECT b.id, b.source, b.started, t.session, t.turn
                 FROM batches b
                 LEFT JOIN turns t ON t.batch = b.id
                 WHERE b.id = ?",
                [batch_id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((id, source, started, session, turn)) = header else {
            return Ok(None);
        };
        let mut stmt = self.0.prepare(
            "SELECT e.id, e.path, af.original_path, e.before, e.after,
                    COALESCE(af.created, 0), e.state='interrupted'
             FROM entries e
             LEFT JOIN agent_files af ON af.entry = e.id
             WHERE e.batch = ? AND e.state != 'pending'
             ORDER BY e.id ASC",
        )?;
        let entries: Vec<BatchEntry> = stmt
            .query_map([id], |r| {
                Ok(BatchEntry {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    original_path: r.get(2)?,
                    before: r.get(3)?,
                    after: r.get(4)?,
                    created: r.get(5)?,
                    interrupted: r.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        if entries.is_empty() {
            return Ok(None);
        }
        Ok(Some(BatchDetail {
            id,
            source,
            started,
            session,
            turn,
            entries,
        }))
    }

    /// List recorded AI turns (optionally filtered to one session), newest first.
    pub fn list_turns(
        &self,
        session: Option<&str>,
        limit: usize,
        before_batch_id: Option<i64>,
    ) -> Result<Page<TurnSummary>> {
        let page = self.list_batches(&BatchFilter {
            sources: vec!["agent".to_owned()],
            session: session.map(str::to_owned),
            limit,
            before_batch_id,
            ..BatchFilter::default()
        })?;
        let items = page
            .items
            .into_iter()
            .filter_map(|batch| {
                Some(TurnSummary {
                    batch_id: batch.id,
                    session: batch.session?,
                    turn: batch.turn?,
                    started: batch.started,
                    file_count: batch.file_count,
                    paths: batch.paths,
                })
            })
            .collect();
        Ok(Page {
            items,
            next_cursor: page.next_cursor,
        })
    }

    /// Resolve a 7..=64 hex hash prefix across the entire space.
    pub fn resolve_hash_prefix(&self, prefix: &str) -> Result<String> {
        let normalized = prefix.trim().to_ascii_lowercase();
        ensure!(
            (MIN_HASH_PREFIX_LEN..=64).contains(&normalized.len())
                && normalized.bytes().all(|b| b.is_ascii_hexdigit()),
            "哈希前缀需为 {MIN_HASH_PREFIX_LEN}–64 位十六进制字符：{prefix}"
        );
        if normalized.len() == 64 {
            let exists = self
                .0
                .query_row(
                    "SELECT 1 FROM contents WHERE hash=?",
                    [&normalized],
                    |_| Ok(()),
                )
                .optional()?
                .is_some();
            ensure!(exists, "未找到哈希对应的历史内容：{prefix}");
            return Ok(normalized);
        }
        let mut stmt = self.0.prepare(
            "SELECT hash FROM contents WHERE substr(hash, 1, length(?1)) = ?1 LIMIT 6",
        )?;
        let matches: Vec<String> = stmt
            .query_map([&normalized], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        match matches.len() {
            0 => bail!("未找到匹配前缀 {prefix} 的历史内容"),
            1 => Ok(matches.into_iter().next().unwrap()),
            _ => {
                let sample: Vec<&str> = matches
                    .iter()
                    .take(5)
                    .map(|h| &h[..12.min(h.len())])
                    .collect();
                bail!("哈希前缀 {prefix} 存在多个匹配：{}", sample.join(", "));
            }
        }
    }

    /// Resolve a historical reference (`HEAD~N`, `#entry`, `batch:N`, `cp:name`, or hash prefix)
    /// for a specific file path.
    pub fn resolve_revision(
        &self,
        path: &str,
        reference: RevisionRef<'_>,
    ) -> Result<ResolvedRevision> {
        let path = normalize_path_filter(path);
        ensure!(!path.is_empty(), "文件路径不能为空");
        match reference {
            RevisionRef::TimelineOffset(offset) => {
                let timeline = self.timeline(&path)?;
                let Some(rev) = timeline.get(offset) else {
                    bail!(
                        "文件 {path} 没有第 {offset} 个历史偏移版本（当前共 {} 个版本）",
                        timeline.len()
                    );
                };
                Ok(ResolvedRevision {
                    hash: rev.hash.clone(),
                    started: Some(rev.started),
                    source: Some(rev.source.clone()),
                    entry_id: rev.entry_id,
                    batch_id: rev.batch_id,
                    checkpoint: None,
                    interrupted: rev.kind == RevisionKind::InterruptedBefore,
                })
            }
            RevisionRef::Entry(id) => {
                let row = self
                    .0
                    .query_row(
                        "SELECT e.path, e.batch, b.started, b.source, e.before, e.after, e.state='interrupted'
                         FROM entries e JOIN batches b ON e.batch=b.id
                         WHERE e.id=? AND e.state!='pending'",
                        [id],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, i64>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, String>(5)?,
                                r.get::<_, bool>(6)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((entry_path, batch_id, started, source, before, after, interrupted)) = row
                else {
                    bail!("未找到历史条目 #{id}");
                };
                ensure!(
                    entry_path == path,
                    "历史条目 #{id} 属于 {entry_path}，不属于 {path}"
                );
                let hash = if interrupted { before } else { after };
                Ok(ResolvedRevision {
                    hash,
                    started: Some(started),
                    source: Some(source),
                    entry_id: Some(id),
                    batch_id: Some(batch_id),
                    checkpoint: None,
                    interrupted,
                })
            }
            RevisionRef::Batch(batch_id) => {
                let row = self
                    .0
                    .query_row(
                        "SELECT e.id, b.started, b.source, e.before, e.after, e.state='interrupted'
                         FROM entries e JOIN batches b ON e.batch=b.id
                         WHERE e.batch=?1 AND e.path=?2 AND e.state!='pending'
                         ORDER BY e.id DESC LIMIT 1",
                        rusqlite::params![batch_id, &path],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, bool>(5)?,
                            ))
                        },
                    )
                    .optional()?;
                let Some((entry_id, started, source, before, after, interrupted)) = row else {
                    bail!("批次 batch:{batch_id} 未包含文件 {path} 的记录");
                };
                let hash = if interrupted { before } else { after };
                Ok(ResolvedRevision {
                    hash,
                    started: Some(started),
                    source: Some(source),
                    entry_id: Some(entry_id),
                    batch_id: Some(batch_id),
                    checkpoint: None,
                    interrupted,
                })
            }
            RevisionRef::Checkpoint(name_or_id) => {
                let Some(cp) = self.checkpoint(name_or_id)? else {
                    bail!("未找到检查点：{name_or_id}");
                };
                let Some(file) = cp.files.into_iter().find(|f| f.path == path) else {
                    bail!("检查点「{}」未包含文件 {path}", cp.name);
                };
                Ok(ResolvedRevision {
                    hash: file.hash,
                    started: Some(cp.created),
                    source: Some(cp.source),
                    entry_id: None,
                    batch_id: None,
                    checkpoint: Some(cp.name),
                    interrupted: false,
                })
            }
            RevisionRef::HashPrefix(prefix) => {
                let normalized = prefix.trim().to_ascii_lowercase();
                ensure!(
                    (MIN_HASH_PREFIX_LEN..=64).contains(&normalized.len())
                        && normalized.bytes().all(|b| b.is_ascii_hexdigit()),
                    "哈希前缀需为 {MIN_HASH_PREFIX_LEN}–64 位十六进制字符：{prefix}"
                );
                let mut stmt = self.0.prepare(
                    "SELECT hash FROM (
                         SELECT after AS hash FROM entries WHERE path=?1 AND state!='pending'
                         UNION
                         SELECT before AS hash FROM entries WHERE path=?1 AND state!='pending'
                         UNION
                         SELECT hash FROM checkpoint_files WHERE path=?1
                     ) WHERE substr(hash, 1, length(?2)) = ?2
                     ORDER BY hash ASC
                     LIMIT 6",
                )?;
                let matches: Vec<String> = stmt
                    .query_map(rusqlite::params![&path, &normalized], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                let hash = match matches.len() {
                    0 => bail!("文件 {path} 的历史中未找到匹配前缀 {prefix} 的版本"),
                    1 => matches.into_iter().next().unwrap(),
                    _ => {
                        let sample: Vec<&str> = matches
                            .iter()
                            .take(5)
                            .map(|h| &h[..12.min(h.len())])
                            .collect();
                        bail!(
                            "文件 {path} 中哈希前缀 {prefix} 存在多个匹配：{}",
                            sample.join(", ")
                        );
                    }
                };
                // Attach newest matching entry/checkpoint metadata if available.
                let entry_meta = self
                    .0
                    .query_row(
                        "SELECT e.id, e.batch, b.started, b.source, e.state='interrupted'
                         FROM entries e JOIN batches b ON e.batch=b.id
                         WHERE e.path=?1 AND e.state!='pending' AND (e.after=?2 OR e.before=?2)
                         ORDER BY CASE WHEN e.after=?2 THEN 0 ELSE 1 END, e.id DESC
                         LIMIT 1",
                        rusqlite::params![&path, &hash],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, i64>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, bool>(4)?,
                            ))
                        },
                    )
                    .optional()?;
                if let Some((entry_id, batch_id, started, source, interrupted)) = entry_meta {
                    return Ok(ResolvedRevision {
                        hash,
                        started: Some(started),
                        source: Some(source),
                        entry_id: Some(entry_id),
                        batch_id: Some(batch_id),
                        checkpoint: None,
                        interrupted,
                    });
                }
                let cp_meta = self
                    .0
                    .query_row(
                        "SELECT cp.name, cp.created, cp.source
                         FROM checkpoint_files cf JOIN checkpoints cp ON cp.id = cf.checkpoint
                         WHERE cf.path=?1 AND cf.hash=?2
                         ORDER BY cp.id DESC LIMIT 1",
                        rusqlite::params![&path, &hash],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, String>(2)?,
                            ))
                        },
                    )
                    .optional()?;
                Ok(ResolvedRevision {
                    hash,
                    started: cp_meta.as_ref().map(|m| m.1),
                    source: cp_meta.as_ref().map(|m| m.2.clone()),
                    entry_id: None,
                    batch_id: None,
                    checkpoint: cp_meta.map(|m| m.0),
                    interrupted: false,
                })
            }
        }
    }

    /// Decode a historical blob as UTF-8 text.
    pub fn content_text(&self, hash: &str) -> Result<String> {
        let bytes = self.content(hash)?;
        String::from_utf8(bytes).map_err(|e| anyhow::anyhow!("历史版本不是有效的 UTF-8 文本：{e}"))
    }

    /// Read a 1-based inclusive line slice of a historical text snapshot.
    pub fn content_lines(
        &self,
        hash: &str,
        start_line: usize,
        end_line: usize,
    ) -> Result<ContentSlice> {
        ensure!(start_line >= 1, "起始行号必须从 1 开始");
        ensure!(end_line >= start_line, "结束行号不能小于起始行号");
        let text = self.content_text(hash)?;
        let lines: Vec<&str> = text.lines().collect();
        let total_lines = lines.len();
        if total_lines == 0 || start_line > total_lines {
            return Ok(ContentSlice {
                total_lines,
                start_line,
                end_line: start_line.saturating_sub(1),
                text: String::new(),
                truncated: false,
            });
        }
        let clamped_end = end_line.min(total_lines);
        let slice = lines[start_line - 1..clamped_end].join("\n");
        Ok(ContentSlice {
            total_lines,
            start_line,
            end_line: clamped_end,
            text: slice,
            truncated: clamped_end < total_lines,
        })
    }

    /// Search historical text snapshots for a literal substring (case-sensitive or insensitive).
    pub fn search_text(
        &self,
        scope: &SearchScope,
        needle: &str,
        case_sensitive: bool,
        limit: usize,
    ) -> Result<SearchResult> {
        ensure!(!needle.is_empty(), "搜索关键词不能为空");
        let lowered = (!case_sensitive).then(|| needle.to_lowercase());
        self.search_lines_with(scope, limit, |line| {
            if let Some(lowered) = &lowered {
                line.to_lowercase().contains(lowered)
            } else {
                line.contains(needle)
            }
        })
    }

    /// Search historical text snapshots using a custom line predicate, deduplicating content
    /// decompression by content hash.
    pub fn search_lines_with<F>(
        &self,
        scope: &SearchScope,
        limit: usize,
        mut matcher: F,
    ) -> Result<SearchResult>
    where
        F: FnMut(&str) -> bool,
    {
        let limit = if limit == 0 { 50 } else { limit.clamp(1, 500) };

        struct Candidate {
            path: String,
            hash: String,
            entry_id: Option<i64>,
            batch_id: Option<i64>,
            checkpoint: Option<String>,
            started: i64,
            source: String,
        }

        let mut candidates: Vec<Candidate> = Vec::new();
        let mut seen_pair: HashSet<(String, String)> = HashSet::new();

        // 1. Entries (newest first), plus oldest baseline `before` per file.
        let mut sql = String::from(
            "SELECT e.id, e.batch, e.path, e.before, e.after, e.state='interrupted', b.started, b.source
             FROM entries e JOIN batches b ON e.batch=b.id
             WHERE e.state!='pending'",
        );
        let mut params: Vec<Value> = Vec::new();
        append_entry_filters(
            &mut sql,
            &mut params,
            scope.path.as_deref(),
            scope.path_prefix.as_deref(),
            &scope.sources,
            scope.since,
            scope.until,
            "e",
            "b",
        );
        sql.push_str(" ORDER BY e.id DESC");

        let mut baselines: HashMap<String, Candidate> = HashMap::new();
        let mut stmt = self.0.prepare(&sql)?;
        let mut rows = stmt.query(params_from_iter(params))?;
        while let Some(r) = rows.next()? {
            let entry_id: i64 = r.get(0)?;
            let batch_id: i64 = r.get(1)?;
            let path: String = r.get(2)?;
            let before: String = r.get(3)?;
            let after: String = r.get(4)?;
            let interrupted: bool = r.get(5)?;
            let started: i64 = r.get(6)?;
            let source: String = r.get(7)?;

            let primary_hash = if interrupted {
                before.clone()
            } else {
                after
            };
            if !primary_hash.is_empty() && seen_pair.insert((path.clone(), primary_hash.clone())) {
                candidates.push(Candidate {
                    path: path.clone(),
                    hash: primary_hash,
                    entry_id: Some(entry_id),
                    batch_id: Some(batch_id),
                    checkpoint: None,
                    started,
                    source: source.clone(),
                });
            }
            if !before.is_empty() {
                // Overwritten as we iterate DESC so the oldest `before` per path remains.
                baselines.insert(
                    path.clone(),
                    Candidate {
                        path,
                        hash: before,
                        entry_id: None,
                        batch_id: None,
                        checkpoint: None,
                        started,
                        source: "baseline".to_owned(),
                    },
                );
            }
        }
        for (_, baseline) in baselines {
            if seen_pair.insert((baseline.path.clone(), baseline.hash.clone())) {
                candidates.push(baseline);
            }
        }

        // 2. Checkpoints (covers pinned snapshots whose entries may have been pruned).
        let mut cp_sql = String::from(
            "SELECT cp.name, cp.created, cp.source, cf.path, cf.hash
             FROM checkpoint_files cf JOIN checkpoints cp ON cp.id = cf.checkpoint
             WHERE 1=1",
        );
        let mut cp_params: Vec<Value> = Vec::new();
        if let Some(path) = scope
            .path
            .as_deref()
            .map(normalize_path_filter)
            .filter(|p| !p.is_empty())
        {
            cp_sql.push_str(" AND cf.path = ?");
            cp_params.push(Value::Text(path));
        }
        if let Some(prefix) = scope
            .path_prefix
            .as_deref()
            .and_then(normalize_prefix_filter)
        {
            cp_sql.push_str(
                " AND (cf.path = ? OR substr(cf.path, 1, length(?) + 1) = ? || '/')",
            );
            cp_params.push(Value::Text(prefix.clone()));
            cp_params.push(Value::Text(prefix.clone()));
            cp_params.push(Value::Text(prefix));
        }
        if !scope.sources.is_empty() {
            let placeholders = vec!["?"; scope.sources.len()].join(",");
            cp_sql.push_str(&format!(" AND cp.source IN ({placeholders})"));
            for source in &scope.sources {
                cp_params.push(Value::Text(source.clone()));
            }
        }
        if let Some(since) = scope.since {
            cp_sql.push_str(" AND cp.created >= ?");
            cp_params.push(Value::Integer(since));
        }
        if let Some(until) = scope.until {
            cp_sql.push_str(" AND cp.created <= ?");
            cp_params.push(Value::Integer(until));
        }
        cp_sql.push_str(" ORDER BY cp.id DESC");
        let mut cp_stmt = self.0.prepare(&cp_sql)?;
        let mut cp_rows = cp_stmt.query(params_from_iter(cp_params))?;
        while let Some(r) = cp_rows.next()? {
            let name: String = r.get(0)?;
            let created: i64 = r.get(1)?;
            let source: String = r.get(2)?;
            let path: String = r.get(3)?;
            let hash: String = r.get(4)?;
            if seen_pair.insert((path.clone(), hash.clone())) {
                candidates.push(Candidate {
                    path,
                    hash,
                    entry_id: None,
                    batch_id: None,
                    checkpoint: Some(name),
                    started: created,
                    source,
                });
            }
        }

        // Decompress and scan each unique blob at most once.
        let mut blob_cache: HashMap<String, Vec<(usize, String)>> = HashMap::new();
        let mut matches = Vec::new();
        let mut scanned_snapshots = 0usize;
        let mut truncated = false;

        'outer: for candidate in candidates {
            scanned_snapshots += 1;
            let matched_lines = if let Some(cached) = blob_cache.get(&candidate.hash) {
                cached
            } else {
                let found = match self.content(&candidate.hash) {
                    Ok(bytes) => match String::from_utf8(bytes) {
                        Ok(text) => text
                            .lines()
                            .enumerate()
                            .filter_map(|(idx, line)| {
                                matcher(line).then(|| (idx + 1, line.to_owned()))
                            })
                            .collect(),
                        Err(_) => Vec::new(),
                    },
                    Err(_) => Vec::new(),
                };
                blob_cache.entry(candidate.hash.clone()).or_insert(found)
            };

            for (line_number, line_text) in matched_lines {
                if matches.len() >= limit {
                    truncated = true;
                    break 'outer;
                }
                matches.push(SearchMatch {
                    path: candidate.path.clone(),
                    hash: candidate.hash.clone(),
                    entry_id: candidate.entry_id,
                    batch_id: candidate.batch_id,
                    checkpoint: candidate.checkpoint.clone(),
                    started: candidate.started,
                    source: candidate.source.clone(),
                    line_number: *line_number,
                    line_text: line_text.clone(),
                });
            }
        }

        Ok(SearchResult {
            matches,
            scanned_snapshots,
            truncated,
        })
    }
}
