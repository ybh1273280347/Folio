//! Deduplicated per-file revision timeline shared by UI drawers and headless consumers.
use crate::{Entry, History, hash32_to_hex, lookup_path_id, source_name};
use anyhow::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevisionKind {
    Snapshot,
    InterruptedBefore,
    GapBefore,
    Baseline,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revision {
    pub entry_id: Option<i64>,
    pub batch_id: Option<i64>,
    pub started: i64,
    pub source: String,
    pub hash: String,
    pub prev_hash: Option<String>,
    pub kind: RevisionKind,
}

/// Build a deduplicated, noise-free revision timeline from raw entries ordered newest-first.
pub fn build_timeline(entries: &[Entry]) -> Vec<Revision> {
    build_timeline_with_batches(entries.iter().map(|entry| (entry, None)))
}

pub(crate) fn build_timeline_with_batches<'a>(
    items: impl IntoIterator<Item = (&'a Entry, Option<i64>)>,
) -> Vec<Revision> {
    let entries: Vec<(&'a Entry, Option<i64>)> = items.into_iter().collect();
    let mut revisions: Vec<Revision> = Vec::new();

    for (index, &(entry, batch_id)) in entries.iter().enumerate() {
        if !entry.interrupted {
            let duplicate = revisions.last().is_some_and(|v| v.hash == entry.after);
            if !duplicate {
                let prev_hash = (!entry.before.is_empty() && entry.before != entry.after)
                    .then(|| entry.before.clone());
                revisions.push(Revision {
                    entry_id: Some(entry.id),
                    batch_id,
                    started: entry.started,
                    source: entry.source.clone(),
                    hash: entry.after.clone(),
                    prev_hash,
                    kind: RevisionKind::Snapshot,
                });
            }
        } else if !entry.before.is_empty()
            && revisions.last().is_none_or(|v| v.hash != entry.before)
        {
            revisions.push(Revision {
                entry_id: Some(entry.id),
                batch_id,
                started: entry.started,
                source: entry.source.clone(),
                hash: entry.before.clone(),
                prev_hash: None,
                kind: RevisionKind::InterruptedBefore,
            });
        }

        // Only emit an intermediate `before` snapshot when there is a real discontinuity.
        let is_oldest = index + 1 == entries.len();
        if !is_oldest
            && !entry.interrupted
            && !entry.before.is_empty()
            && entries
                .get(index + 1)
                .is_some_and(|(older, _)| !older.interrupted && older.after != entry.before)
            && revisions.last().is_none_or(|v| v.hash != entry.before)
        {
            let older_hash = entries
                .get(index + 1)
                .filter(|(older, _)| !older.interrupted && older.after != entry.before)
                .map(|(older, _)| older.after.clone());
            revisions.push(Revision {
                entry_id: None,
                batch_id: None,
                started: entry.started,
                source: "external".to_owned(),
                hash: entry.before.clone(),
                prev_hash: older_hash,
                kind: RevisionKind::GapBefore,
            });
        }
    }

    // Keep one clean baseline snapshot at the bottom so the pre-history file state is always recoverable.
    if let Some(&(oldest, _)) = entries.last()
        && !oldest.before.is_empty()
        && revisions.last().is_none_or(|v| v.hash != oldest.before)
    {
        revisions.push(Revision {
            entry_id: None,
            batch_id: None,
            started: oldest.started,
            source: "save".to_owned(),
            hash: oldest.before.clone(),
            prev_hash: None,
            kind: RevisionKind::Baseline,
        });
    }

    revisions
}

impl History {
    /// Return the deduplicated revision timeline for a single file, newest first.
    pub fn timeline(&self, path: &str) -> Result<Vec<Revision>> {
        let Some(path_id) = lookup_path_id(&self.conn, path)? else {
            return Ok(Vec::new());
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT e.id, e.batch, b.started, b.source, cb.hash, ca.hash, e.state = 2
             FROM entries e
             JOIN batches b ON e.batch = b.id
             JOIN contents cb ON cb.id = e.before_id
             JOIN contents ca ON ca.id = e.after_id
             WHERE e.path_id = ?1 AND e.state != 0
             ORDER BY e.id DESC",
        )?;
        let rows: Vec<(Entry, Option<i64>)> = stmt
            .query_map([path_id], |r| {
                let before_blob: Vec<u8> = r.get(4)?;
                let after_blob: Vec<u8> = r.get(5)?;
                Ok((
                    Entry {
                        id: r.get(0)?,
                        started: r.get(2)?,
                        source: source_name(r.get::<_, i64>(3)?).to_owned(),
                        before: hash32_to_hex(&before_blob),
                        after: hash32_to_hex(&after_blob),
                        interrupted: r.get(6)?,
                    },
                    Some(r.get::<_, i64>(1)?),
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(build_timeline_with_batches(
            rows.iter().map(|(entry, batch)| (entry, *batch)),
        ))
    }

    /// Stream only enough entries from SQLite to resolve `HEAD~offset` without loading full history.
    pub(crate) fn timeline_at(&self, path: &str, offset: usize) -> Result<Option<Revision>> {
        let Some(path_id) = lookup_path_id(&self.conn, path)? else {
            return Ok(None);
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT e.id, e.batch, b.started, b.source, cb.hash, ca.hash, e.state = 2
             FROM entries e
             JOIN batches b ON e.batch = b.id
             JOIN contents cb ON cb.id = e.before_id
             JOIN contents ca ON ca.id = e.after_id
             WHERE e.path_id = ?1 AND e.state != 0
             ORDER BY e.id DESC",
        )?;
        let mut rows = stmt.query([path_id])?;
        let mut prev_row: Option<(Entry, i64)> = None;
        let mut last_emitted_hash: Option<String> = None;
        let mut count = 0usize;

        let mut emit = |rev: Revision| -> Option<Revision> {
            if last_emitted_hash.as_deref() == Some(rev.hash.as_str()) {
                return None;
            }
            last_emitted_hash = Some(rev.hash.clone());
            if count == offset {
                return Some(rev);
            }
            count += 1;
            None
        };

        while let Some(r) = rows.next()? {
            let before_blob: Vec<u8> = r.get(4)?;
            let after_blob: Vec<u8> = r.get(5)?;
            let cur = (
                Entry {
                    id: r.get(0)?,
                    started: r.get(2)?,
                    source: source_name(r.get::<_, i64>(3)?).to_owned(),
                    before: hash32_to_hex(&before_blob),
                    after: hash32_to_hex(&after_blob),
                    interrupted: r.get(6)?,
                },
                r.get::<_, i64>(1)?,
            );
            if let Some((prev, prev_batch)) = prev_row.replace(cur) {
                if !prev.interrupted {
                    let prev_hash = (!prev.before.is_empty() && prev.before != prev.after)
                        .then(|| prev.before.clone());
                    if let Some(hit) = emit(Revision {
                        entry_id: Some(prev.id),
                        batch_id: Some(prev_batch),
                        started: prev.started,
                        source: prev.source.clone(),
                        hash: prev.after.clone(),
                        prev_hash,
                        kind: RevisionKind::Snapshot,
                    }) {
                        return Ok(Some(hit));
                    }
                    let older = &prev_row.as_ref().unwrap().0;
                    if !prev.before.is_empty() && !older.interrupted && older.after != prev.before {
                        if let Some(hit) = emit(Revision {
                            entry_id: None,
                            batch_id: None,
                            started: prev.started,
                            source: "external".to_owned(),
                            hash: prev.before.clone(),
                            prev_hash: Some(older.after.clone()),
                            kind: RevisionKind::GapBefore,
                        }) {
                            return Ok(Some(hit));
                        }
                    }
                } else if !prev.before.is_empty() {
                    if let Some(hit) = emit(Revision {
                        entry_id: Some(prev.id),
                        batch_id: Some(prev_batch),
                        started: prev.started,
                        source: prev.source.clone(),
                        hash: prev.before.clone(),
                        prev_hash: None,
                        kind: RevisionKind::InterruptedBefore,
                    }) {
                        return Ok(Some(hit));
                    }
                }
            }
        }

        // Flush the oldest entry and baseline.
        if let Some((oldest, oldest_batch)) = prev_row {
            if !oldest.interrupted {
                let prev_hash = (!oldest.before.is_empty() && oldest.before != oldest.after)
                    .then(|| oldest.before.clone());
                if let Some(hit) = emit(Revision {
                    entry_id: Some(oldest.id),
                    batch_id: Some(oldest_batch),
                    started: oldest.started,
                    source: oldest.source.clone(),
                    hash: oldest.after.clone(),
                    prev_hash,
                    kind: RevisionKind::Snapshot,
                }) {
                    return Ok(Some(hit));
                }
            } else if !oldest.before.is_empty() {
                if let Some(hit) = emit(Revision {
                    entry_id: Some(oldest.id),
                    batch_id: Some(oldest_batch),
                    started: oldest.started,
                    source: oldest.source.clone(),
                    hash: oldest.before.clone(),
                    prev_hash: None,
                    kind: RevisionKind::InterruptedBefore,
                }) {
                    return Ok(Some(hit));
                }
            }

            if !oldest.before.is_empty() {
                if let Some(hit) = emit(Revision {
                    entry_id: None,
                    batch_id: None,
                    started: oldest.started,
                    source: "save".to_owned(),
                    hash: oldest.before.clone(),
                    prev_hash: None,
                    kind: RevisionKind::Baseline,
                }) {
                    return Ok(Some(hit));
                }
            }
        }

        Ok(None)
    }
}
