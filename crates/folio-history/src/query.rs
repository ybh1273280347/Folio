//! Space-wide queries, cursor pagination, revision resolution, line slices, and SIMD content search.
use crate::{
    Entry, History, Page, RevisionKind,
    codec::{hex_prefix_blob_range, hex_to_hash32},
    hash32_to_hex, lookup_path_id, source_code, source_name,
};
use anyhow::{Result, bail, ensure};
use memchr::{memchr, memchr2, memmem, memrchr};
use rusqlite::{OptionalExtension, params, params_from_iter, types::Value};
use std::collections::{BTreeMap, HashMap, HashSet, hash_map};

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

fn append_path_filters(
    sql: &mut String,
    params: &mut Vec<Value>,
    path: Option<&str>,
    path_prefix: Option<&str>,
    path_alias: &str,
) {
    if let Some(path) = path.map(normalize_path_filter).filter(|p| !p.is_empty()) {
        sql.push_str(&format!(" AND {path_alias}.path = ?"));
        params.push(Value::Text(path));
    }
    if let Some(prefix) = path_prefix.and_then(normalize_prefix_filter) {
        // Uses B-tree range seek on paths(path) UNIQUE index: '/' is 0x2F, '0' is 0x30.
        let low = format!("{prefix}/");
        let high = format!("{prefix}0");
        sql.push_str(&format!(
            " AND ({path_alias}.path = ? OR ({path_alias}.path >= ? AND {path_alias}.path < ?))"
        ));
        params.push(Value::Text(prefix));
        params.push(Value::Text(low));
        params.push(Value::Text(high));
    }
}

