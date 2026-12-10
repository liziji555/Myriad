-- 失败免疫（P5-4）：草稿拿历史轨迹回放验证的结果。verified_at 为空表示还没验；verify_passed 为空表示没有可回放的失败轨迹。
ALTER TABLE reflex_drafts ADD COLUMN verified_at INTEGER;
ALTER TABLE reflex_drafts ADD COLUMN verify_passed INTEGER;
ALTER TABLE reflex_drafts ADD COLUMN verify_note TEXT NOT NULL DEFAULT '';

-- 升级前的草稿已经交给主 Bot 处理，不再回放、也不替它开。
UPDATE reflex_drafts SET verified_at = created_at, verify_note = '升级前起草的，没有回放验证';
