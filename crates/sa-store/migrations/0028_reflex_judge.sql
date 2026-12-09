-- 传感器正则命中后再问轻量模型的是非题（E3）。空着只看正则。
ALTER TABLE reflexes ADD COLUMN judge TEXT;
