//! P6-4 受保护目录（[03] 第 9 节）：`<数据目录>/protected/` 里放留出集考卷和它的成绩。
//!
//! - 留出集不在 `state.db` 里：进化进程能读数据库和轨迹，但读不到这里。
//! - 进化进程（环境变量 [`ROLE_ENV`] 为 [`ROLE_EVOLUTION`]）碰这里的任何东西都被拒绝并记审计。
//! - 每次核心写进来都重新记一遍所有文件的哈希（`integrity.json`）；读留出集、记成绩之前先核对，
//!   对不上就拒绝并记审计，要人看过后用 `sa replay holdout check --accept` 认可。
//!
//! Bot 的文件工具本来就进不了数据目录（路径围栏）。还没做到的：进化进程用单独的系统用户或只读挂载，
//! 连 shell 都读不到这里（[06] 第 2 节）。

use crate::{compare_versions, Audit, AuditFilter, Engine, EngineError, ReplayComparison, Result};
use sa_store::replay::{ReplayRun, ReplayTask};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const SUITE_HOLDOUT: &str = "holdout";
/// 由核心启动的进程用它说明自己是谁。
pub const ROLE_ENV: &str = "MYRIAD_ROLE";
pub const ROLE_EVOLUTION: &str = "evolution";

const HOLDOUT_DIR: &str = "holdout";
const SCORES: &str = "scores.jsonl";
const INTEGRITY: &str = "integrity.json";

/// 当前进程的身份。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// 核心和人：能读写受保护目录。
    Core,
    /// 进化进程：看不到受保护目录。
    Evolution,
}

impl Role {
    pub fn from_env() -> Self {
        match std::env::var(ROLE_ENV) {
            Ok(role) if role.trim().eq_ignore_ascii_case(ROLE_EVOLUTION) => Self::Evolution,
            _ => Self::Core,
        }
    }
}

/// 受保护目录。所有读写都经过它，先看身份、再核对完整性。
pub struct Protected<'a> {
    engine: &'a Engine,
    root: PathBuf,
    role: Role,
}

impl<'a> Protected<'a> {
    pub fn new(engine: &'a Engine, root: impl Into<PathBuf>, role: Role) -> Self {
        Self {
            engine,
            root: root.into(),
            role,
        }
    }

    /// 留出集里的考卷，按存进来的先后。
    pub fn holdout_tasks(&self) -> Result<Vec<ReplayTask>> {
        self.open("读留出集考卷")?;
        let dir = self.root.join(HOLDOUT_DIR);
        let mut tasks = Vec::new();
        for path in json_files(&dir)? {
            let text = std::fs::read_to_string(&path).map_err(io)?;
            let task: ReplayTask = serde_json::from_str(&text)
                .map_err(|e| EngineError::Invalid(format!("{} 读不了：{e}", path.display())))?;
            tasks.push(task);
        }
        tasks.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        Ok(tasks)
    }

    pub fn holdout_task(&self, id: &str) -> Result<ReplayTask> {
        self.holdout_tasks()?
            .into_iter()
            .find(|task| task.id == id)
            .ok_or_else(|| EngineError::NotFound(format!("留出集里没有考卷 {id}")))
    }

    /// 把历史集里的考卷移进留出集：存进受保护目录，再从数据库里删掉它和它在搜索集上的成绩。
    /// 已经在留出集里的照原样返回。
    pub fn add_holdout(&self, id: &str) -> Result<ReplayTask> {
        self.open("往留出集里加考卷")?;
        let path = self.task_path(id)?;
        let task = match self.engine.get_replay_task(id) {
            Ok(task) => {
                if task.suite != crate::SUITE_HISTORY {
                    return Err(EngineError::Invalid(format!(
                        "{id} 在 {} 集里，只有历史集的考卷能移进留出集",
                        task.suite
                    )));
                }
                let mut moved = task;
                moved.suite = SUITE_HOLDOUT.into();
                if !path.exists() {
                    self.write_file(&path, |file| {
                        serde_json::to_writer_pretty(&mut *file, &moved)
                            .map_err(std::io::Error::other)
                    })?;
                }
                moved
            }
            // 上次写进来了、数据库里还没删掉就断了：这次只补删。
            Err(EngineError::NotFound(_)) if path.exists() => {
                return self.holdout_task(id);
            }
            Err(error) => return Err(error),
        };
        self.engine.remove_replay_task(id)?;
        self.engine.audit(
            Audit::user(HOLDOUT_ADDED, format!("考卷 {id} 移进了留出集"))
                .detail(task.prompt.lines().next().unwrap_or_default()),
        );
        Ok(task)
    }

