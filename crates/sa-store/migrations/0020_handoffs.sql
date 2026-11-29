-- Bot 之间的跨房间委派（send_to_bot）：一棵协作树。子节点都结束后自动把结果汇报给发起方。
CREATE TABLE bot_handoffs (
    id                TEXT PRIMARY KEY,
    -- 整棵协作树的根，方便按树取。根节点的 root_id 是它自己。
    root_id           TEXT NOT NULL,
    -- 发起方当时正在处理的那件委派（多级嵌套派活）。顶层的为空。
    parent_handoff_id TEXT,
    origin_room_id    TEXT NOT NULL,
    target_room_id    TEXT NOT NULL,
    from_bot_id       TEXT NOT NULL,
    to_bot_id         TEXT NOT NULL,
    -- 发起方说这句话时所在的那条回复。
    origin_message_id TEXT,
    -- 投到接手房间里的那条委派消息。
    target_message_id TEXT,
    -- 接手方看到这一条（委派消息，或之后最近一次子任务回报）之后结束的那一轮，才算在处理它。
    await_seq         INTEGER NOT NULL DEFAULT 0,
    prompt            TEXT NOT NULL,
    mode              TEXT NOT NULL CHECK (mode IN ('wait', 'fire_and_forget')),
    state             TEXT NOT NULL CHECK (state IN ('pending', 'running', 'waiting', 'done', 'failed', 'cancelled')),
    result_summary    TEXT NOT NULL DEFAULT '',
    error             TEXT NOT NULL DEFAULT '',
    depth             INTEGER NOT NULL DEFAULT 1,
    -- 结果已经汇报给发起方（同一批兄弟节点只汇报一次）。
    reported          INTEGER NOT NULL DEFAULT 0 CHECK (reported IN (0, 1)),
    created_at        INTEGER NOT NULL,
    updated_at        INTEGER NOT NULL,
    completed_at      INTEGER
);

CREATE INDEX idx_bot_handoffs_root ON bot_handoffs (root_id);
CREATE INDEX idx_bot_handoffs_parent ON bot_handoffs (parent_handoff_id);
CREATE INDEX idx_bot_handoffs_target_room ON bot_handoffs (target_room_id, state);
CREATE INDEX idx_bot_handoffs_active ON bot_handoffs (state, updated_at);
CREATE INDEX idx_bot_handoffs_origin_message ON bot_handoffs (origin_message_id);
