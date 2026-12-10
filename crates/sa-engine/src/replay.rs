//! P6-1 回放任务：验收通过的代码任务存成一道考卷（[04] 第 7 节）。
//!
//! 能存的任务要在 git 仓库里开过 worktree（有起始提交），而且有能执行的验收命令：
//! 计划步骤里通过了的客观验收命令，加上任务验收条件里写成命令的那条。
//! 前 [`BASELINE_SIZE`] 道进基础集，之后的进历史集。

use crate::{now_ms, Engine, EngineError, Result};
use sa_protocol::{TaskId, TaskState};
use sa_store::replay::{self as store, ReplayRun, ReplayTask};
use sa_store::tasks;

pub const SUITE_BASELINE: &str = "baseline";
pub const SUITE_HISTORY: &str = "history";
/// 基础集的题数（[03] 第 5 节：冒烟和不退步两道门用它）。
pub const BASELINE_SIZE: u32 = 10;
const WORKTREE: &str = "worktree";

impl Engine {
    /// 把一个验收通过的任务存成回放任务。已经存过的返回原来那道；不能存的在内层 `Err` 里说明原因。
    pub fn save_replay_task(
        &self,
        task_id: &TaskId,
    ) -> Result<std::result::Result<ReplayTask, String>> {
        let task = self.get_task(task_id)?;
        if task.state != TaskState::Done {
            return Err(EngineError::Invalid(
                "只有验收通过的任务才能存成回放任务".into(),
            ));
        }
        if let Some(saved) = self.store.read(|c| store::by_source(c, task_id))? {
            return Ok(Ok(saved));
        }
        let Some(workdir) = self.store.read(|c| tasks::workdir(c, task_id))? else {
            return Ok(Err("任务没有独立工作目录".into()));
        };
        if workdir.kind != WORKTREE || workdir.base_ref.trim().is_empty() {
            return Ok(Err("任务不是在 git 仓库里做的，没有起始提交".into()));
        }
        // 按验收时那版计划的步骤顺序取，只取命令没换过、而且通过了的。
        let passed = self.list_step_checks(task_id)?;
        let steps = self
            .latest_plan(task_id)?
            .map(|plan| plan.steps)
            .unwrap_or_default();
        let from_steps = steps.iter().filter_map(|step| {
            let command = crate::extract_executable_check(&step.check)?;
            let (status, saved) = passed.get(&step.id)?;
            (status == "passed" && *saved == command).then_some(command)
        });
        let mut checks: Vec<String> = vec![];
        let from_acceptance = crate::extract_executable_check(&task.acceptance);
        for command in from_steps.chain(from_acceptance) {
            let command = command.trim().to_string();
            if !checks.contains(&command) {
                checks.push(command);
            }
        }
        if checks.is_empty() {
            return Ok(Err("任务没有能执行的验收命令".into()));
        }
        let mut prompt = format!("{}\n\n{}", task.title.trim(), task.scope.trim());
        if !task.acceptance.trim().is_empty() {
            prompt.push_str(&format!("\n\n验收：{}", task.acceptance.trim()));
        }
        let replay = self.store.write(|tx| {
            if let Some(saved) = store::by_source(tx, task_id)? {
                return Ok(saved);
            }
            let suite = if store::count(tx, SUITE_BASELINE)? < BASELINE_SIZE {
                SUITE_BASELINE
            } else {
                SUITE_HISTORY
            };
            let replay = ReplayTask {
                id: format!("rt_{}", uuid::Uuid::now_v7().simple()),
                suite: suite.into(),
                repo: workdir.source.clone(),
                start_commit: workdir.base_ref.trim().to_string(),
                prompt: prompt.trim().to_string(),
                checks,
                source_task: Some(task_id.clone()),
                created_at: now_ms(),
            };
            store::insert(tx, &replay)?;
            Ok(replay)
        })?;
        Ok(Ok(replay))
    }

    /// 按存进来的先后列出回放任务；`suite` 为空时列出全部。
    pub fn list_replay_tasks(&self, suite: Option<&str>) -> Result<Vec<ReplayTask>> {
        Ok(self.store.read(|c| store::list(c, suite))?)
    }

    pub fn get_replay_task(&self, id: &str) -> Result<ReplayTask> {
        self.store
            .read(|c| store::get(c, id))?
            .ok_or_else(|| EngineError::NotFound(format!("没有回放任务 {id}")))
    }

    /// 直接存一道考卷（导入用）。编号、建立时间照原样存。
    pub fn import_replay_task(&self, replay: &ReplayTask) -> Result<()> {
        Ok(self.store.write(|tx| store::insert(tx, replay))?)
    }

    /// 记下一次重跑的结果。
    pub fn record_replay_run(&self, run: &ReplayRun) -> Result<()> {
        Ok(self.store.write(|tx| store::insert_run(tx, run))?)
    }

