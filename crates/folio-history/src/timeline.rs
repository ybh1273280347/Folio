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
    let mut revisions: Vec<_> = entries
        .iter()
        .enumerate()
        .flat_map(|(index, entry)| project_entry(entry, None, entries.get(index + 1)))
        .collect();
    revisions.dedup_by(|a, b| a.hash == b.hash);
    revisions
}

// One row of lookahead distinguishes a gap from the oldest baseline. Keep the
// drawer, full log and streamed HEAD~n lookup on the same projection.
fn project_entry(
    entry: &Entry,
    batch_id: Option<i64>,
    older: Option<&Entry>,
) -> impl Iterator<Item = Revision> {
    let snapshot = if entry.interrupted {
        (!entry.before.is_empty()).then(|| Revision {
            entry_id: Some(entry.id),
            batch_id,
            started: entry.started,
            source: entry.source.clone(),
            hash: entry.before.clone(),
            prev_hash: None,
            kind: RevisionKind::InterruptedBefore,
        })
    } else {
        Some(Revision {
            entry_id: Some(entry.id),
            batch_id,
            started: entry.started,
            source: entry.source.clone(),
            hash: entry.after.clone(),
            prev_hash: (!entry.before.is_empty() && entry.before != entry.after)
                .then(|| entry.before.clone()),
            kind: RevisionKind::Snapshot,
        })
    };
    let before = match older {
        _ if entry.interrupted || entry.before.is_empty() => None,
        Some(row) if row.interrupted || row.after == entry.before => None,
        Some(row) => Some(Revision {
            entry_id: None,
            batch_id: None,
            started: entry.started,
            source: "external".to_owned(),
            hash: entry.before.clone(),
            prev_hash: Some(row.after.clone()),
            kind: RevisionKind::GapBefore,
        }),
        None => Some(Revision {
            entry_id: None,
            batch_id: None,
            started: entry.started,
            source: "save".to_owned(),
            hash: entry.before.clone(),
            prev_hash: None,
            kind: RevisionKind::Baseline,
        }),
    };
    snapshot.into_iter().chain(before)
}

impl History {
    pub fn timeline(&self, path: &str) -> Result<Vec<Revision>> {
        let mut revisions = Vec::new();
        self.visit_timeline(path, |rev| {
            revisions.push(rev);
            true
        })?;
        Ok(revisions)
    }

    pub(crate) fn timeline_at(&self, path: &str, mut offset: usize) -> Result<Option<Revision>> {
        let mut hit = None;
        self.visit_timeline(path, |rev| {
            if offset == 0 {
                hit = Some(rev);
                return false;
            }
            offset -= 1;
            true
        })?;
        Ok(hit)
    }

    fn visit_timeline(&self, path: &str, mut visit: impl FnMut(Revision) -> bool) -> Result<()> {
        let Some(path_id) = lookup_path_id(&self.conn, path)? else {
            return Ok(());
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
        let mut rows = stmt.query_map([path_id], |r| {
            let before: Vec<u8> = r.get(4)?;
            let after: Vec<u8> = r.get(5)?;
            Ok((
                Entry {
                    id: r.get(0)?,
                    started: r.get(2)?,
                    source: source_name(r.get(3)?).to_owned(),
                    before: hash32_to_hex(&before),
                    after: hash32_to_hex(&after),
                    interrupted: r.get(6)?,
                },
                r.get::<_, i64>(1)?,
            ))
        })?;
        let mut current = rows.next().transpose()?;
        let mut last_hash = None;
        while let Some((entry, batch)) = current {
            current = rows.next().transpose()?;
            let older = current.as_ref().map(|(row, _)| row);
            for revision in project_entry(&entry, Some(batch), older) {
                if last_hash.as_ref() == Some(&revision.hash) {
                    continue;
                }
                last_hash = Some(revision.hash.clone());
                if !visit(revision) {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}
