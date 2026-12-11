-- T3-4：候选一键试用（5 单）与自动/手动回滚状态
ALTER TABLE candidates ADD COLUMN rollback_version TEXT NOT NULL DEFAULT '';
ALTER TABLE candidates ADD COLUMN trial_target INTEGER NOT NULL DEFAULT 5;
ALTER TABLE candidates ADD COLUMN trial_completed INTEGER NOT NULL DEFAULT 0;
ALTER TABLE candidates ADD COLUMN trial_failures INTEGER NOT NULL DEFAULT 0;
ALTER TABLE candidates ADD COLUMN trial_consecutive_failures INTEGER NOT NULL DEFAULT 0;
