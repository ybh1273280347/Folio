//! Deduplicated per-file revision timeline shared by UI drawers and headless consumers.
use crate::{Entry, History};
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
        let mut stmt = self.0.prepare(
            "SELECT e.id,e.batch,b.started,b.source,e.before,e.after,e.state='interrupted'
            FROM entries e JOIN batches b ON e.batch=b.id
            WHERE e.path=? AND e.state!='pending' ORDER BY e.id DESC",
        )?;
        let rows: Vec<(Entry, Option<i64>)> = stmt
            .query_map([path], |r| {
                Ok((
                    Entry {
                        id: r.get(0)?,
                        started: r.get(2)?,
                        source: r.get(3)?,
                        before: r.get(4)?,
                        after: r.get(5)?,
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
}
