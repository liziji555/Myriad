-- P6-2：回放结果。一道考卷在一个配置版本上重跑一次记一行，轨迹跟着重跑出来的任务走。
CREATE TABLE replay_runs (
    id TEXT PRIMARY KEY,
    replay_id TEXT NOT NULL REFERENCES replay_tasks (id) ON DELETE CASCADE,
    -- 重跑时开的任务；没开成时为空。
    task_id TEXT,
    -- 跑的时候的正式配置版本，还没有版本时为空。
    version_id TEXT,
    verdict TEXT NOT NULL CHECK (verdict IN ('passed', 'failed', 'error')),
    -- 起始提交上验收命令是不是已经全过了：1 是（这道题考不出改动），0 不是，空表示没查成。
    passed_before INTEGER,
    cost_micros INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL,
    cassette_hits INTEGER NOT NULL,
    cassette_misses INTEGER NOT NULL,
    -- 每条验收命令的结果，JSON 数组。
    checks TEXT NOT NULL,
    -- 任务停在哪、出了什么错。
    note TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX replay_runs_replay ON replay_runs (replay_id, created_at);
