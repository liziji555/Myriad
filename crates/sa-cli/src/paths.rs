use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

/// 数据目录里各个文件的位置。
#[derive(Debug, Clone)]
pub struct DataDir {
    root: PathBuf,
}

impl DataDir {
    /// 用户指定的目录优先；否则用系统的应用数据目录（Windows 下是 `%APPDATA%\superagent`）。
    pub fn resolve(explicit: Option<PathBuf>) -> Result<Self> {
        let root = match explicit {
            Some(path) => path,
            None => dirs::data_dir()
                .context("找不到系统的应用数据目录，请用 --data-dir 指定")?
                .join("superagent"),
        };
        Ok(Self { root })
    }

    /// 没指定数据目录时，`sa url` 先看这个文件：里面是正在跑的 `sa serve` 用的数据目录。
    /// 它总在默认的数据目录里，这样不知道服务用了哪个目录也找得到。
    pub fn serving_note() -> Result<PathBuf> {
        Ok(Self::resolve(None)?.root.join("serving"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 建数据目录（连同缺的上级）。新建出来的目录只有当前用户能进：里面有令牌、数据库和会话记录。
    /// 已经存在的目录不动它的权限。
    pub fn create(&self) -> std::io::Result<()> {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&self.root)
    }

    pub fn config(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn database(&self) -> PathBuf {
        self.root.join("state.db")
    }

    /// `sa serve` 运行期间持有的锁，保证一个数据目录同时只有一个服务在写。
    pub fn lock(&self) -> PathBuf {
        self.root.join("serve.lock")
    }

    /// `sa serve` 实际监听的地址（即使通过 `--port` 覆盖端口也会如实写入），服务退出时自动清理。
    pub fn server_addr(&self) -> PathBuf {
        self.root.join("server.addr")
    }

    /// 会话记录，一个会话一个 `.jsonl` 文件。
    pub fn sessions(&self) -> PathBuf {
        self.root.join("sessions")
    }

    /// 任务的独立工作目录，一个任务一个子目录。
    pub fn work(&self) -> PathBuf {
        self.root.join("work")
    }

    /// 可选的系统提示词。有这个文件就用它，没有就用内置的。
    /// 技能放在这里：`<名字>/SKILL.md` 或者 `<名字>.md`。
    pub fn skills(&self) -> PathBuf {
        self.root.join("skills")
    }

    /// 插件根目录（`<数据目录>/plugins/`，含 `plugins.lock` 与各插件版本目录）。
    pub fn plugins(&self) -> PathBuf {
        self.root.join("plugins")
    }

    pub fn chat_prompt(&self) -> PathBuf {
        self.root.join("prompts").join("chat.md")
    }

    /// 在界面里填的模型密钥：模型服务的名字 → 密钥。只有当前用户能读。
    pub fn model_keys(&self) -> PathBuf {
        self.root.join("model-keys.toml")
    }

    /// 录下的模型响应（`sa cassette stats` 看命中）。
    pub fn cassettes(&self) -> PathBuf {
        self.root.join("cassettes")
    }

    /// 回放用的独立目录：一次重跑一个 `<编号>/`，跑完就删。
    pub fn replay_runs(&self) -> PathBuf {
        self.root.join("replay").join("runs")
    }

    /// 受保护目录：留出集考卷、它的成绩和完整性记录。进化进程读不到（P6-4）。
    pub fn protected(&self) -> PathBuf {
        self.root.join("protected")
    }

    pub fn token(&self) -> PathBuf {
        self.root.join("token")
    }
}
