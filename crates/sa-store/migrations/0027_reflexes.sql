-- 反射规则：传感器、组合、拦截（03 第 6 节失败免疫）。输入和抑制按顺序存成 JSON 数组。
CREATE TABLE IF NOT EXISTS reflexes (
    id              TEXT    PRIMARY KEY,
    name            TEXT    NOT NULL,
    kind            TEXT    NOT NULL,
    bot_id          TEXT             REFERENCES bots(id) ON DELETE CASCADE,
    room_id         TEXT             REFERENCES rooms(id) ON DELETE CASCADE,
    event           TEXT,
    tool            TEXT,
    pattern         TEXT,
    op              TEXT    NOT NULL DEFAULT 'and',
    inputs_json     TEXT    NOT NULL DEFAULT '[]',
    inhibitors_json TEXT    NOT NULL DEFAULT '[]',
    message         TEXT    NOT NULL DEFAULT '',
    lifespan        TEXT    NOT NULL DEFAULT 'session',
    enabled         INTEGER NOT NULL DEFAULT 1,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

-- 哪条规则在哪个会话里亮着。`scope` 是会话 ID；保持到永久的规则用 '*'。
-- `seq` 是亮起的先后，按顺序组合靠它判断谁先谁后；`chain_pos`/`chain_seq` 是按顺序组合走到第几步。
CREATE TABLE IF NOT EXISTS reflex_state (
    scope     TEXT    NOT NULL,
    reflex_id TEXT    NOT NULL REFERENCES reflexes(id) ON DELETE CASCADE,
    active    INTEGER NOT NULL DEFAULT 0,
    seq       INTEGER NOT NULL DEFAULT 0,
    chain_pos INTEGER NOT NULL DEFAULT 0,
    chain_seq INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (scope, reflex_id)
);

-- Bot 回复里触发的提醒要等到它下一轮才能看到，先存在这里。
CREATE TABLE IF NOT EXISTS reflex_pending (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    scope      TEXT    NOT NULL,
    note       TEXT    NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_reflex_pending_scope ON reflex_pending(scope, id);

-- 每次提醒、拦下、放行记一条，只记是哪条规则、在哪、什么时候，不记原文。
CREATE TABLE IF NOT EXISTS reflex_hits (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    reflex_id  TEXT    NOT NULL REFERENCES reflexes(id) ON DELETE CASCADE,
    outcome    TEXT    NOT NULL,
    room_id    TEXT,
    bot_id     TEXT,
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_reflex_hits_reflex ON reflex_hits(reflex_id, created_at);