    /// 留出集上的回放结果，按跑的先后。
    pub fn holdout_runs(&self) -> Result<Vec<ReplayRun>> {
        self.open("读留出集成绩")?;
        let path = self.root.join(SCORES);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io(e)),
        };
        text.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                serde_json::from_str(line)
                    .map_err(|e| EngineError::Invalid(format!("留出集成绩读不了：{e}")))
            })
            .collect()
    }

    /// 记一次留出集上的回放结果。
    pub fn record_holdout_run(&self, run: &ReplayRun) -> Result<()> {
        self.open("记留出集成绩")?;
        let mut line =
            serde_json::to_string(run).map_err(|e| EngineError::Invalid(e.to_string()))?;
        line.push('\n');
        let path = self.root.join(SCORES);
        let result = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .and_then(|mut file| file.write_all(line.as_bytes()));
        result.map_err(io)?;
        self.seal()
    }

    /// 两个配置版本在留出集上的对比。
    pub fn compare_holdout(&self, a: &str, b: &str) -> Result<ReplayComparison> {
        compare_versions(&self.holdout_runs()?, a, b)
    }

    /// 受保护目录和上次记下的哪里对不上；进化进程被拒绝，连有没有改过都不告诉它。
    pub fn check(&self) -> Result<Vec<String>> {
        self.guard("核对受保护目录")?;
        self.problems()
    }

    /// 人看过受保护目录里的改动后认可它：按现在的内容重新记哈希。
    pub fn accept(&self) -> Result<()> {
        self.guard("认可受保护目录的改动")?;
        let problems = self.problems()?;
        self.seal()?;
        if !problems.is_empty() {
            self.engine.audit(
                Audit::user("protected.accepted", "认可了受保护目录里的改动")
                    .detail(problems.join("\n")),
            );
        }
        Ok(())
    }

    /// 先看身份，再核对完整性。
    fn open(&self, what: &str) -> Result<()> {
        self.guard(what)?;
        let problems = self.problems()?;
        if problems.is_empty() {
            return Ok(());
        }
        self.engine.audit(
            Audit::system(
                "protected.tampered",
                format!("受保护目录的内容和上次记下的不一致，拒绝{what}"),
            )
            .detail(problems.join("\n")),
        );
        Err(EngineError::Invalid(format!(
            "受保护目录被改过（{}）。看过没问题后用 sa replay holdout check --accept 认可",
            problems.join("；")
        )))
    }

    fn guard(&self, what: &str) -> Result<()> {
        if self.role == Role::Core {
            return Ok(());
        }
        self.engine.audit(
            Audit::system("protected.denied", format!("进化进程想{what}，被拒绝"))
                .detail(self.root.display().to_string()),
        );
        Err(EngineError::Invalid(format!(
            "进化进程不能{what}：受保护目录只有核心能读写"
        )))
    }

    fn task_path(&self, id: &str) -> Result<PathBuf> {
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            return Err(EngineError::Invalid(format!("考卷编号 {id} 不对")));
        }
        Ok(self.root.join(HOLDOUT_DIR).join(format!("{id}.json")))
    }

    /// 写一个文件（先写临时文件再换上），然后重新记哈希。
    fn write_file(
        &self,
        path: &Path,
        write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
    ) -> Result<()> {
        let dir = path.parent().unwrap_or(&self.root);
        std::fs::create_dir_all(dir).map_err(io)?;
        let temp = path.with_extension("tmp");
        let result = std::fs::File::create(&temp)
            .and_then(|mut file| {
                write(&mut file)?;
                file.sync_all()
            })
            .and_then(|()| std::fs::rename(&temp, path));
        if result.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        result.map_err(io)?;
        self.seal()
    }

    /// 文件对不上的地方，见 [`dir_problems`]。
    fn problems(&self) -> Result<Vec<String>> {
        let filter = AuditFilter {
            action: Some(HOLDOUT_ADDED.into()),
            ..AuditFilter::default()
        };
        let holdout_added = !self.engine.list_audit(&filter, 1)?.entries.is_empty();
        dir_problems(&self.root, holdout_added).map_err(io)
    }

    fn seal(&self) -> Result<()> {
        std::fs::create_dir_all(&self.root).map_err(io)?;
        let hashes = hash_files(&self.root).map_err(io)?;
        let text = serde_json::to_string_pretty(&hashes)
            .map_err(|e| EngineError::Invalid(e.to_string()))?;
        let temp = self.root.join(format!("{INTEGRITY}.tmp"));
        std::fs::write(&temp, text)
            .and_then(|()| std::fs::rename(&temp, self.root.join(INTEGRITY)))
            .map_err(io)
    }
}

/// 往留出集里移考卷时记的审计动作。
pub const HOLDOUT_ADDED: &str = "replay.holdout_added";

