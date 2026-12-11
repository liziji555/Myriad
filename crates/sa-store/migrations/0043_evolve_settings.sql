-- 进化档位与每日预算上限（单行配置表，默认仅提炼模式、每日预算 $1.00）。
CREATE TABLE IF NOT EXISTS evolve_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    mode TEXT NOT NULL DEFAULT 'distill_only',
    daily_budget_usd REAL NOT NULL DEFAULT 1.0,
    updated_at INTEGER NOT NULL DEFAULT 0
);
