-- P3-3 配置版本：内容寻址的对象（blob、tree），版本索引和当前正式版本。
CREATE TABLE version_objects (
    hash TEXT PRIMARY KEY,
    body TEXT NOT NULL
);

CREATE TABLE versions (
    seq          INTEGER PRIMARY KEY,
    id           TEXT NOT NULL UNIQUE,
    hash         TEXT NOT NULL,
    parents_json TEXT NOT NULL,
    core         TEXT NOT NULL,
    state        TEXT NOT NULL,
    created_by   TEXT NOT NULL,
    change       TEXT NOT NULL,
    method       TEXT NOT NULL,
    items_json   TEXT NOT NULL,
    created_at   INTEGER NOT NULL
);

CREATE TABLE version_head (
    singleton  INTEGER PRIMARY KEY CHECK (singleton = 1),
    version_id TEXT NOT NULL
);
