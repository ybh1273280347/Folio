PRAGMA foreign_keys=ON;
PRAGMA synchronous=FULL;
BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS contents(hash TEXT PRIMARY KEY, size INTEGER NOT NULL, data BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS batches(
    id INTEGER PRIMARY KEY AUTOINCREMENT, source TEXT NOT NULL, started INTEGER NOT NULL, token TEXT
);
CREATE INDEX IF NOT EXISTS by_time ON batches(started);
CREATE TABLE IF NOT EXISTS entries(
    id INTEGER PRIMARY KEY AUTOINCREMENT, batch INTEGER NOT NULL REFERENCES batches ON DELETE CASCADE,
    path TEXT NOT NULL, before TEXT NOT NULL REFERENCES contents, after TEXT NOT NULL REFERENCES contents,
    state TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS by_file ON entries(path,id);
CREATE INDEX IF NOT EXISTS by_batch ON entries(batch);
CREATE INDEX IF NOT EXISTS by_before ON entries(before);
CREATE INDEX IF NOT EXISTS by_after ON entries(after);
CREATE UNIQUE INDEX IF NOT EXISTS writing ON entries(path) WHERE state='pending';
CREATE TABLE IF NOT EXISTS turns(
    batch INTEGER PRIMARY KEY REFERENCES batches ON DELETE CASCADE,
    session TEXT NOT NULL, turn TEXT NOT NULL, UNIQUE(session,turn)
);
CREATE TABLE IF NOT EXISTS agent_files(
    entry INTEGER PRIMARY KEY REFERENCES entries ON DELETE CASCADE,
    original_path TEXT NOT NULL, created INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS checkpoints(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    note TEXT NOT NULL DEFAULT '',
    created INTEGER NOT NULL,
    source TEXT NOT NULL DEFAULT 'user',
    pinned INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX IF NOT EXISTS checkpoints_by_time ON checkpoints(created DESC, id DESC);
CREATE TABLE IF NOT EXISTS checkpoint_files(
    checkpoint INTEGER NOT NULL REFERENCES checkpoints ON DELETE CASCADE,
    path TEXT NOT NULL,
    hash TEXT NOT NULL REFERENCES contents,
    PRIMARY KEY (checkpoint, path)
);
CREATE INDEX IF NOT EXISTS checkpoint_files_by_path ON checkpoint_files(path, checkpoint);
CREATE TABLE IF NOT EXISTS usage(bytes INTEGER NOT NULL);
INSERT INTO usage SELECT 0 WHERE NOT EXISTS (SELECT 1 FROM usage);
CREATE TRIGGER IF NOT EXISTS allocated AFTER INSERT ON contents BEGIN
    UPDATE usage SET bytes=bytes+length(new.data);
END;
CREATE TRIGGER IF NOT EXISTS released AFTER DELETE ON contents BEGIN
    UPDATE usage SET bytes=bytes-length(old.data);
END;
DROP TRIGGER IF EXISTS collect;
CREATE TRIGGER collect AFTER DELETE ON entries BEGIN
    DELETE FROM contents WHERE hash IN (old.before,old.after)
        AND NOT EXISTS (SELECT 1 FROM entries WHERE before=contents.hash OR after=contents.hash)
        AND NOT EXISTS (SELECT 1 FROM checkpoint_files WHERE hash=contents.hash);
END;
DROP TRIGGER IF EXISTS collect_checkpoint;
CREATE TRIGGER collect_checkpoint AFTER DELETE ON checkpoint_files BEGIN
    DELETE FROM contents WHERE hash=old.hash
        AND NOT EXISTS (SELECT 1 FROM entries WHERE before=contents.hash OR after=contents.hash)
        AND NOT EXISTS (SELECT 1 FROM checkpoint_files WHERE hash=contents.hash);
END;
PRAGMA user_version=2;
COMMIT;