fn append_source_codes(sql: &mut String, params: &mut Vec<Value>, sources: &[String], col: &str) -> bool {
    if sources.is_empty() {
        return true;
    }
    let codes: Vec<i64> = sources.iter().filter_map(|s| source_code(s)).collect();
    if codes.is_empty() {
        return false;
    }
    let placeholders = vec!["?"; codes.len()].join(",");
    sql.push_str(&format!(" AND {col} IN ({placeholders})"));
    for code in codes {
        params.push(Value::Integer(code));
    }
    true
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
        let Some(path_id) = lookup_path_id(&self.conn, path)? else {
            return Ok(Page {
                items: Vec::new(),
                next_cursor: None,
            });
        };
        let fetch = (limit + 1) as i64;
        let mut stmt = self.conn.prepare_cached(
            "SELECT e.id, b.started, b.source, cb.hash, ca.hash, e.state = 2
             FROM entries e
             JOIN batches b ON e.batch = b.id
             JOIN contents cb ON cb.id = e.before_id
             JOIN contents ca ON ca.id = e.after_id
             WHERE e.path_id = ?1 AND e.state != 0 AND (?2 IS NULL OR e.id < ?2)
             ORDER BY e.id DESC
             LIMIT ?3",
        )?;
        let mut items: Vec<Entry> = stmt
            .query_map(params![path_id, before_entry_id, fetch], |r| {
                let before_blob: Vec<u8> = r.get(3)?;
                let after_blob: Vec<u8> = r.get(4)?;
                Ok(Entry {
                    id: r.get(0)?,
                    started: r.get(1)?,
                    source: source_name(r.get::<_, i64>(2)?).to_owned(),
                    before: hash32_to_hex(&before_blob),
                    after: hash32_to_hex(&after_blob),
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
                 JOIN paths p ON p.id = e.path_id
                 WHERE e.batch = b.id AND e.state != 0",
        );
        let mut params: Vec<Value> = Vec::new();
        append_path_filters(
            &mut sql,
            &mut params,
            filter.path.as_deref(),
            filter.path_prefix.as_deref(),
            "p",
        );
        sql.push(')');

        if !append_source_codes(&mut sql, &mut params, &filter.sources, "b.source") {
            return Ok(Page {
                items: Vec::new(),
                next_cursor: None,
            });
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

        let mut stmt = self.conn.prepare(&sql)?;
        let mut raw: Vec<(i64, i64, i64, Option<String>, Option<String>)> = stmt
            .query_map(params_from_iter(params), |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<rusqlite::Result<_>>()?;

        let has_more = raw.len() > limit;
        if has_more {
            raw.truncate(limit);
        }
        let next_cursor = has_more.then(|| raw.last().map(|r| r.0)).flatten();

        // Batch-fetch distinct paths for all batches on this page in ONE query (eliminates N+1).
        let mut paths_by_batch: HashMap<i64, Vec<String>> = HashMap::with_capacity(raw.len());
        if !raw.is_empty() {
            let placeholders = vec!["?"; raw.len()].join(",");
            let paths_sql = format!(
                "SELECT DISTINCT e.batch, p.path
                 FROM entries e
                 JOIN paths p ON p.id = e.path_id
                 WHERE e.batch IN ({placeholders}) AND e.state != 0
                 ORDER BY e.batch, p.path ASC"
            );
            let ids: Vec<Value> = raw.iter().map(|r| Value::Integer(r.0)).collect();
            let mut paths_stmt = self.conn.prepare(&paths_sql)?;
            let mut rows = paths_stmt.query(params_from_iter(ids))?;
            while let Some(r) = rows.next()? {
                let batch_id: i64 = r.get(0)?;
                let path: String = r.get(1)?;
                paths_by_batch.entry(batch_id).or_default().push(path);
            }
        }

        let mut items = Vec::with_capacity(raw.len());
        for (id, source_id, started, session, turn) in raw {
            let paths = paths_by_batch.remove(&id).unwrap_or_default();
            let file_count = paths.len();
            items.push(BatchSummary {
                id,
                source: source_name(source_id).to_owned(),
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
            .conn
            .prepare_cached(
                "SELECT b.id, b.source, b.started, t.session, t.turn
                 FROM batches b
                 LEFT JOIN turns t ON t.batch = b.id
                 WHERE b.id = ?1",
            )?
            .query_row([batch_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            })
            .optional()?;
        let Some((id, source_id, started, session, turn)) = header else {
            return Ok(None);
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT e.id, p.path, af.original_path, cb.hash, ca.hash,
                    COALESCE(af.created, 0), e.state = 2
             FROM entries e
             JOIN paths p ON p.id = e.path_id
             JOIN contents cb ON cb.id = e.before_id
             JOIN contents ca ON ca.id = e.after_id
             LEFT JOIN agent_files af ON af.entry = e.id
             WHERE e.batch = ?1 AND e.state != 0
             ORDER BY e.id ASC",
        )?;
        let entries: Vec<BatchEntry> = stmt
            .query_map([id], |r| {
                let before_blob: Vec<u8> = r.get(3)?;
                let after_blob: Vec<u8> = r.get(4)?;
                Ok(BatchEntry {
                    id: r.get(0)?,
                    path: r.get(1)?,
                    original_path: r.get(2)?,
                    before: hash32_to_hex(&before_blob),
                    after: hash32_to_hex(&after_blob),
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
            source: source_name(source_id).to_owned(),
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

    /// Resolve a 7..=64 hex hash prefix across the entire space using an O(log N) B-tree range seek.
    pub fn resolve_hash_prefix(&self, prefix: &str) -> Result<String> {
        let normalized = prefix.trim().to_ascii_lowercase();
        ensure!(
            (MIN_HASH_PREFIX_LEN..=64).contains(&normalized.len())
                && normalized.bytes().all(|b| b.is_ascii_hexdigit()),
            "哈希前缀需为 {MIN_HASH_PREFIX_LEN}–64 位十六进制字符：{prefix}"
        );
        if let Some(hash32) = hex_to_hash32(&normalized) {
            let exists = self
                .conn
                .prepare_cached("SELECT 1 FROM contents WHERE hash = ?1")?
                .query_row([hash32.as_slice()], |_| Ok(()))
                .optional()?
                .is_some();
            ensure!(exists, "未找到哈希对应的历史内容：{prefix}");
            return Ok(normalized);
        }
        let (low, high) = hex_prefix_blob_range(&normalized)
            .ok_or_else(|| anyhow::anyhow!("哈希前缀无效：{prefix}"))?;
        let matches: Vec<String> = if let Some(high) = high {
            let mut stmt = self.conn.prepare_cached(
                "SELECT hash FROM contents WHERE hash >= ?1 AND hash < ?2 LIMIT 6",
            )?;
            stmt.query_map(params![low.as_slice(), high.as_slice()], |r| {
                let blob: Vec<u8> = r.get(0)?;
                Ok(hash32_to_hex(&blob))
            })?
            .collect::<rusqlite::Result<_>>()?
        } else {
            let mut stmt = self
                .conn
                .prepare_cached("SELECT hash FROM contents WHERE hash >= ?1 LIMIT 6")?;
            stmt.query_map([low.as_slice()], |r| {
                let blob: Vec<u8> = r.get(0)?;
                Ok(hash32_to_hex(&blob))
            })?
            .collect::<rusqlite::Result<_>>()?
        };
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
                let Some(rev) = self.timeline_at(&path, offset)? else {
                    let total = self.timeline(&path)?.len();
                    bail!("文件 {path} 没有第 {offset} 个历史偏移版本（当前共 {total} 个版本）");
                };
                Ok(ResolvedRevision {
                    hash: rev.hash,
                    started: Some(rev.started),
                    source: Some(rev.source),
                    entry_id: rev.entry_id,
                    batch_id: rev.batch_id,
                    checkpoint: None,
                    interrupted: rev.kind == RevisionKind::InterruptedBefore,
                })
            }
            RevisionRef::Entry(id) => {
                let row = self
                    .conn
                    .prepare_cached(
                        "SELECT p.path, e.batch, b.started, b.source, cb.hash, ca.hash, e.state = 2
                         FROM entries e
                         JOIN batches b ON e.batch = b.id
                         JOIN paths p ON p.id = e.path_id
                         JOIN contents cb ON cb.id = e.before_id
                         JOIN contents ca ON ca.id = e.after_id
                         WHERE e.id = ?1 AND e.state != 0",
                    )?
                    .query_row([id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, i64>(3)?,
                            r.get::<_, Vec<u8>>(4)?,
                            r.get::<_, Vec<u8>>(5)?,
                            r.get::<_, bool>(6)?,
                        ))
                    })
                    .optional()?;
                let Some((entry_path, batch_id, started, source_id, before, after, interrupted)) =
                    row
                else {
                    bail!("未找到历史条目 #{id}");
                };
                ensure!(
                    entry_path == path,
                    "历史条目 #{id} 属于 {entry_path}，不属于 {path}"
                );
                let hash = if interrupted {
                    hash32_to_hex(&before)
                } else {
                    hash32_to_hex(&after)
                };
                Ok(ResolvedRevision {
                    hash,
                    started: Some(started),
                    source: Some(source_name(source_id).to_owned()),
                    entry_id: Some(id),
                    batch_id: Some(batch_id),
                    checkpoint: None,
                    interrupted,
                })
            }
            RevisionRef::Batch(batch_id) => {
                let Some(path_id) = lookup_path_id(&self.conn, &path)? else {
                    bail!("批次 batch:{batch_id} 未包含文件 {path} 的记录");
                };
                let row = self
                    .conn
                    .prepare_cached(
                        "SELECT e.id, b.started, b.source, cb.hash, ca.hash, e.state = 2
                         FROM entries e
                         JOIN batches b ON e.batch = b.id
                         JOIN contents cb ON cb.id = e.before_id
                         JOIN contents ca ON ca.id = e.after_id
                         WHERE e.batch = ?1 AND e.path_id = ?2 AND e.state != 0
                         ORDER BY e.id DESC LIMIT 1",
                    )?
                    .query_row(params![batch_id, path_id], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, Vec<u8>>(3)?,
                            r.get::<_, Vec<u8>>(4)?,
                            r.get::<_, bool>(5)?,
                        ))
                    })
                    .optional()?;
                let Some((entry_id, started, source_id, before, after, interrupted)) = row else {
                    bail!("批次 batch:{batch_id} 未包含文件 {path} 的记录");
                };
                let hash = if interrupted {
                    hash32_to_hex(&before)
                } else {
                    hash32_to_hex(&after)
                };
                Ok(ResolvedRevision {
                    hash,
                    started: Some(started),
                    source: Some(source_name(source_id).to_owned()),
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
                let Some(path_id) = lookup_path_id(&self.conn, &path)? else {
                    bail!("文件 {path} 的历史中未找到匹配前缀 {prefix} 的版本");
                };
                let (low, high) = hex_prefix_blob_range(&normalized)
                    .ok_or_else(|| anyhow::anyhow!("哈希前缀无效：{prefix}"))?;

                let matches: Vec<(i64, String)> = if let Some(high) = high {
                    let mut stmt = self.conn.prepare_cached(
                        "SELECT c.id, c.hash FROM contents c
                         WHERE c.hash >= ?2 AND c.hash < ?3
                           AND (
                               EXISTS (SELECT 1 FROM entries e WHERE e.path_id = ?1 AND e.state != 0 AND (e.after_id = c.id OR e.before_id = c.id))
                               OR EXISTS (SELECT 1 FROM checkpoint_files cf WHERE cf.path_id = ?1 AND cf.content_id = c.id)
                           )
                         ORDER BY c.hash ASC
                         LIMIT 6",
                    )?;
                    stmt.query_map(params![path_id, low.as_slice(), high.as_slice()], |r| {
                        let blob: Vec<u8> = r.get(1)?;
                        Ok((r.get(0)?, hash32_to_hex(&blob)))
                    })?
                    .collect::<rusqlite::Result<_>>()?
                } else {
                    let mut stmt = self.conn.prepare_cached(
                        "SELECT c.id, c.hash FROM contents c
                         WHERE c.hash >= ?2
                           AND (
                               EXISTS (SELECT 1 FROM entries e WHERE e.path_id = ?1 AND e.state != 0 AND (e.after_id = c.id OR e.before_id = c.id))
                               OR EXISTS (SELECT 1 FROM checkpoint_files cf WHERE cf.path_id = ?1 AND cf.content_id = c.id)
                           )
                         ORDER BY c.hash ASC
                         LIMIT 6",
                    )?;
                    stmt.query_map(params![path_id, low.as_slice()], |r| {
                        let blob: Vec<u8> = r.get(1)?;
                        Ok((r.get(0)?, hash32_to_hex(&blob)))
                    })?
                    .collect::<rusqlite::Result<_>>()?
                };

                let (content_id, hash) = match matches.len() {
                    0 => bail!("文件 {path} 的历史中未找到匹配前缀 {prefix} 的版本"),
                    1 => matches.into_iter().next().unwrap(),
                    _ => {
                        let sample: Vec<&str> = matches
                            .iter()
                            .take(5)
                            .map(|(_, h)| &h[..12.min(h.len())])
                            .collect();
                        bail!(
                            "文件 {path} 中哈希前缀 {prefix} 存在多个匹配：{}",
                            sample.join(", ")
                        );
                    }
                };
                let entry_meta = self
                    .conn
                    .prepare_cached(
                        "SELECT e.id, e.batch, b.started, b.source, e.state = 2
                         FROM entries e JOIN batches b ON e.batch = b.id
                         WHERE e.path_id = ?1 AND e.state != 0 AND (e.after_id = ?2 OR e.before_id = ?2)
                         ORDER BY CASE WHEN e.after_id = ?2 THEN 0 ELSE 1 END, e.id DESC
                         LIMIT 1",
                    )?
                    .query_row(params![path_id, content_id], |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, i64>(3)?,
                            r.get::<_, bool>(4)?,
                        ))
                    })
                    .optional()?;
                if let Some((entry_id, batch_id, started, source_id, interrupted)) = entry_meta {
                    return Ok(ResolvedRevision {
                        hash,
                        started: Some(started),
                        source: Some(source_name(source_id).to_owned()),
                        entry_id: Some(entry_id),
                        batch_id: Some(batch_id),
                        checkpoint: None,
                        interrupted,
                    });
                }
                let cp_meta = self
                    .conn
                    .prepare_cached(
                        "SELECT cp.name, cp.created, cp.source
                         FROM checkpoint_files cf JOIN checkpoints cp ON cp.id = cf.checkpoint
                         WHERE cf.path_id = ?1 AND cf.content_id = ?2
                         ORDER BY cp.id DESC LIMIT 1",
                    )?
                    .query_row(params![path_id, content_id], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    })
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

    /// Search historical text snapshots for a literal substring using SIMD whole-document
    /// pre-filtering and zero-allocation ASCII case folding.
    pub fn search_text(
        &self,
        scope: &SearchScope,
        needle: &str,
        case_sensitive: bool,
        limit: usize,
    ) -> Result<SearchResult> {
        self.search_text_with_cancel(scope, needle, case_sensitive, limit, || false)
    }

    /// Same as `search_text`, with a cooperative cancellation predicate checked per snapshot.
    pub fn search_text_with_cancel<C>(
        &self,
        scope: &SearchScope,
        needle: &str,
        case_sensitive: bool,
        limit: usize,
        mut is_cancelled: C,
    ) -> Result<SearchResult>
    where
        C: FnMut() -> bool,
    {
        ensure!(!needle.is_empty(), "搜索关键词不能为空");
        if needle.contains('\n') || needle.contains('\r') {
            return Ok(SearchResult {
                matches: Vec::new(),
                scanned_snapshots: 0,
                truncated: false,
            });
        }
        let has_non_ascii_cased = !case_sensitive
            && needle
                .chars()
                .any(|c| !c.is_ascii() && (c.is_uppercase() || c.is_lowercase()));
        let has_ascii_alpha = needle.bytes().any(|b| b.is_ascii_alphabetic());
        let use_exact_simd = case_sensitive || (!has_non_ascii_cased && !has_ascii_alpha);
        let use_ascii_ci_simd = !use_exact_simd && !has_non_ascii_cased;

        let finder = use_exact_simd.then(|| memmem::Finder::new(needle.as_bytes()));
        let ascii_ci_lower = use_ascii_ci_simd.then(|| needle.as_bytes().to_ascii_lowercase());
        let unicode_lower = has_non_ascii_cased.then(|| needle.to_lowercase());

        self.search_blobs_streaming(scope, limit, &mut is_cancelled, |text| {
            let bytes = text.as_bytes();
            if let Some(finder) = &finder {
                return collect_matching_lines_memmem(text, bytes, finder);
            }
            if let Some(lower_needle) = &ascii_ci_lower {
                return collect_matching_lines_ascii_ci(text, bytes, lower_needle);
            }
            let lower = unicode_lower.as_deref().unwrap();
            // Whole-document pre-check for non-ASCII case-insensitive search avoids per-line allocs when absent.
            let mut hits = Vec::new();
            let mut line_no = 1usize;
            for line in text.lines() {
                if line.to_lowercase().contains(lower) {
                    hits.push((line_no, line.to_owned()));
                }
                line_no += 1;
            }
            hits
        })
    }

    /// Search historical text snapshots using a custom line predicate, deduplicating content
    /// decompression by content ID and stopping early once `limit` matches are found.
    pub fn search_lines_with<F>(
        &self,
        scope: &SearchScope,
        limit: usize,
        mut is_cancelled: impl FnMut() -> bool,
        mut matcher: F,
    ) -> Result<SearchResult>
    where
        F: FnMut(&str) -> bool,
    {
        self.search_blobs_streaming(scope, limit, &mut is_cancelled, |text| {
            text.lines()
                .enumerate()
                .filter_map(|(idx, line)| matcher(line).then(|| (idx + 1, line.to_owned())))
                .collect()
        })
    }

    fn search_blobs_streaming<C, M>(
        &self,
        scope: &SearchScope,
        limit: usize,
        is_cancelled: &mut C,
        mut scan_text: M,
    ) -> Result<SearchResult>
    where
        C: FnMut() -> bool,
        M: FnMut(&str) -> Vec<(usize, String)>,
    {
        let limit = if limit == 0 { 50 } else { limit.clamp(1, 500) };

        let mut seen_pair: HashSet<(i64, i64)> = HashSet::new();
        let mut blob_cache: HashMap<i64, (String, Vec<(usize, String)>)> = HashMap::new();
        let mut matches = Vec::new();
        let mut scanned_snapshots = 0usize;
        let mut truncated = false;

        let mut process_candidate = |path_id: i64,
                                     path: &str,
                                     content_id: i64,
                                     hash_blob: &[u8],
                                     entry_id: Option<i64>,
                                     batch_id: Option<i64>,
                                     checkpoint: Option<&str>,
                                     started: i64,
                                     source: &str|
         -> Result<bool> {
            if is_cancelled() {
                return Ok(false);
            }
            if !seen_pair.insert((path_id, content_id)) {
                return Ok(true);
            }
            scanned_snapshots += 1;
            let (hash_hex, matched_lines) = match blob_cache.entry(content_id) {
                hash_map::Entry::Occupied(entry) => entry.into_mut(),
                hash_map::Entry::Vacant(entry) => {
                    let bytes = self.reconstruct_by_id(content_id, false)?;
                    let found = scan_text(std::str::from_utf8(&bytes)?);
                    entry.insert((hash32_to_hex(hash_blob), found))
                }
            };

            for (line_number, line_text) in matched_lines.iter() {
                if matches.len() >= limit {
                    truncated = true;
                    return Ok(false);
                }
                matches.push(SearchMatch {
                    path: path.to_owned(),
                    hash: hash_hex.clone(),
                    entry_id,
                    batch_id,
                    checkpoint: checkpoint.map(str::to_owned),
                    started,
                    source: source.to_owned(),
                    line_number: *line_number,
                    line_text: line_text.clone(),
                });
            }
            Ok(true)
        };

        // 1. Stream entries newest-first, tracking the oldest baseline `before_id` per path.
        struct BaselineRow {
            path_id: i64,
            path: String,
            content_id: i64,
            hash_blob: Vec<u8>,
            started: i64,
        }
        let mut baselines: BTreeMap<i64, BaselineRow> = BTreeMap::new();
        let mut keep_going = true;

        let mut sql = String::from(
            "SELECT e.id, e.batch, e.path_id, p.path, e.before_id, cb.hash,
                    e.after_id, ca.hash, e.state = 2, b.started, b.source
             FROM entries e
             JOIN batches b ON e.batch = b.id
             JOIN paths p ON p.id = e.path_id
             JOIN contents cb ON cb.id = e.before_id
             JOIN contents ca ON ca.id = e.after_id
             WHERE e.state != 0",
        );
        let mut sql_params: Vec<Value> = Vec::new();
        append_path_filters(
            &mut sql,
            &mut sql_params,
            scope.path.as_deref(),
            scope.path_prefix.as_deref(),
            "p",
        );
        let has_matching_sources =
            append_source_codes(&mut sql, &mut sql_params, &scope.sources, "b.source");
        if let Some(since) = scope.since {
            sql.push_str(" AND b.started >= ?");
            sql_params.push(Value::Integer(since));
        }
        if let Some(until) = scope.until {
            sql.push_str(" AND b.started <= ?");
            sql_params.push(Value::Integer(until));
        }
        sql.push_str(" ORDER BY e.id DESC");

        if has_matching_sources {
            let mut stmt = self.conn.prepare(&sql)?;
            let mut rows = stmt.query(params_from_iter(sql_params))?;
            while let Some(r) = rows.next()? {
                let entry_id: i64 = r.get(0)?;
                let batch_id: i64 = r.get(1)?;
                let path_id: i64 = r.get(2)?;
                let path: String = r.get(3)?;
                let before_id: i64 = r.get(4)?;
                let before_hash: Vec<u8> = r.get(5)?;
                let after_id: i64 = r.get(6)?;
                let after_hash: Vec<u8> = r.get(7)?;
                let interrupted: bool = r.get(8)?;
                let started: i64 = r.get(9)?;
                let source = source_name(r.get::<_, i64>(10)?);

                // The newer entry's before image may be the only snapshot of an
                // external edit between two saves (timeline GapBefore).
                if !interrupted
                    && let Some(newer) = baselines.get(&path_id)
                    && newer.content_id != after_id
                    && !process_candidate(
                        path_id, &path, newer.content_id, &newer.hash_blob,
                        None, None, None, newer.started, "external",
                    )?
                {
                    keep_going = false;
                    break;
                }
                let (primary_id, primary_hash) = if interrupted {
                    (before_id, before_hash.as_slice())
                } else {
                    (after_id, after_hash.as_slice())
                };
                if !process_candidate(
                    path_id,
                    &path,
                    primary_id,
                    primary_hash,
                    Some(entry_id),
                    Some(batch_id),
                    None,
                    started,
                    source,
                )? {
                    keep_going = false;
                    break;
                }
                baselines.insert(
                    path_id,
                    BaselineRow {
                        path_id,
                        path,
                        content_id: before_id,
                        hash_blob: before_hash,
                        started,
                    },
                );
            }
        }

        if keep_going {
            for baseline in baselines.into_values() {
                if !process_candidate(
                    baseline.path_id,
                    &baseline.path,
                    baseline.content_id,
                    &baseline.hash_blob,
                    None,
                    None,
                    None,
                    baseline.started,
                    "baseline",
                )? {
                    keep_going = false;
                    break;
                }
            }
        }

        // 2. Checkpoints (covers pinned snapshots whose entries may have been pruned).
        if keep_going {
            let mut cp_sql = String::from(
                "SELECT cp.name, cp.created, cp.source, cf.path_id, p.path, cf.content_id, c.hash
                 FROM checkpoint_files cf
                 JOIN checkpoints cp ON cp.id = cf.checkpoint
                 JOIN paths p ON p.id = cf.path_id
                 JOIN contents c ON c.id = cf.content_id
                 WHERE 1=1",
            );
            let mut cp_params: Vec<Value> = Vec::new();
            append_path_filters(
                &mut cp_sql,
                &mut cp_params,
                scope.path.as_deref(),
                scope.path_prefix.as_deref(),
                "p",
            );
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
            cp_sql.push_str(" ORDER BY cp.id DESC, cf.path_id");
            let mut cp_stmt = self.conn.prepare(&cp_sql)?;
            let mut cp_rows = cp_stmt.query(params_from_iter(cp_params))?;
            while let Some(r) = cp_rows.next()? {
                let name: String = r.get(0)?;
                let created: i64 = r.get(1)?;
                let source: String = r.get(2)?;
                let path_id: i64 = r.get(3)?;
                let path: String = r.get(4)?;
                let content_id: i64 = r.get(5)?;
                let hash_blob: Vec<u8> = r.get(6)?;
                if !process_candidate(
                    path_id,
                    &path,
                    content_id,
                    &hash_blob,
                    None,
                    None,
                    Some(&name),
                    created,
                    &source,
                )? {
                    break;
                }
            }
        }

        Ok(SearchResult {
            matches,
            scanned_snapshots,
            truncated,
        })
    }
}

/// Fast SIMD case-sensitive line collector: skips whole document if no match exists,
/// otherwise jumps directly to each matching line without splitting non-matching lines.
fn collect_matching_lines_memmem(
    text: &str,
    bytes: &[u8],
    finder: &memmem::Finder<'_>,
) -> Vec<(usize, String)> {
    let Some(first) = finder.find(bytes) else {
        return Vec::new();
    };
    let mut hits = Vec::new();
    let mut pos = first;
    let mut counted_to = 0usize;
    let mut line_no = 1usize;

    loop {
        let line_start = memrchr(b'\n', &bytes[..pos]).map_or(0, |i| i + 1);
        let line_end = memchr(b'\n', &bytes[pos..]).map_or(bytes.len(), |i| pos + i);
        line_no += count_newlines(&bytes[counted_to..line_start]);
        counted_to = line_start;

        let trimmed_end = if line_end > line_start && bytes[line_end - 1] == b'\r' {
            line_end - 1
        } else {
            line_end
        };
        hits.push((line_no, text[line_start..trimmed_end].to_owned()));

        let next_start = line_end.saturating_add(1);
        if next_start >= bytes.len() {
            break;
        }
        let Some(rel) = finder.find(&bytes[next_start..]) else {
            break;
        };
        pos = next_start + rel;
    }
    hits
}

/// Zero-allocation SIMD ASCII case-insensitive line collector using `memchr2` on the rarest byte.
fn collect_matching_lines_ascii_ci(
    text: &str,
    bytes: &[u8],
    lower_needle: &[u8],
) -> Vec<(usize, String)> {
    if lower_needle.is_empty() {
        return Vec::new();
    }
    let (anchor_idx, anchor_lo, anchor_hi) = pick_rarest_anchor(lower_needle);
    let Some(first) = find_ascii_ci(bytes, lower_needle, anchor_idx, anchor_lo, anchor_hi) else {
        return Vec::new();
    };

    let mut hits = Vec::new();
    let mut pos = first;
    let mut counted_to = 0usize;
    let mut line_no = 1usize;

    loop {
        let line_start = memrchr(b'\n', &bytes[..pos]).map_or(0, |i| i + 1);
        let line_end = memchr(b'\n', &bytes[pos..]).map_or(bytes.len(), |i| pos + i);
        line_no += count_newlines(&bytes[counted_to..line_start]);
        counted_to = line_start;

        let trimmed_end = if line_end > line_start && bytes[line_end - 1] == b'\r' {
            line_end - 1
        } else {
            line_end
        };
        hits.push((line_no, text[line_start..trimmed_end].to_owned()));

        let next_start = line_end.saturating_add(1);
        if next_start >= bytes.len() {
            break;
        }
        let Some(rel) = find_ascii_ci(
            &bytes[next_start..],
            lower_needle,
            anchor_idx,
            anchor_lo,
            anchor_hi,
        ) else {
            break;
        };
        pos = next_start + rel;
    }
    hits
}

fn pick_rarest_anchor(lower_needle: &[u8]) -> (usize, u8, u8) {
    // Prefer non-ASCII/punctuation/digits (very selective) or rarest English letters.
    let rarity = |b: u8| -> u8 {
        match b {
            b' ' | b'\t' => 0,
            b'e' | b't' | b'a' | b'o' | b'i' | b'n' | b's' | b'r' => 1,
            b'h' | b'l' | b'd' | b'c' | b'u' | b'm' => 2,
            b'a'..=b'z' => 3,
            b'0'..=b'9' => 4,
            0x80..=0xff => 6, // UTF-8 multi-byte (e.g. CJK) is highly selective & case-invariant
            _ => 5,           // punctuation like '_', '-', '$'
        }
    };
    let mut best_idx = 0usize;
    let mut best_score = 0u8;
    for (idx, &b) in lower_needle.iter().enumerate() {
        let s = rarity(b);
        if s > best_score {
            best_score = s;
            best_idx = idx;
        }
    }
    let lo = lower_needle[best_idx];
    let hi = lo.to_ascii_uppercase();
    (best_idx, lo, hi)
}

fn find_ascii_ci(
    haystack: &[u8],
    lower_needle: &[u8],
    anchor_idx: usize,
    anchor_lo: u8,
    anchor_hi: u8,
) -> Option<usize> {
    let nlen = lower_needle.len();
    if haystack.len() < nlen {
        return None;
    }
    let end = haystack.len() - nlen + anchor_idx;
    let mut i = anchor_idx;
    while i <= end {
        let offset = if anchor_lo == anchor_hi {
            memchr(anchor_lo, &haystack[i..=end])?
        } else {
            memchr2(anchor_lo, anchor_hi, &haystack[i..=end])?
        };
        let start = i + offset - anchor_idx;
        if haystack[start..start + nlen].eq_ignore_ascii_case(lower_needle) {
            return Some(start);
        }
        i = start + anchor_idx + 1;
    }
    None
}

fn count_newlines(slice: &[u8]) -> usize {
    memchr::memchr_iter(b'\n', slice).count()
}
