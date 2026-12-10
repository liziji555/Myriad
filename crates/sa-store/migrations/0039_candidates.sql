-- P7-1：进化候选。进化 Bot 在父版本的工作副本上只改一处、写清为什么，提交成一个候选版本。
CREATE TABLE candidates (
    id TEXT PRIMARY KEY,
    -- 候选版本（`versions.id`），state 为「候选」，不是 HEAD。
    version_id TEXT NOT NULL UNIQUE,
    parent_version TEXT NOT NULL,
    -- 改法（框架 03 第 4.2 节），例如「文本梯度」「路由调整」。
    method TEXT NOT NULL,
    -- 改的是哪一项的哪个条目。
    item TEXT NOT NULL,
    entry TEXT NOT NULL,
    -- 改了什么、为什么。
    note TEXT NOT NULL,
    state TEXT NOT NULL,
    -- 淘汰、上线时的理由。
    reason TEXT NOT NULL,
    created_by TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX candidates_created ON candidates (created_at);
