-- P3-4 自我画像：按「形态 × 角色 × 语言 × Bot × 模型」累计节点成绩；每个节点的预估和结果，用来算校准。
CREATE TABLE self_profile (
    form          TEXT NOT NULL,
    role          TEXT NOT NULL,
    lang          TEXT NOT NULL,
    bot_id        TEXT NOT NULL,
    model         TEXT NOT NULL,
    n             INTEGER NOT NULL,
    success       INTEGER NOT NULL,
    cost_sum      REAL NOT NULL,
    time_sum      INTEGER NOT NULL,
    failures_json TEXT NOT NULL DEFAULT '{}',
    updated_at    INTEGER NOT NULL,
    PRIMARY KEY (form, role, lang, bot_id, model)
);

CREATE TABLE profile_predictions (
    node_id    TEXT PRIMARY KEY,
    version_id TEXT NOT NULL,
    predicted  REAL NOT NULL,
    outcome    INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);

ALTER TABLE plans ADD COLUMN estimate_json TEXT NOT NULL DEFAULT '';
