-- 跨房间派活：一个 Bot 把一件事交给另一个 Bot，在对方的房间里做，做完回报。
-- 派出去的活还能再往下派，所以是一棵树：root_id 是树根，parent_handoff_id 是上一级。
CREATE TABLE bot_handoffs (
    id                TEXT PRIMARY KEY,
    root_id           TEXT NOT NULL,
    parent_handoff_id TEXT REFERENCES bot_handoffs (id) ON DELETE CASCADE,
    origin_room_id    TEXT NOT NULL REFERENCES rooms (id) ON DELETE CASCADE,
    target_room_id    TEXT NOT NULL REFERENCES rooms (id) ON DELETE CASCADE,
    from_bot_id       TEXT NOT NULL REFERENCES bots (id) ON DELETE CASCADE,
    to_bot_id         TEXT NOT NULL REFERENCES bots (id) ON DELETE CASCADE,
    origin_message_id TEXT,
    target_message_id TEXT,
    prompt            TEXT NOT NULL,
    mode              TEXT NOT NULL CHECK (mode IN ('wait', 'fire_and_forget')),
    state             TEXT NOT NULL CHECK (state IN ('pending', 'running', 'waiting', 'done', 'failed', 'cancelled')),
    result_summary    TEXT NOT NULL DEFAULT '',
    error             TEXT NOT NULL DEFAULT '',
    depth             INTEGER NOT NULL DEFAULT 1,
    created_at        INTEGER NOT NULL,
    updated_at        INTEGER NOT NULL,
    completed_at      INTEGER
) STRICT;

CREATE INDEX idx_bot_handoffs_root ON bot_handoffs (root_id);
CREATE INDEX idx_bot_handoffs_parent ON bot_handoffs (parent_handoff_id);
CREATE INDEX idx_bot_handoffs_target_room ON bot_handoffs (target_room_id, state);
CREATE INDEX idx_bot_handoffs_active ON bot_handoffs (state, updated_at);
