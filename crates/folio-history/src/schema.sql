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
CREATE TABLE IF NOT EXISTS usage(bytes INTEGER NOT NULL);
INSERT INTO usage SELECT 0 WHERE NOT EXISTS (SELECT 1 FROM usage);
CREATE TRIGGER IF NOT EXISTS allocated AFTER INSERT ON contents BEGIN
    UPDATE usage SET bytes=bytes+length(new.data);
END;
CREATE TRIGGER IF NOT EXISTS released AFTER DELETE ON contents BEGIN
    UPDATE usage SET bytes=bytes-length(old.data);
END;
CREATE TRIGGER IF NOT EXISTS collect AFTER DELETE ON entries BEGIN
    DELETE FROM contents WHERE hash IN (old.before,old.after)
        AND NOT EXISTS (SELECT 1 FROM entries WHERE before=contents.hash OR after=contents.hash);
END;
COMMIT;
