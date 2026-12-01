-- 节点统一索引表与失败签名累计表（01 第 1.2/4.1 节、04 第 4 节）。
CREATE TABLE IF NOT EXISTS nodes (
    id              TEXT    PRIMARY KEY,
    source_kind     TEXT    NOT NULL,
    source_id       TEXT    NOT NULL,
    room_id         TEXT    NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
    task_id         TEXT             REFERENCES tasks(id) ON DELETE CASCADE,
    step_id         TEXT,
    bot_id          TEXT    NOT NULL,
    version_id      TEXT    NOT NULL DEFAULT '',
    state           TEXT    NOT NULL,
    verdict         TEXT,
    verdict_note    TEXT    NOT NULL DEFAULT '',
    signatures_json TEXT    NOT NULL DEFAULT '[]',
    retry_of        TEXT             REFERENCES nodes(id) ON DELETE SET NULL,
    cost            REAL    NOT NULL DEFAULT 0.0,
    started_at      INTEGER NOT NULL,
    ended_at        INTEGER,
    trajectory_path TEXT    NOT NULL DEFAULT ''
);

CREATE INDEX IF NOT EXISTS idx_nodes_task ON nodes(task_id, started_at);
CREATE INDEX IF NOT EXISTS idx_nodes_source ON nodes(source_kind, source_id);
CREATE INDEX IF NOT EXISTS idx_nodes_room ON nodes(room_id, started_at);

CREATE TABLE IF NOT EXISTS failure_signatures (
    code        TEXT    NOT NULL,
    detail_hash TEXT    NOT NULL,
    detail      TEXT    NOT NULL,
    first_seen  INTEGER NOT NULL,
    last_seen   INTEGER NOT NULL,
    count       INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (code, detail_hash)
);

CREATE INDEX IF NOT EXISTS idx_failure_signatures_code ON failure_signatures(code, count DESC);
