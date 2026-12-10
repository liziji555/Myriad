-- P5-1 经验库（03 自进化 第 3 节、04 第 4 节）：策略、技能、抗体和知识页，全文检索用三字切分，中文也能搜。
CREATE TABLE experiences (
    id            TEXT    PRIMARY KEY,
    kind          TEXT    NOT NULL,
    origin        TEXT    NOT NULL,
    state         TEXT    NOT NULL,
    body          TEXT    NOT NULL,
    body_key      TEXT    NOT NULL,
    code          TEXT,
    detail_hash   TEXT,
    source_task   TEXT,
    evidence_json TEXT    NOT NULL DEFAULT '[]',
    uses          INTEGER NOT NULL DEFAULT 0,
    wins          INTEGER NOT NULL DEFAULT 0,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);

CREATE UNIQUE INDEX idx_experiences_body ON experiences(kind, body_key);
CREATE INDEX idx_experiences_sig ON experiences(state, code, detail_hash);

CREATE VIRTUAL TABLE experiences_fts USING fts5(
    body, content = 'experiences', content_rowid = 'rowid', tokenize = 'trigram'
);

CREATE TRIGGER experiences_fts_insert AFTER INSERT ON experiences BEGIN
    INSERT INTO experiences_fts (rowid, body) VALUES (new.rowid, new.body);
END;
CREATE TRIGGER experiences_fts_delete AFTER DELETE ON experiences BEGIN
    INSERT INTO experiences_fts (experiences_fts, rowid, body) VALUES ('delete', old.rowid, old.body);
END;
CREATE TRIGGER experiences_fts_update AFTER UPDATE OF body ON experiences BEGIN
    INSERT INTO experiences_fts (experiences_fts, rowid, body) VALUES ('delete', old.rowid, old.body);
    INSERT INTO experiences_fts (rowid, body) VALUES (new.rowid, new.body);
END;

CREATE TABLE knowledge_pages (
    id            TEXT    PRIMARY KEY,
    title         TEXT    NOT NULL,
    body          TEXT    NOT NULL,
    evidence_json TEXT    NOT NULL DEFAULT '[]',
    source_task   TEXT,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);

CREATE VIRTUAL TABLE knowledge_fts USING fts5(
    title, body, content = 'knowledge_pages', content_rowid = 'rowid', tokenize = 'trigram'
);

CREATE TRIGGER knowledge_fts_insert AFTER INSERT ON knowledge_pages BEGIN
    INSERT INTO knowledge_fts (rowid, title, body) VALUES (new.rowid, new.title, new.body);
END;
CREATE TRIGGER knowledge_fts_delete AFTER DELETE ON knowledge_pages BEGIN
    INSERT INTO knowledge_fts (knowledge_fts, rowid, title, body) VALUES ('delete', old.rowid, old.title, old.body);
END;
CREATE TRIGGER knowledge_fts_update AFTER UPDATE OF title, body ON knowledge_pages BEGIN
    INSERT INTO knowledge_fts (knowledge_fts, rowid, title, body) VALUES ('delete', old.rowid, old.title, old.body);
    INSERT INTO knowledge_fts (rowid, title, body) VALUES (new.rowid, new.title, new.body);
END;