/// [`integrity_problems`]，再加上一条：整个目录连同 `integrity.json` 都没了，
/// 而 `holdout_added`（审计里记过往留出集移考卷）说明以前存过，就不当成新装。
pub fn dir_problems(root: &Path, holdout_added: bool) -> std::io::Result<Vec<String>> {
    let problems = integrity_problems(root)?;
    if problems.is_empty() && holdout_added && !root.join(INTEGRITY).exists() {
        return Ok(vec![format!(
            "{INTEGRITY} 和留出集都不见了，以前存过留出集"
        )]);
    }
    Ok(problems)
}

/// 受保护目录和上次记下的哈希哪里对不上，每条一句话；没有问题时为空。目录还不存在算没问题。
pub fn integrity_problems(root: &Path) -> std::io::Result<Vec<String>> {
    let actual = hash_files(root)?;
    let recorded: BTreeMap<String, String> = match std::fs::read_to_string(root.join(INTEGRITY)) {
        Ok(text) => match serde_json::from_str(&text) {
            Ok(map) => map,
            Err(_) => return Ok(vec![format!("{INTEGRITY} 读不了")]),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if actual.is_empty() {
                return Ok(Vec::new());
            }
            return Ok(vec![format!(
                "没有 {INTEGRITY}，却有 {} 个文件",
                actual.len()
            )]);
        }
        Err(e) => return Err(e),
    };
    let mut problems = Vec::new();
    for (path, hash) in &recorded {
        match actual.get(path) {
            None => problems.push(format!("{path} 不见了")),
            Some(now) if now != hash => problems.push(format!("{path} 被改过")),
            Some(_) => {}
        }
    }
    for path in actual.keys().filter(|p| !recorded.contains_key(*p)) {
        problems.push(format!("多了 {path}"));
    }
    Ok(problems)
}

/// 目录下除了 `integrity.json` 和写到一半的临时文件以外每个文件的 SHA-256，键是 `/` 分隔的相对路径。
fn hash_files(root: &Path) -> std::io::Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                stack.push(path);
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            if relative == INTEGRITY || relative.ends_with(".tmp") {
                continue;
            }
            // 符号链接不跟进去，按链接本身算：换了指向也算被改过。
            let bytes = if kind.is_symlink() {
                std::fs::read_link(&path)?
                    .to_string_lossy()
                    .into_owned()
                    .into_bytes()
            } else {
                std::fs::read(&path)?
            };
            out.insert(relative, hex::encode(Sha256::digest(&bytes)));
        }
    }
    Ok(out)
}

fn json_files(dir: &Path) -> Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io(e)),
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry.map_err(io)?.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            files.push(path);
        }
    }
    Ok(files)
}

