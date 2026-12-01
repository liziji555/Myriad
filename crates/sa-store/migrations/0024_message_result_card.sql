-- 为交付消息存储结构化结果卡（01 主控与执行 第 6 节）。
ALTER TABLE messages ADD COLUMN result_card_json TEXT;
