-- 任务的步骤计划表：每次新建或修改计划一行（04 数据与存储 第 4 节）。
CREATE TABLE IF NOT EXISTS plans (
    task_id    TEXT    NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    revision   INTEGER NOT NULL,
    steps_json TEXT    NOT NULL,
    reason     TEXT    NOT NULL DEFAULT '',
    diff_json  TEXT    NOT NULL DEFAULT '[]',
    created_at INTEGER NOT NULL,
    PRIMARY KEY (task_id, revision)
);

CREATE INDEX IF NOT EXISTS idx_plans_task_rev ON plans(task_id, revision DESC);
