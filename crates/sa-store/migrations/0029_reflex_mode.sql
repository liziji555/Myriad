-- 拦截规则先观察再真拦（E4）。已有的规则照旧真拦。
ALTER TABLE reflexes ADD COLUMN mode TEXT NOT NULL DEFAULT 'enforce';
