-- 切换配置版本前的规则全集：切换时还在跑的节点继续按这份规则判断，节点都结束后清掉。
CREATE TABLE reflex_snapshots (
    activated_at  INTEGER NOT NULL,
    reflexes_json TEXT NOT NULL
);
