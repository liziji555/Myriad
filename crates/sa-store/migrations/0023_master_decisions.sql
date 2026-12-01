-- 主控动作决策与重试做法记录表（01 主控与执行 第 1.3 节）。
CREATE TABLE IF NOT EXISTS master_decisions (
    id             TEXT    PRIMARY KEY,
    room_id        TEXT    NOT NULL REFERENCES rooms(id) ON DELETE CASCADE,
    task_id        TEXT             REFERENCES tasks(id) ON DELETE CASCADE,
    step_id        TEXT,
    node_id        TEXT             REFERENCES nodes(id) ON DELETE SET NULL,
    action         TEXT    NOT NULL,
    reason         TEXT    NOT NULL DEFAULT '',
    approach_kind  TEXT    NOT NULL DEFAULT 'initial',
    approach_key   TEXT    NOT NULL DEFAULT '',
    approach_note  TEXT    NOT NULL DEFAULT '',
    model_tier     TEXT,
    situation_json TEXT    NOT NULL DEFAULT '{}',
    created_at     INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_master_decisions_task ON master_decisions(task_id, created_at);
CREATE INDEX IF NOT EXISTS idx_master_decisions_room ON master_decisions(room_id, created_at);

-- 绑定到任务的当前待答主控提问卡：覆盖追问并在用户回复恢复时一次性消费并清除。
CREATE TABLE IF NOT EXISTS task_pending_questions (
    task_id    TEXT    PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE,
    message_id TEXT    NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    updated_at INTEGER NOT NULL
);
