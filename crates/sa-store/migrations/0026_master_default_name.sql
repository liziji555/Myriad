-- 主 Bot 的默认名字从「助手」改成「Butler」；已经有 Bot 叫 Butler 的就不动。
UPDATE bots SET name = 'Butler'
WHERE is_master = 1
  AND name = '助手'
  AND NOT EXISTS (SELECT 1 FROM bots AS other WHERE lower(other.name) = 'butler');