    /// 按跑的先后列出回放结果；`replay_id` 为空时列出全部。
    pub fn list_replay_runs(&self, replay_id: Option<&str>) -> Result<Vec<ReplayRun>> {
        Ok(self.store.read(|c| store::list_runs(c, replay_id))?)
    }
}

/// 新的回放结果编号。和任务编号一样的形状，录制时会被换成占位符，两次重跑的请求才对得上。
pub fn new_replay_run_id() -> String {
    format!("rr_{}", uuid::Uuid::now_v7().simple())
}

/// 两个配置版本在同一批考卷上的一项指标。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MetricComparison {
    /// 版本 A 的值：成功率是比例，花费是每道题的平均元数，用时是中位数秒数。
    pub a: f64,
    pub b: f64,
    /// B 相对 A 的变化 `(b - a) / a`；A 为 0 时为空。
    pub change: Option<f64>,
    /// 按考卷配对：B 比 A 好、差、一样的道数。
    pub better: u32,
    pub worse: u32,
    pub ties: u32,
    /// 单侧符号检验「B 比 A 好」的 p 值，持平的不计。
    pub p_value: f64,
}

/// `sa replay compare` 的结果（[03] 第 5 节第 3 道门用它）。
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ReplayComparison {
    pub version_a: String,
    pub version_b: String,
    /// 两个版本都跑过、都没出错的考卷数。
    pub pairs: u32,
    /// 两边都跑过、但至少一边没跑起来（`error`）的考卷数，不算进对比。
    pub errored: u32,
    /// 只有一个版本跑过的考卷数。
    pub unpaired: u32,
    pub success: MetricComparison,
    pub cost: MetricComparison,
    pub duration: MetricComparison,
}

impl Engine {
    /// 比较两个配置版本的回放结果。版本可以只给编号开头；`suite` 只看这个任务集。
    pub fn compare_replay_versions(
        &self,
        a: &str,
        b: &str,
        suite: Option<&str>,
    ) -> Result<ReplayComparison> {
        let mut runs = self.list_replay_runs(None)?;
        if let Some(suite) = suite {
            let ids: std::collections::HashSet<String> = self
                .list_replay_tasks(Some(suite))?
                .into_iter()
                .map(|t| t.id)
                .collect();
            runs.retain(|run| ids.contains(&run.replay_id));
        }
        compare_versions(&runs, a, b)
    }

    /// 删掉一道考卷和它的回放结果。
    pub fn remove_replay_task(&self, id: &str) -> Result<()> {
        Ok(self.store.write(|tx| store::delete(tx, id))?)
    }
}

/// 按考卷配对比较 `runs` 里的两个版本（编号开头即可）。没有两边都跑成的考卷时报错，不给一组全是 0 的指标。
pub fn compare_versions(runs: &[ReplayRun], a: &str, b: &str) -> Result<ReplayComparison> {
    let version_a = run_version(runs, a)?;
    let version_b = run_version(runs, b)?;
    if version_a == version_b {
        return Err(EngineError::Invalid(format!(
            "两边是同一个版本 {version_a}"
        )));
    }
    let comparison = compare_runs(runs, &version_a, &version_b);
    if comparison.pairs == 0 {
        return Err(EngineError::Invalid(format!(
            "两个版本没有都跑成的考卷（出错 {} 道、只有一边跑过 {} 道），没法比较",
            comparison.errored, comparison.unpaired
        )));
    }
    Ok(comparison)
}

/// 回放结果里以 `prefix` 开头的那个版本编号。
fn run_version(runs: &[ReplayRun], prefix: &str) -> Result<String> {
    let prefix = prefix.trim();
    if runs
        .iter()
        .any(|run| run.version_id.as_deref() == Some(prefix))
    {
        return Ok(prefix.to_string());
    }
    let mut found: Vec<&str> = runs
        .iter()
        .filter_map(|run| run.version_id.as_deref())
        .filter(|id| !prefix.is_empty() && id.starts_with(prefix))
        .collect();
    found.sort_unstable();
    found.dedup();
    match found.as_slice() {
        [one] => Ok((*one).to_string()),
        [] => Err(EngineError::NotFound(format!(
            "没有用版本 {prefix} 跑过的回放结果"
        ))),
        _ => Err(EngineError::Invalid(format!(
            "{prefix} 对得上好几个版本：{}",
            found.join("、")
        ))),
    }
}

