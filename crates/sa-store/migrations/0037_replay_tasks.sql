-- P6-1 回放任务：验收通过的代码任务存成一道考卷，之后在独立 worktree 里从起始提交重跑。
CREATE TABLE replay_tasks (
    id TEXT PRIMARY KEY,
    suite TEXT NOT NULL,
    repo TEXT NOT NULL,
    start_commit TEXT NOT NULL,
    prompt TEXT NOT NULL,
    -- 验收命令的 JSON 数组，每条单独跑。
    checks TEXT NOT NULL,
    source_task TEXT UNIQUE,
    created_at INTEGER NOT NULL
);
CREATE INDEX replay_tasks_suite ON replay_tasks (suite, created_at);
