-- T2-3 事前避坑：经验被提前带进提示词、那一轮也没再犯同样的错的次数。只给以后清理时参考，不算进成绩。
ALTER TABLE experiences ADD COLUMN cites INTEGER NOT NULL DEFAULT 0;
