-- 主 Bot 只显示名字和职务：还没改过的默认职务「主控中枢」换成「总管」。
UPDATE bots SET role = '总管' WHERE is_master = 1 AND role = '主控中枢';