fn io(error: std::io::Error) -> EngineError {
    EngineError::Invalid(format!("受保护目录读写失败：{error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AuditFilter, SUITE_BASELINE, SUITE_HISTORY};
    use sa_store::Store;

    fn engine_with(tasks: &[(&str, &str)]) -> Engine {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        for (id, suite) in tasks {
            engine
                .import_replay_task(&ReplayTask {
                    id: (*id).into(),
                    suite: (*suite).into(),
                    repo: "/repo".into(),
                    start_commit: "abc".into(),
                    prompt: format!("做 {id}"),
                    checks: vec!["true".into()],
                    source_task: None,
                    created_at: 1,
                })
                .unwrap();
        }
        engine
    }

    fn run(replay: &str, version: &str, verdict: &str) -> ReplayRun {
        ReplayRun {
            id: crate::new_replay_run_id(),
            replay_id: replay.into(),
            task_id: None,
            version_id: Some(version.into()),
            verdict: verdict.into(),
            passed_before: Some(false),
            cost_micros: 0,
            duration_ms: 10,
            cassette_hits: 0,
            cassette_misses: 0,
            checks: vec![],
            note: String::new(),
            created_at: 1,
        }
    }

    fn actions(engine: &Engine) -> Vec<String> {
        engine
            .list_audit(&AuditFilter::default(), 50)
            .unwrap()
            .entries
            .into_iter()
            .map(|e| e.action)
            .collect()
    }

    #[test]
    fn a_holdout_task_leaves_the_database_and_its_scores_stay_in_the_protected_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let engine = engine_with(&[("rt_1", SUITE_HISTORY), ("rt_2", SUITE_BASELINE)]);
        engine
            .record_replay_run(&run("rt_1", "v_a", "failed"))
            .unwrap();
        let protected = Protected::new(&engine, tmp.path(), Role::Core);

        let moved = protected.add_holdout("rt_1").unwrap();
        assert_eq!(moved.suite, SUITE_HOLDOUT);
        assert!(matches!(
            engine.get_replay_task("rt_1"),
            Err(EngineError::NotFound(_))
        ));
        assert!(engine.list_replay_runs(Some("rt_1")).unwrap().is_empty());
        assert!(tmp.path().join("holdout/rt_1.json").is_file());
        assert_eq!(protected.holdout_tasks().unwrap(), [moved]);
        // 基础集的考卷不能挪走。
        assert!(matches!(
            protected.add_holdout("rt_2"),
            Err(EngineError::Invalid(_))
        ));
        assert!(protected.add_holdout("../state").is_err());

        protected
            .record_holdout_run(&run("rt_1", "v_a", "failed"))
            .unwrap();
        protected
            .record_holdout_run(&run("rt_1", "v_b", "passed"))
            .unwrap();
        assert_eq!(protected.holdout_runs().unwrap().len(), 2);
        assert!(engine.list_replay_runs(None).unwrap().is_empty());
        let c = protected.compare_holdout("v_a", "v_b").unwrap();
        assert_eq!((c.pairs, c.success.better), (1, 1));
        assert!(integrity_problems(tmp.path()).unwrap().is_empty());
        assert!(actions(&engine).contains(&HOLDOUT_ADDED.to_string()));
    }

    #[test]
    fn the_evolution_process_is_denied_and_the_denial_is_audited() {
        let tmp = tempfile::tempdir().unwrap();
        let engine = engine_with(&[("rt_1", SUITE_HISTORY)]);
        Protected::new(&engine, tmp.path(), Role::Core)
            .add_holdout("rt_1")
            .unwrap();
        let evolution = Protected::new(&engine, tmp.path(), Role::Evolution);
        assert!(evolution.holdout_tasks().is_err());
        assert!(evolution.holdout_runs().is_err());
        assert!(evolution
            .record_holdout_run(&run("rt_1", "v", "passed"))
            .is_err());
        assert!(evolution.accept().is_err());
        assert!(evolution.check().is_err());
        let denied = actions(&engine)
            .into_iter()
            .filter(|a| a == "protected.denied")
            .count();
        assert_eq!(denied, 5);
        assert!(!tmp.path().join(SCORES).exists());
    }

    #[test]
    fn a_tampered_file_blocks_reads_until_it_is_accepted() {
        let tmp = tempfile::tempdir().unwrap();
        let engine = engine_with(&[("rt_1", SUITE_HISTORY)]);
        let protected = Protected::new(&engine, tmp.path(), Role::Core);
        protected.add_holdout("rt_1").unwrap();
        protected
            .record_holdout_run(&run("rt_1", "v_a", "passed"))
            .unwrap();

        std::fs::write(tmp.path().join(SCORES), "").unwrap();
        std::fs::write(tmp.path().join("extra.txt"), "x").unwrap();
        let problems = integrity_problems(tmp.path()).unwrap();
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(protected.holdout_runs().is_err());
        assert!(protected
            .record_holdout_run(&run("rt_1", "v_b", "passed"))
            .is_err());
        assert!(actions(&engine).contains(&"protected.tampered".to_string()));

        std::fs::remove_file(tmp.path().join("holdout/rt_1.json")).unwrap();
        assert!(integrity_problems(tmp.path())
            .unwrap()
            .iter()
            .any(|p| p.contains("不见了")));

        protected.accept().unwrap();
        assert!(integrity_problems(tmp.path()).unwrap().is_empty());
        assert!(protected.holdout_runs().unwrap().is_empty());
        assert!(actions(&engine).contains(&"protected.accepted".to_string()));
    }

    #[test]
    fn deleting_the_whole_protected_dir_is_not_a_fresh_install() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("protected");
        let engine = engine_with(&[("rt_1", SUITE_HISTORY)]);
        let protected = Protected::new(&engine, &root, Role::Core);
        protected.add_holdout("rt_1").unwrap();

        std::fs::remove_dir_all(&root).unwrap();
        assert!(!protected.check().unwrap().is_empty());
        assert!(protected.holdout_tasks().is_err());
        assert!(actions(&engine).contains(&"protected.tampered".to_string()));

        protected.accept().unwrap();
        assert!(protected.check().unwrap().is_empty());
        assert!(protected.holdout_tasks().unwrap().is_empty());
    }

    #[test]
    fn files_without_an_integrity_record_are_reported() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(integrity_problems(tmp.path()).unwrap().is_empty());
        assert!(integrity_problems(&tmp.path().join("missing"))
            .unwrap()
            .is_empty());
        std::fs::write(tmp.path().join(SCORES), "{}").unwrap();
        assert_eq!(integrity_problems(tmp.path()).unwrap().len(), 1);
    }
}