/// 每道考卷取两个版本各自最近的一次结果，按考卷配对比较。`runs` 要按跑的先后排。
pub fn compare_runs(runs: &[ReplayRun], version_a: &str, version_b: &str) -> ReplayComparison {
    use std::collections::BTreeMap;
    let latest = |version: &str| {
        let mut by_replay: BTreeMap<&str, &ReplayRun> = BTreeMap::new();
        for run in runs
            .iter()
            .filter(|r| r.version_id.as_deref() == Some(version))
        {
            by_replay.insert(&run.replay_id, run);
        }
        by_replay
    };
    let (runs_a, runs_b) = (latest(version_a), latest(version_b));
    let mut pairs = Vec::new();
    let mut errored = 0;
    for (replay, a) in &runs_a {
        let Some(b) = runs_b.get(replay) else {
            continue;
        };
        if a.verdict == "error" || b.verdict == "error" {
            errored += 1;
        } else {
            pairs.push((*a, *b));
        }
    }
    let paired = pairs.len() as u32 + errored;
    let unpaired = runs_a.len() as u32 + runs_b.len() as u32 - 2 * paired;

    let passed = |run: &ReplayRun| run.verdict == "passed";
    let count = pairs.len().max(1) as f64;
    let side = |b: bool| -> Vec<&ReplayRun> {
        pairs.iter().map(|(x, y)| if b { *y } else { *x }).collect()
    };
    let (side_a, side_b) = (side(false), side(true));
    let rate = |runs: &[&ReplayRun]| runs.iter().filter(|r| passed(r)).count() as f64 / count;
    let mean_cost =
        |runs: &[&ReplayRun]| runs.iter().map(|r| r.cost_micros).sum::<i64>() as f64 / count / 1e6;
    let median_secs =
        |runs: &[&ReplayRun]| median(runs.iter().map(|r| r.duration_ms).collect()) / 1e3;
    let success = metric(
        rate(&side_a),
        rate(&side_b),
        pairs
            .iter()
            .map(|(a, b)| (passed(b) as i64).cmp(&(passed(a) as i64))),
    );
    let cost = metric(
        mean_cost(&side_a),
        mean_cost(&side_b),
        pairs.iter().map(|(a, b)| a.cost_micros.cmp(&b.cost_micros)),
    );
    let duration = metric(
        median_secs(&side_a),
        median_secs(&side_b),
        pairs.iter().map(|(a, b)| a.duration_ms.cmp(&b.duration_ms)),
    );
    ReplayComparison {
        version_a: version_a.to_string(),
        version_b: version_b.to_string(),
        pairs: pairs.len() as u32,
        errored,
        unpaired,
        success,
        cost,
        duration,
    }
}

/// `outcomes` 里每道题一个结果：`Greater` 表示 B 更好。
fn metric(a: f64, b: f64, outcomes: impl Iterator<Item = std::cmp::Ordering>) -> MetricComparison {
    let (mut better, mut worse, mut ties) = (0, 0, 0);
    for outcome in outcomes {
        match outcome {
            std::cmp::Ordering::Greater => better += 1,
            std::cmp::Ordering::Less => worse += 1,
            std::cmp::Ordering::Equal => ties += 1,
        }
    }
    MetricComparison {
        a,
        b,
        change: (a != 0.0).then(|| (b - a) / a),
        better,
        worse,
        ties,
        p_value: sign_test(better, worse),
    }
}

fn median(mut values: Vec<i64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_unstable();
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid] as f64
    } else {
        (values[mid - 1] + values[mid]) as f64 / 2.0
    }
}

