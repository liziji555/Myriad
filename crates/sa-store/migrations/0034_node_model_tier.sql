-- 节点实际用的模型档位：画像按它记，不按 Bot 配置的档位。
ALTER TABLE nodes ADD COLUMN model_tier TEXT;
