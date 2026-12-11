-- T2-2 一键记住：经验的作用域。空是全局，否则是某个项目（本机工作目录或共享目录）。
ALTER TABLE experiences ADD COLUMN scope TEXT;
