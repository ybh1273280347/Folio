//! Durable per-space history of document writes.
#[cfg(test)]
mod tests;
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, time::SystemTime};

const MONTH: i64 = 30 * 86400;
const LIMIT: i64 = 512 * 1024 * 1024;

pub fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        write!(&mut out, "{byte:02x}").expect("writing to a String cannot fail");
    }
    out
}

pub struct History(Connection);

#[derive(Debug)]
pub struct Entry {
    pub id: i64,
    pub started: i64,
    pub source: String,
    pub before: String,
    pub after: String,
    pub interrupted: bool,
}

pub enum Source<'a> {
    Auto(&'a str),
    Save,
    Restore,
    External,
}

impl History {
    pub fn open(path: &Path) -> Result<Self> {
        fs::create_dir_all(path.parent().unwrap())?;
        let db = Connection::open(path)?;
        db.execute_batch(include_str!("schema.sql"))?;
        Ok(Self(db))
    }

    /// Call under the same writer lock as prepare and finish. Never infer a
    /// successful save from a missing file or an unreadable revision.
    pub fn reconcile(&mut self, path: &str, disk: &str) -> Result<()> {
        let pending = self
            .0
            .query_row(
                "SELECT id, before, after FROM entries WHERE path=? AND state='pending'",
                [path],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?;
        if let Some((id, before, after)) = pending {
            if disk == after {
                self.finish(id)?;
            } else if disk == before {
                self.cancel(id)?;
            } else {
                self.0
                    .execute("UPDATE entries SET state='interrupted' WHERE id=?", [id])?;
            }
        }
        Ok(())
    }

    pub fn observe(&mut self, path: &str, before: &[u8], disk: &[u8]) -> Result<()> {
        let revision = sha256_hex(disk);
        self.reconcile(path, &revision)?;
        let last = self
            .0
            .query_row(
                "SELECT after FROM entries WHERE path=? AND state='saved' ORDER BY id DESC LIMIT 1",
                [path],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        if last.as_ref() != Some(&revision) && before != disk {
            let id = self.prepare(path, Source::External, before, disk)?;
            self.finish(id)?;
        }
        Ok(())
    }

    pub fn prepare(
        &mut self,
        path: &str,
        source: Source,
        before: &[u8],
        after: &[u8],
    ) -> Result<i64> {
        let (kind, group) = match source {
            Source::Auto(token) => ("auto", Some(token)),
            Source::Save => ("save", None),
            Source::Restore => ("restore", None),
            Source::External => ("external", None),
        };
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)?
            .as_secs() as i64;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let hashes = [sha256_hex(before), sha256_hex(after)];
        for (hash, bytes) in hashes.iter().zip([before, after]) {
            if !tx
                .prepare("SELECT 1 FROM contents WHERE hash=?")?
                .exists([hash])?
            {
                let data = zstd::bulk::compress(bytes, 1)?;
                tx.execute(
                    "INSERT INTO contents VALUES (?,?,?)",
                    params![hash, bytes.len() as i64, data],
                )?;
            }
        }
        tx.execute(
            "INSERT INTO batches(source,started,token) VALUES (?,?,?)",
            params![kind, now, group],
        )?;
        let batch = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO entries(batch,path,before,after,state) VALUES (?,?,?,?,'pending')",
            params![batch, path, hashes[0], hashes[1]],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(id)
    }

    pub fn cancel(&mut self, id: i64) -> Result<()> {
        self.0.execute("DELETE FROM batches WHERE id=(SELECT batch FROM entries WHERE id=? AND state='pending')",[id])?;
        Ok(())
    }

    pub fn finish(&mut self, id: i64) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (batch, now, previous) = tx.query_row(
            "SELECT b.id,b.started,(
                SELECT p.id FROM entries p JOIN batches pb ON pb.id=p.batch
                WHERE p.id=(SELECT max(id) FROM entries WHERE path=e.path AND id<e.id)
                  AND p.state='saved' AND p.after=e.before AND pb.token=b.token
                  AND b.started-pb.started BETWEEN 0 AND 299
             ) FROM entries e JOIN batches b ON e.batch=b.id WHERE e.id=? AND e.state='pending'",
            [id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            },
        )?;
        if let Some(previous) = previous {
            tx.execute(
                "UPDATE entries SET after=(SELECT after FROM entries WHERE id=?) WHERE id=?",
                [id, previous],
            )?;
            tx.execute("DELETE FROM batches WHERE id=?", [batch])?;
        } else {
            tx.execute("UPDATE entries SET state='saved' WHERE id=?", [id])?;
        }
        Self::prune(&tx, now, LIMIT)?;
        tx.commit()?;
        Ok(())
    }

    fn prune(db: &Connection, now: i64, limit: i64) -> Result<()> {
        db.execute(
            "DELETE FROM batches WHERE started<=? AND NOT EXISTS
            (SELECT 1 FROM entries WHERE batch=batches.id AND state='pending')",
            [now - MONTH],
        )?;
        while db.query_row("SELECT bytes FROM usage", [], |r| r.get::<_, i64>(0))? > limit {
            if db.execute(
                "DELETE FROM batches WHERE id=(SELECT id FROM batches WHERE NOT EXISTS
                (SELECT 1 FROM entries WHERE batch=batches.id AND state='pending')
                ORDER BY started,id LIMIT 1)",
                [],
            )? == 0
            {
                break;
            }
        }
        Ok(())
    }

    pub fn relocate(&mut self, moves: &[(String, String)], folder: bool) -> Result<()> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (old, new) in moves {
            if folder {
                tx.execute(
                    "UPDATE entries SET path=?1 || substr(path,length(?2)+1)
                    WHERE substr(path,1,length(?2)+1)=?2 || '/'",
                    params![new, old],
                )?;
            } else {
                tx.execute("UPDATE entries SET path=? WHERE path=?", params![new, old])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn entries(&self, path: &str) -> Result<Vec<Entry>> {
        let mut stmt = self.0.prepare(
            "SELECT e.id,b.started,b.source,e.before,e.after,e.state='interrupted'
            FROM entries e JOIN batches b ON e.batch=b.id
            WHERE e.path=? AND e.state!='pending' ORDER BY e.id DESC",
        )?;
        Ok(stmt
            .query_map([path], |r| {
                Ok(Entry {
                    id: r.get(0)?,
                    started: r.get(1)?,
                    source: r.get(2)?,
                    before: r.get(3)?,
                    after: r.get(4)?,
                    interrupted: r.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn content(&self, hash: &str) -> Result<Vec<u8>> {
        let (len, data) =
            self.0
                .query_row("SELECT size,data FROM contents WHERE hash=?", [hash], |r| {
                    Ok((r.get::<_, u32>(0)? as usize, r.get::<_, Vec<u8>>(1)?))
                })?;
        ensure!(len <= 4 * 1024 * 1024, "历史版本大小异常");
        let bytes = zstd::bulk::decompress(&data, len)?;
        ensure!(
            bytes.len() == len && sha256_hex(&bytes) == hash,
            "历史版本校验失败"
        );
        Ok(bytes)
    }
}
