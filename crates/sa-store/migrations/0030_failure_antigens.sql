-- 失败免疫（E5）：失败签名每出现一次记一条，好算「7 天内出了几次」。
CREATE TABLE IF NOT EXISTS failure_occurrences (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    code        TEXT    NOT NULL,
    detail_hash TEXT    NOT NULL,
    seen_at     INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_failure_occurrences_sig ON failure_occurrences(code, detail_hash, seen_at);

-- 同一个签名反复出现时给主 Bot 起草的规则（起草时不开）。规则被删了 reflex_id 变空，算主 Bot 不要。
CREATE TABLE IF NOT EXISTS reflex_drafts (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    code         TEXT    NOT NULL,
    detail_hash  TEXT    NOT NULL,
    detail       TEXT    NOT NULL,
    reflex_id    TEXT             REFERENCES reflexes(id) ON DELETE SET NULL,
    occurrences  INTEGER NOT NULL,
    created_at   INTEGER NOT NULL,
    announced_at INTEGER
);

CREATE INDEX IF NOT EXISTS idx_reflex_drafts_sig ON reflex_drafts(code, detail_hash, created_at);
