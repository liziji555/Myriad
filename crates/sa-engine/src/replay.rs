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
