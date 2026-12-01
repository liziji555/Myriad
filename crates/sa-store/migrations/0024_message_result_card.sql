-- P1-6 结构化结果卡（01 主控与执行 第 6 节）：
-- 1. 在交付消息上持久化完整的结构化结果卡 JSON（含受体积约束的 Diff 快照）；
-- 2. 在 step_checks 上同步持久化实测通过/失败计数与摘要，避免跨次重试丢失前序已通过步骤的计数。
ALTER TABLE messages ADD COLUMN result_card_json TEXT;
ALTER TABLE step_checks ADD COLUMN passed INTEGER;
ALTER TABLE step_checks ADD COLUMN failed INTEGER;
ALTER TABLE step_checks ADD COLUMN detail TEXT NOT NULL DEFAULT '';