/// 单侧符号检验：`better + worse` 道里 B 至少好 `better` 道的概率（每道各一半可能）。
pub fn sign_test(better: u32, worse: u32) -> f64 {
    let n = better + worse;
    if n == 0 {
        return 1.0;
    }
    // 对数里逐项算二项概率，题多时也不会下溢。
    let mut ln_pmf = -(n as f64) * std::f64::consts::LN_2;
    let mut tail = 0.0;
    for i in 0..=n {
        if i >= better {
            tail += ln_pmf.exp();
        }
        if i < n {
            ln_pmf += ((n - i) as f64 / (i + 1) as f64).ln();
        }
    }
    tail.min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_store::Store;

    fn run(replay: &str, version: &str, verdict: &str, cost: i64, ms: i64, at: i64) -> ReplayRun {
        ReplayRun {
            id: format!("rr_{replay}_{version}_{at}"),
            replay_id: replay.into(),
            task_id: None,
            version_id: Some(version.into()),
            verdict: verdict.into(),
            passed_before: Some(false),
            cost_micros: cost,
            duration_ms: ms,
            cassette_hits: 0,
            cassette_misses: 0,
            checks: Vec::new(),
            note: String::new(),
            created_at: at,
        }
    }

    #[test]
    fn the_sign_test_gives_the_one_sided_binomial_tail() {
        assert_eq!(sign_test(0, 0), 1.0);
        assert!((sign_test(5, 0) - 1.0 / 32.0).abs() < 1e-12);
        assert!((sign_test(9, 1) - 11.0 / 1024.0).abs() < 1e-12);
        assert!((sign_test(0, 3) - 1.0).abs() < 1e-12);
        assert!(sign_test(2000, 0) >= 0.0);
        assert!((sign_test(500, 500) - 0.5).abs() < 0.02);
    }

    #[test]
    fn runs_are_paired_by_replay_task_using_each_versions_latest_run() {
        let runs = vec![
            // rt_1：A 早先过了一次，最近一次没过；B 过了。
            run("rt_1", "va", "passed", 100, 1000, 1),
            run("rt_1", "va", "failed", 300, 4000, 2),
            run("rt_1", "vb", "passed", 100, 2000, 3),
            run("rt_2", "va", "passed", 200, 3000, 4),
            run("rt_2", "vb", "passed", 100, 1000, 5),
            run("rt_3", "va", "failed", 100, 1000, 6),
            run("rt_3", "vb", "failed", 100, 1000, 7),
            // rt_4：B 没跑起来，不算；rt_5 只有 A 跑过。
            run("rt_4", "va", "passed", 100, 1000, 8),
            run("rt_4", "vb", "error", 0, 10, 9),
            run("rt_5", "va", "passed", 100, 1000, 10),
        ];
        let c = compare_runs(&runs, "va", "vb");
        assert_eq!((c.pairs, c.errored, c.unpaired), (3, 1, 1));
        assert!((c.success.a - 1.0 / 3.0).abs() < 1e-12);
        assert!((c.success.b - 2.0 / 3.0).abs() < 1e-12);
        assert_eq!(
            (c.success.better, c.success.worse, c.success.ties),
            (1, 0, 2)
        );
        assert!((c.success.p_value - 0.5).abs() < 1e-12);
        assert!((c.cost.a - 200.0 / 1e6).abs() < 1e-12);
        assert!((c.cost.b - 100.0 / 1e6).abs() < 1e-12);
        assert_eq!(c.cost.change, Some(-0.5));
        assert_eq!((c.cost.better, c.cost.worse, c.cost.ties), (2, 0, 1));
        assert_eq!((c.duration.a, c.duration.b), (3.0, 1.0));
        assert_eq!(
            (c.duration.better, c.duration.worse, c.duration.ties),
            (2, 0, 1)
        );
    }

    #[test]
    fn versions_are_found_by_prefix_and_a_suite_limits_the_tasks() {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        for (id, suite) in [("rt_1", SUITE_BASELINE), ("rt_2", SUITE_HISTORY)] {
            engine
                .import_replay_task(&ReplayTask {
                    id: id.into(),
                    suite: suite.into(),
                    repo: "/repo".into(),
                    start_commit: "abc".into(),
                    prompt: "做点事".into(),
                    checks: vec!["true".into()],
                    source_task: None,
                    created_at: 1,
                })
                .unwrap();
        }
        let mut at = 0;
        for replay in ["rt_1", "rt_2"] {
            for (version, verdict) in [("v_aaa1", "failed"), ("v_bbb2", "passed")] {
                at += 1;
                engine
                    .record_replay_run(&run(replay, version, verdict, 0, 1000, at))
                    .unwrap();
            }
        }
        let all = engine.compare_replay_versions("v_a", "v_b", None).unwrap();
        assert_eq!(
            (all.version_a.as_str(), all.version_b.as_str()),
            ("v_aaa1", "v_bbb2")
        );
        assert_eq!((all.pairs, all.success.better), (2, 2));
        let base = engine
            .compare_replay_versions("v_a", "v_b", Some(SUITE_BASELINE))
            .unwrap();
        assert_eq!(base.pairs, 1);
        assert!(matches!(
            engine.compare_replay_versions("v_", "v_b", None),
            Err(EngineError::Invalid(_))
        ));
        assert!(matches!(
            engine.compare_replay_versions("v_c", "v_b", None),
            Err(EngineError::NotFound(_))
        ));
        assert!(matches!(
            engine.compare_replay_versions("v_b", "v_bbb2", None),
            Err(EngineError::Invalid(_))
        ));
        // 完整编号刚好是另一个编号的开头时，用完整的那个。
        engine
            .record_replay_run(&run("rt_1", "v_bbb", "passed", 0, 1000, 10))
            .unwrap();
        let exact = engine
            .compare_replay_versions("v_aaa1", "v_bbb", None)
            .unwrap();
        assert_eq!((exact.version_b.as_str(), exact.pairs), ("v_bbb", 1));
        // 没有两边都跑成的考卷时报错，不给一组全是 0 的指标。
        engine
            .record_replay_run(&run("rt_1", "v_ccc", "error", 0, 10, 11))
            .unwrap();
        assert!(matches!(
            engine.compare_replay_versions("v_aaa1", "v_ccc", None),
            Err(EngineError::Invalid(_))
        ));
    }
}
