PRAGMA foreign_keys=OFF;
DROP TRIGGER IF EXISTS collect_checkpoint;
DROP TRIGGER IF EXISTS collect_base;
DROP TRIGGER IF EXISTS collect;
DROP TRIGGER IF EXISTS released;
DROP TRIGGER IF EXISTS allocated;
DROP TABLE IF EXISTS checkpoint_files;
DROP TABLE IF EXISTS checkpoints;
DROP TABLE IF EXISTS agent_files;
DROP TABLE IF EXISTS turns;
DROP TABLE IF EXISTS entries;
DROP TABLE IF EXISTS batches;
DROP TABLE IF EXISTS contents;
DROP TABLE IF EXISTS paths;
DROP TABLE IF EXISTS usage;
PRAGMA foreign_keys=ON;
PRAGMA recursive_triggers=ON;

BEGIN IMMEDIATE;

CREATE TABLE paths(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT NOT NULL UNIQUE
);

-- encoding: 0 = standalone zstd, 1 = zstd raw-prefix delta against base_id
-- data is the last column so SQLite never reads BLOB overflow pages on metadata queries.
CREATE TABLE contents(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    hash BLOB NOT NULL UNIQUE,
    raw_size INTEGER NOT NULL,
    stored_size INTEGER NOT NULL,
    encoding INTEGER NOT NULL DEFAULT 0,
    depth INTEGER NOT NULL DEFAULT 0,
    base_id INTEGER REFERENCES contents(id),
    data BLOB NOT NULL
);
CREATE INDEX contents_by_base ON contents(base_id) WHERE base_id IS NOT NULL;

-- source enum: 0=auto, 1=save, 2=restore, 3=external, 4=agent
CREATE TABLE batches(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source INTEGER NOT NULL,
    started INTEGER NOT NULL,
    token TEXT
);
CREATE INDEX batches_by_time ON batches(started, id);

-- state enum: 0=pending, 1=saved, 2=interrupted
CREATE TABLE entries(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    batch INTEGER NOT NULL REFERENCES batches(id) ON DELETE CASCADE,
    path_id INTEGER NOT NULL REFERENCES paths(id),
    before_id INTEGER NOT NULL REFERENCES contents(id),
    after_id INTEGER NOT NULL REFERENCES contents(id),
    state INTEGER NOT NULL
);
CREATE INDEX entries_by_file ON entries(path_id, id);
CREATE INDEX entries_by_batch ON entries(batch, id);
CREATE INDEX entries_by_before ON entries(before_id);
CREATE INDEX entries_by_after ON entries(after_id);
CREATE UNIQUE INDEX entries_writing ON entries(path_id) WHERE state = 0;

CREATE TABLE turns(
    batch INTEGER PRIMARY KEY REFERENCES batches(id) ON DELETE CASCADE,
    session TEXT NOT NULL,
    turn TEXT NOT NULL,
    UNIQUE(session, turn)
);

CREATE TABLE agent_files(
    entry INTEGER PRIMARY KEY REFERENCES entries(id) ON DELETE CASCADE,
    original_path TEXT NOT NULL,
    created INTEGER NOT NULL
);

CREATE TABLE checkpoints(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL UNIQUE,
    note TEXT NOT NULL DEFAULT '',
    created INTEGER NOT NULL,
    source TEXT NOT NULL DEFAULT 'user',
    pinned INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX checkpoints_by_pinned_time ON checkpoints(pinned, created, id);

CREATE TABLE checkpoint_files(
    checkpoint INTEGER NOT NULL REFERENCES checkpoints(id) ON DELETE CASCADE,
    path_id INTEGER NOT NULL REFERENCES paths(id),
    content_id INTEGER NOT NULL REFERENCES contents(id),
    PRIMARY KEY (checkpoint, path_id)
);
CREATE INDEX checkpoint_files_by_path ON checkpoint_files(path_id, checkpoint);
CREATE INDEX checkpoint_files_by_content ON checkpoint_files(content_id);

CREATE TABLE usage(
    bytes INTEGER NOT NULL,
    last_prune INTEGER NOT NULL DEFAULT 0
);
INSERT INTO usage(bytes, last_prune) VALUES (0, 0);

CREATE TRIGGER allocated AFTER INSERT ON contents BEGIN
    UPDATE usage SET bytes = bytes + new.stored_size;
END;

CREATE TRIGGER released AFTER DELETE ON contents BEGIN
    UPDATE usage SET bytes = bytes - old.stored_size;
END;

CREATE TRIGGER collect_base AFTER DELETE ON contents WHEN old.base_id IS NOT NULL BEGIN
    DELETE FROM contents WHERE id = old.base_id
        AND NOT EXISTS (SELECT 1 FROM entries WHERE before_id = contents.id)
        AND NOT EXISTS (SELECT 1 FROM entries WHERE after_id = contents.id)
        AND NOT EXISTS (SELECT 1 FROM checkpoint_files WHERE content_id = contents.id)
        AND NOT EXISTS (SELECT 1 FROM contents c2 WHERE c2.base_id = contents.id);
END;

CREATE TRIGGER collect AFTER DELETE ON entries BEGIN
    DELETE FROM contents WHERE id = old.before_id
        AND NOT EXISTS (SELECT 1 FROM entries WHERE before_id = contents.id)
        AND NOT EXISTS (SELECT 1 FROM entries WHERE after_id = contents.id)
        AND NOT EXISTS (SELECT 1 FROM checkpoint_files WHERE content_id = contents.id)
        AND NOT EXISTS (SELECT 1 FROM contents c2 WHERE c2.base_id = contents.id);
    DELETE FROM contents WHERE id = old.after_id
        AND old.after_id != old.before_id
        AND NOT EXISTS (SELECT 1 FROM entries WHERE before_id = contents.id)
        AND NOT EXISTS (SELECT 1 FROM entries WHERE after_id = contents.id)
        AND NOT EXISTS (SELECT 1 FROM checkpoint_files WHERE content_id = contents.id)
        AND NOT EXISTS (SELECT 1 FROM contents c2 WHERE c2.base_id = contents.id);
END;

CREATE TRIGGER collect_checkpoint AFTER DELETE ON checkpoint_files BEGIN
    DELETE FROM contents WHERE id = old.content_id
        AND NOT EXISTS (SELECT 1 FROM entries WHERE before_id = contents.id)
        AND NOT EXISTS (SELECT 1 FROM entries WHERE after_id = contents.id)
        AND NOT EXISTS (SELECT 1 FROM checkpoint_files WHERE content_id = contents.id)
        AND NOT EXISTS (SELECT 1 FROM contents c2 WHERE c2.base_id = contents.id);
END;

PRAGMA user_version = 3;
COMMIT;
