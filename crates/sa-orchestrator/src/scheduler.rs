//! 计划与任务调度器（01 主控与执行 第 2.1–2.2 节）：
//!
//! - 就绪条件：`needs` 全部完成（`StepStatus::Done`）。
//! - 并行/串行规则由步骤的 `effect` 和 `touches` 决定：
//!   - `pure` 和 `read` 步骤可以并行；
//!   - 两个就绪步骤 `touches` 有交集且至少一个是 `write` 时，只放一个；
//!   - `external` 步骤一律串行（并按审批规则处理）；
//!   - 并行的 `write` 步骤各自使用独立任务目录和分支，合并由后续步骤负责。
//! - 同时运行的节点数受三个上限约束：房间 `max_parallel_bots`、全局并行数、剩余预算。

use crate::room::db;
use crate::workdir;
use sa_engine::{Engine, PlanStepPatch, Workdir};
use sa_protocol::{PlanRevision, PlanStep, RoomId, StepEffect, StepStatus, TaskId};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// 调度器的三道并行与预算上限（01 主控与执行 第 2.2 节）。
#[derive(Debug, Clone, PartialEq)]
pub struct SchedulerLimits {
    /// 单个房间最多同时运行的节点/Bot 数。
    pub room_max_parallel: usize,
    /// 全局最多同时运行的节点数。
    pub global_max_parallel: usize,
    /// 当前剩余可用预算（货币单位）；`None` 表示不限，小于等于 0 时拒绝新派发。
    pub remaining_budget: Option<f64>,
}

impl Default for SchedulerLimits {
    fn default() -> Self {
        Self {
            room_max_parallel: crate::DEFAULT_MAX_PARALLEL_BOTS,
            global_max_parallel: crate::MAX_PARALLEL_RUNS,
            remaining_budget: None,
        }
    }
}

/// 一个正在占用调度槽位的运行节点（任务级或步骤级）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveSlot {
    pub room_id: RoomId,
    /// 所属工作目录（归一化路径；空串表示未限定工作目录，保守视为可能重叠）。
    pub workspace: String,
    pub task_id: TaskId,
    pub step_id: Option<String>,
    pub effect: StepEffect,
    pub touches: Vec<String>,
}

/// 单个计划的调度视图：哪些就绪步骤可立即并行派出、哪些因 `effect`/`touches` 冲突需串行等待、哪些受上限约束暂缓。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanScheduleSummary {
    pub runnable_step_ids: Vec<String>,
    pub deferred_by_conflict: Vec<(String, String)>,
    pub deferred_by_limits: Vec<String>,
}

/// 归一化 `touches` 路径条目，供交集检测使用：
/// - 统一分隔符为 `/`；
/// - 词法消解 `.` 与 `..`（若 `..` 越过根目录则保守退化为整仓通配 `"*"`）；
/// - 截断到第一个通配符段（`*`/`?`/`[`）之前的目录前缀；
/// - 空串、`.`、`*` 等均映射为整仓通配 `"*"`。
pub fn normalize_touch_path(raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    let trimmed = trimmed.trim_start_matches('/');
    if trimmed.is_empty() || trimmed == "." || trimmed == "./" || trimmed == "*" || trimmed == "**"
    {
        return "*".to_string();
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            if parts.pop().is_none() {
                return "*".to_string();
            }
            continue;
        }
        if seg.contains('*') || seg.contains('?') || seg.contains('[') {
            break;
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        "*".to_string()
    } else {
        parts.join("/")
    }
}

/// 归一化工作目录路径，用于判断两个任务/步骤是否操作同一仓库或父子目录。
pub fn normalize_workspace_path(raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    let trimmed = trimmed.strip_prefix("//?/").unwrap_or(&trimmed);
    let trimmed = trimmed.trim_end_matches('/');
    trimmed.to_string()
}

/// 判断两个工作目录是否存在交集（相同路径、父子目录或任意一方为空）。
pub fn workspaces_overlap(a: &str, b: &str) -> bool {
    let na = normalize_workspace_path(a);
    let nb = normalize_workspace_path(b);
    if na.is_empty() || nb.is_empty() {
        return true;
    }
    path_covers(&na, &nb) || path_covers(&nb, &na)
}

fn path_covers(parent: &str, child: &str) -> bool {
    if parent == child {
        return true;
    }
    match child.strip_prefix(parent) {
        Some(rest) => rest.starts_with('/'),
        None => false,
    }
}

/// 判断两条 `touches` 路径是否存在交集（同路径、父子目录包含或整仓通配 `*`）。
/// 按路径段匹配，避免 `src/a` 误判覆盖 `src/ab`。
pub fn paths_intersect(a: &str, b: &str) -> bool {
    let na = normalize_touch_path(a);
    let nb = normalize_touch_path(b);
    if na == "*" || nb == "*" {
        return true;
    }
    path_covers(&na, &nb) || path_covers(&nb, &na)
}

/// 判断两组 `touches` 路径列表是否存在交集。
/// `empty_is_whole_repo` 为 `true` 时，空列表按整仓范围处理（保守避免无声明写冲突）。
pub fn touches_intersect(a: &[String], b: &[String], empty_is_whole_repo: bool) -> bool {
    if empty_is_whole_repo && (a.is_empty() || b.is_empty()) {
        return true;
    }
    for pa in a {
        for pb in b {
            if paths_intersect(pa, pb) {
                return true;
            }
        }
    }
    false
}

/// 核心并发冲突判定（01 主控与执行 第 2.1–2.2 节）：
/// - 任一方为 `External`：一律串行（返回 `true`）；
/// - 双方均为 `Pure` 或 `Read`：可以并行（返回 `false`）；
/// - 至少一方为 `Write`：
///   - `Pure` 且 `touches` 为空时不涉及工作区读写，不与 `Write` 冲突；
///   - `Pure` 显式声明了 `touches` 与 `Write` 有交集时串行；
///   - `Write` 与 `Write`、`Read` 与 `Write`：若 `touches` 有交集（含空列表按整仓兜底）则必须串行，否则可并行。
pub fn steps_conflict(
    a_effect: StepEffect,
    a_touches: &[String],
    b_effect: StepEffect,
    b_touches: &[String],
) -> bool {
    if a_effect == StepEffect::External || b_effect == StepEffect::External {
        return true;
    }
    if matches!(a_effect, StepEffect::Pure | StepEffect::Read)
        && matches!(b_effect, StepEffect::Pure | StepEffect::Read)
    {
        return false;
    }
    match (a_effect, b_effect) {
        (StepEffect::Pure, StepEffect::Write) => {
            if a_touches.is_empty() {
                false
            } else if b_touches.is_empty() {
                true
            } else {
                touches_intersect(a_touches, b_touches, false)
            }
        }
        (StepEffect::Write, StepEffect::Pure) => {
            if b_touches.is_empty() {
                false
            } else if a_touches.is_empty() {
                true
            } else {
                touches_intersect(a_touches, b_touches, false)
            }
        }
        // (Write, Write), (Write, Read), (Read, Write)
        _ => touches_intersect(a_touches, b_touches, true),
    }
}

/// 判断两个调度槽位（跨任务或同任务不同步骤）是否冲突：
/// - `External` 一律全局串行；
/// - 非同一工作目录的槽位互不影响；
/// - 同一工作目录内按 `steps_conflict` 判定。
pub fn slots_conflict(a: &ActiveSlot, b: &ActiveSlot) -> bool {
    if a.effect == StepEffect::External || b.effect == StepEffect::External {
        return true;
    }
    if !workspaces_overlap(&a.workspace, &b.workspace) {
        return false;
    }
    steps_conflict(a.effect, &a.touches, b.effect, &b.touches)
}

/// 找出计划里所有满足就绪条件的步骤：状态为 `Pending` 且 `needs` 全部为 `Done`。
pub fn ready_steps(plan: &PlanRevision) -> Vec<&PlanStep> {
    let done: HashSet<&str> = plan
        .steps
        .iter()
        .filter(|s| s.status == StepStatus::Done)
        .map(|s| s.id.as_str())
        .collect();
    plan.steps
        .iter()
        .filter(|s| {
            s.status == StepStatus::Pending && s.needs.iter().all(|dep| done.contains(dep.as_str()))
        })
        .collect()
}

/// 从任务的当前计划推导出任务级调度槽位（供任务队列调度器 `work::schedule` 与阶段准入使用）。
/// - 有计划时，始终合并所有 `Running` 步骤与所有就绪（`ready_steps`）步骤，防止单个独立步骤标成 `Running`
///   后丢失对正在执行路径的冲突保护；若两者均为空，回退到 `Failed` 步骤以覆盖自动重试场景；
///   聚合出最严格的 `effect`（`External > Write > Read > Pure`）与 `touches` 并集；
/// - 无计划（短任务）时，默认 `Write` 并赋予任务专属虚拟路径（独立任务目录，不误串行无关短任务）。
pub fn task_slot_from_plan(
    room_id: &RoomId,
    workspace: &str,
    task_id: &TaskId,
    plan: Option<&PlanRevision>,
) -> ActiveSlot {
    let Some(plan) = plan else {
        return ActiveSlot {
            room_id: room_id.clone(),
            workspace: normalize_workspace_path(workspace),
            task_id: task_id.clone(),
            step_id: None,
            effect: StepEffect::Write,
            touches: vec![format!("__unplanned_task/{}", task_id.as_str())],
        };
    };

    let mut active_steps: Vec<&PlanStep> = plan
        .steps
        .iter()
        .filter(|s| s.status == StepStatus::Running)
        .collect();
    let mut seen_ids: HashSet<&str> = active_steps.iter().map(|s| s.id.as_str()).collect();
    for step in ready_steps(plan) {
        if seen_ids.insert(step.id.as_str()) {
            active_steps.push(step);
        }
    }
    if active_steps.is_empty() {
        active_steps = plan
            .steps
            .iter()
            .filter(|s| s.status == StepStatus::Failed)
            .collect();
    }
    if active_steps.is_empty() {
        // 所有步骤已完成（等待收尾/交付）：只读收尾，不阻塞其他写任务。
        return ActiveSlot {
            room_id: room_id.clone(),
            workspace: normalize_workspace_path(workspace),
            task_id: task_id.clone(),
            step_id: None,
            effect: StepEffect::Read,
            touches: vec![],
        };
    }

    let effect = active_steps
        .iter()
        .map(|s| s.effect)
        .max_by_key(|e| effect_rank(*e))
        .unwrap_or(StepEffect::External);
    let step_id = (active_steps.len() == 1).then(|| active_steps[0].id.clone());

    // 若任一写步骤未声明 touches，则整体按整仓写（空 touches）保守处理。
    let has_unbounded_write = active_steps
        .iter()
        .any(|s| s.effect == StepEffect::Write && s.touches.is_empty());
    let touches = if has_unbounded_write {
        vec![]
    } else {
        let mut seen = HashSet::new();
        let mut merged = Vec::new();
        for step in &active_steps {
            for t in &step.touches {
                let norm = normalize_touch_path(t);
                if seen.insert(norm.clone()) {
                    merged.push(norm);
                }
            }
        }
        merged
    };

    ActiveSlot {
        room_id: room_id.clone(),
        workspace: normalize_workspace_path(workspace),
        task_id: task_id.clone(),
        step_id,
        effect,
        touches,
    }
}

fn effect_rank(effect: StepEffect) -> u8 {
    match effect {
        StepEffect::Pure => 0,
        StepEffect::Read => 1,
        StepEffect::Write => 2,
        StepEffect::External => 3,
    }
}

/// 评估一个计划中当前可立即派发的就绪步骤（同时返回因冲突或上限被暂缓的步骤摘要）。
pub fn evaluate_plan_schedule(
    plan: &PlanRevision,
    room_id: &RoomId,
    workspace: &str,
    active: &[ActiveSlot],
    limits: &SchedulerLimits,
) -> (Vec<PlanStep>, PlanScheduleSummary) {
    let mut summary = PlanScheduleSummary::default();
    let mut selected: Vec<PlanStep> = Vec::new();
    let mut simulated_active: Vec<ActiveSlot> = active.to_vec();

    // 计划内已经在 Running 的步骤本身也要算进冲突集合，避免调用方漏传同任务 Running 步骤。
    let norm_ws = normalize_workspace_path(workspace);
    for step in &plan.steps {
        if step.status == StepStatus::Running {
            let already_tracked = simulated_active.iter().any(|s| {
                s.task_id == plan.task_id && s.step_id.as_deref() == Some(step.id.as_str())
            });
            if !already_tracked {
                simulated_active.push(ActiveSlot {
                    room_id: room_id.clone(),
                    workspace: norm_ws.clone(),
                    task_id: plan.task_id.clone(),
                    step_id: Some(step.id.clone()),
                    effect: step.effect,
                    touches: step.touches.clone(),
                });
            }
        }
    }

    let mut global_running = simulated_active.len();
    let mut room_running = simulated_active
        .iter()
        .filter(|slot| &slot.room_id == room_id)
        .count();
    let mut remaining_budget = limits.remaining_budget;
    let room_cap = limits.room_max_parallel.max(1);
    let global_cap = limits.global_max_parallel.max(1);

    for step in ready_steps(plan) {
        if global_running >= global_cap || room_running >= room_cap {
            summary.deferred_by_limits.push(step.id.clone());
            continue;
        }
        if let Some(rem) = remaining_budget {
            if rem <= 0.0 {
                summary.deferred_by_limits.push(step.id.clone());
                continue;
            }
            if let Some(step_cny) = step.budget.as_ref().and_then(|b| b.cny) {
                if step_cny > 0.0 && step_cny > rem {
                    summary.deferred_by_limits.push(step.id.clone());
                    continue;
                }
            }
        }

        let candidate = ActiveSlot {
            room_id: room_id.clone(),
            workspace: norm_ws.clone(),
            task_id: plan.task_id.clone(),
            step_id: Some(step.id.clone()),
            effect: step.effect,
            touches: step.touches.clone(),
        };

        if let Some(blocker) = simulated_active
            .iter()
            .find(|slot| slots_conflict(slot, &candidate))
        {
            let reason =
                if step.effect == StepEffect::External || blocker.effect == StepEffect::External {
                    format!(
                        "external 副作用需与 {} 串行",
                        blocker
                            .step_id
                            .as_deref()
                            .unwrap_or(blocker.task_id.as_str())
                    )
                } else {
                    format!(
                        "touches 与正在运行的 {} 存在写冲突",
                        blocker
                            .step_id
                            .as_deref()
                            .unwrap_or(blocker.task_id.as_str())
                    )
                };
            summary.deferred_by_conflict.push((step.id.clone(), reason));
            continue;
        }

        if let Some(rem) = remaining_budget.as_mut() {
            if let Some(step_cny) = step.budget.as_ref().and_then(|b| b.cny) {
                if step_cny > 0.0 {
                    *rem = (*rem - step_cny).max(0.0);
                }
            }
        }
        global_running += 1;
        room_running += 1;
        simulated_active.push(candidate);
        summary.runnable_step_ids.push(step.id.clone());
        selected.push(step.clone());
    }

    (selected, summary)
}

/// 仅返回当前可并行派出的就绪步骤列表（`evaluate_plan_schedule` 的便捷封装）。
pub fn select_runnable_steps(
    plan: &PlanRevision,
    room_id: &RoomId,
    workspace: &str,
    active: &[ActiveSlot],
    limits: &SchedulerLimits,
) -> Vec<PlanStep> {
    evaluate_plan_schedule(plan, room_id, workspace, active, limits).0
}

/// 在任务队列调度层判断一个候选任务能否与当前运行中的任务并发启动。
pub fn can_admit_task_slot(
    candidate: &ActiveSlot,
    active: &[ActiveSlot],
    limits: &SchedulerLimits,
) -> bool {
    let global_cap = limits.global_max_parallel.max(1);
    let room_cap = limits.room_max_parallel.max(1);
    if active.len() >= global_cap {
        return false;
    }
    let room_count = active
        .iter()
        .filter(|slot| slot.room_id == candidate.room_id)
        .count();
    if room_count >= room_cap {
        return false;
    }
    if let Some(rem) = limits.remaining_budget {
        if rem <= 0.0 {
            return false;
        }
    }
    !active.iter().any(|slot| slots_conflict(slot, candidate))
}

/// 单个步骤由 `PlanScheduler` 执行时的上下文（对并行 `Write` 步骤自动携带独立目录与分支）。
#[derive(Debug, Clone)]
pub struct StepExecutionContext {
    pub task_id: TaskId,
    pub step: PlanStep,
    /// 为并行 `Write` 步骤准备的独立目录与分支（读/纯步骤为 `None`）。
    pub isolated_workdir: Option<Workdir>,
}

/// 单步执行器返回的结果。
#[derive(Debug, Clone)]
pub struct StepExecutionResult {
    pub step_id: String,
    pub succeeded: bool,
    pub outcome: String,
    pub isolated_workdir: Option<Workdir>,
}

/// 整张计划运行结束后的汇总结果。
#[derive(Debug, Clone)]
pub struct PlanRunReport {
    pub completed_steps: Vec<String>,
    pub failed_steps: Vec<String>,
    pub step_workdirs: HashMap<String, Workdir>,
}

/// 计划步骤异步调度器：根据 `needs`、`effect`、`touches` 和三道上限驱动步骤 DAG 并发/串行执行。
pub struct PlanScheduler {
    engine: Arc<Engine>,
    limits: SchedulerLimits,
    /// 可选工作区与独立目录根：提供后，每个 `Write` 步骤在派发前自动分配独立目录与分支。
    workspace: Option<PathBuf>,
    work_root: Option<PathBuf>,
}

impl PlanScheduler {
    pub fn new(engine: Arc<Engine>, limits: SchedulerLimits) -> Self {
        Self {
            engine,
            limits,
            workspace: None,
            work_root: None,
        }
    }

    /// 启用并行写步骤的独立目录与分支隔离（01 主控与执行 第 2.2 节）。
    pub fn with_isolated_writes(mut self, workspace: PathBuf, work_root: PathBuf) -> Self {
        self.workspace = Some(workspace);
        self.work_root = Some(work_root);
        self
    }

    /// 按计划 DAG 调度执行所有就绪步骤，直至全部完成、发生失败或收到取消信号。
    ///
    /// - 任一步骤完成后立即重新评估就绪集合并派发新解锁步骤，无队头阻塞；
    /// - 每个 `Write` 步骤在配置了 `workspace` + `work_root` 时自动开出独立目录与分支。
    pub async fn execute<F, Fut>(
        &self,
        room_id: &RoomId,
        task_id: &TaskId,
        cancel: CancellationToken,
        runner: F,
    ) -> Result<PlanRunReport, String>
    where
        F: Fn(StepExecutionContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<String, String>> + Send + 'static,
    {
        let runner = Arc::new(runner);
        let workspace_str = self
            .workspace
            .as_deref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();

        let mut active: Vec<ActiveSlot> = Vec::new();
        let mut join_set: JoinSet<StepExecutionResult> = JoinSet::new();
        let mut completed_steps: Vec<String> = Vec::new();
        let mut failed_steps: Vec<String> = Vec::new();
        let mut step_workdirs: HashMap<String, Workdir> = HashMap::new();
        let mut remaining_budget = self.limits.remaining_budget;

        loop {
            if cancel.is_cancelled() {
                join_set.abort_all();
                break;
            }

            let (engine, tid) = (self.engine.clone(), task_id.clone());
            let Some(plan) = db(move || engine.latest_plan(&tid))
                .await
                .map_err(|e| e.to_string())?
            else {
                return Err("该任务尚未落盘计划".into());
            };

            let limits = SchedulerLimits {
                room_max_parallel: self.limits.room_max_parallel,
                global_max_parallel: self.limits.global_max_parallel,
                remaining_budget,
            };
            let runnable = select_runnable_steps(&plan, room_id, &workspace_str, &active, &limits);

            if !runnable.is_empty() {
                // 先为本批需要隔离的写步骤准备独立工作目录与分支；若任一目录准备失败，
                // 先回滚已创建的目录再返回错误，避免计划步骤被半途标成 Running 或泄漏目录。
                let mut prepared: Vec<(PlanStep, Option<Workdir>)> =
                    Vec::with_capacity(runnable.len());
                for step in runnable {
                    let isolated_workdir = if step.effect == StepEffect::Write {
                        match (&self.workspace, &self.work_root) {
                            (Some(ws), Some(wr)) => {
                                match workdir::provision_step(ws, wr, task_id, &step.id).await {
                                    Ok(wd) => Some(wd),
                                    Err(err) => {
                                        for (_, wd) in prepared {
                                            if let Some(wd) = wd {
                                                workdir::remove(task_id, &wd).await;
                                            }
                                        }
                                        return Err(err);
                                    }
                                }
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };
                    prepared.push((step, isolated_workdir));
                }

                // 全部目录就绪后，在数据库里把本批派发的步骤原子标成 Running。
                let patches: Vec<PlanStepPatch> = prepared
                    .iter()
                    .map(|(s, _)| PlanStepPatch {
                        id: s.id.clone(),
                        status: Some(StepStatus::Running),
                        outcome: None,
                    })
                    .collect();
                let (engine, tid) = (self.engine.clone(), task_id.clone());
                if let Err(err) =
                    db(move || engine.patch_plan_steps(&tid, patches, "调度器派发就绪步骤")).await
                {
                    for (_, wd) in prepared {
                        if let Some(wd) = wd {
                            workdir::remove(task_id, &wd).await;
                        }
                    }
                    return Err(err.to_string());
                }

                for (step, isolated_workdir) in prepared {
                    if let Some(rem) = remaining_budget.as_mut() {
                        if let Some(cny) = step.budget.as_ref().and_then(|b| b.cny) {
                            if cny > 0.0 {
                                *rem = (*rem - cny).max(0.0);
                            }
                        }
                    }
                    active.push(ActiveSlot {
                        room_id: room_id.clone(),
                        workspace: normalize_workspace_path(&workspace_str),
                        task_id: task_id.clone(),
                        step_id: Some(step.id.clone()),
                        effect: step.effect,
                        touches: step.touches.clone(),
                    });

                    let step_id = step.id.clone();
                    let ctx = StepExecutionContext {
                        task_id: task_id.clone(),
                        step,
                        isolated_workdir: isolated_workdir.clone(),
                    };
                    let runner = runner.clone();
                    join_set.spawn(async move {
                        match runner(ctx).await {
                            Ok(outcome) => StepExecutionResult {
                                step_id,
                                succeeded: true,
                                outcome,
                                isolated_workdir,
                            },
                            Err(err) => StepExecutionResult {
                                step_id,
                                succeeded: false,
                                outcome: err,
                                isolated_workdir,
                            },
                        }
                    });
                }
            }

            if join_set.is_empty() {
                break;
            }

            let finished = tokio::select! {
                _ = cancel.cancelled() => {
                    join_set.abort_all();
                    // 取消时把尚未落盘结果的在飞步骤复位为 Pending，方便重启或后续恢复继续执行。
                    let reset: Vec<PlanStepPatch> = active
                        .drain(..)
                        .filter_map(|slot| slot.step_id)
                        .map(|id| PlanStepPatch {
                            id,
                            status: Some(StepStatus::Pending),
                            outcome: None,
                        })
                        .collect();
                    if !reset.is_empty() {
                        let (engine, tid) = (self.engine.clone(), task_id.clone());
                        let _ = db(move || {
                            engine.patch_plan_steps(&tid, reset, "调度取消：进行中步骤复位为待处理")
                        })
                        .await;
                    }
                    break;
                }
                res = join_set.join_next() => res,
            };

            let Some(join_res) = finished else {
                break;
            };
            let result = match join_res {
                Ok(r) => r,
                Err(err) => return Err(format!("步骤执行任务异常中止：{err}")),
            };

            active.retain(|slot| slot.step_id.as_deref() != Some(result.step_id.as_str()));
            if let Some(wd) = result.isolated_workdir {
                step_workdirs.insert(result.step_id.clone(), wd);
            }

            let next_status = if result.succeeded {
                completed_steps.push(result.step_id.clone());
                StepStatus::Done
            } else {
                failed_steps.push(result.step_id.clone());
                StepStatus::Failed
            };
            let outcome_text = if result.outcome.trim().is_empty() {
                if result.succeeded {
                    "步骤执行完成".to_string()
                } else {
                    "步骤执行失败".to_string()
                }
            } else {
                result.outcome.clone()
            };
            let step_id = result.step_id.clone();
            let (engine, tid) = (self.engine.clone(), task_id.clone());
            db(move || {
                engine.patch_plan_steps(
                    &tid,
                    vec![PlanStepPatch {
                        id: step_id,
                        status: Some(next_status),
                        outcome: Some(outcome_text),
                    }],
                    if result.succeeded {
                        "调度器记录步骤完成"
                    } else {
                        "调度器记录步骤失败"
                    },
                )
            })
            .await
            .map_err(|e| e.to_string())?;
        }

        Ok(PlanRunReport {
            completed_steps,
            failed_steps,
            step_workdirs,
        })
    }
}

/// 清理 `PlanRunReport` 中为并行写步骤开辟的临时目录和分支。
pub async fn cleanup_step_workdirs(task_id: &TaskId, report: &PlanRunReport) {
    for wd in report.step_workdirs.values() {
        workdir::remove(task_id, wd).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_protocol::{Sender, StepBudget};
    use sa_store::Store;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};
    use tokio::sync::Barrier;

    fn make_step(id: &str, effect: StepEffect, touches: &[&str], needs: &[&str]) -> PlanStep {
        PlanStep {
            id: id.into(),
            goal: format!("执行 {id}"),
            role: "开发".into(),
            needs: needs.iter().map(|s| (*s).to_string()).collect(),
            effect,
            touches: touches.iter().map(|s| (*s).to_string()).collect(),
            check: String::new(),
            budget: None,
            fallback: String::new(),
            status: StepStatus::Pending,
            outcome: String::new(),
        }
    }

    fn make_plan(task_id: &TaskId, steps: Vec<PlanStep>) -> PlanRevision {
        PlanRevision {
            task_id: task_id.clone(),
            revision: 1,
            reason: "测试计划".into(),
            steps,
            diff: vec![],
            created_at: 1,
            estimate: None,
        }
    }

    #[test]
    fn path_normalization_and_component_aware_intersection() {
        assert_eq!(
            normalize_touch_path("./crates\\sa-engine/"),
            "crates/sa-engine"
        );
        assert_eq!(
            normalize_touch_path("crates/sa-engine/src/../tests/**"),
            "crates/sa-engine/tests"
        );
        assert_eq!(normalize_touch_path("../outside"), "*");
        assert_eq!(normalize_touch_path("*.rs"), "*");

        // 父子目录有交集
        assert!(paths_intersect(
            "crates/sa-engine",
            "crates/sa-engine/src/tasks.rs"
        ));
        assert!(paths_intersect(
            "crates/sa-engine/*",
            "crates/sa-engine/src/lib.rs"
        ));
        // 相似前缀但不同目录名：绝不误判交集
        assert!(!paths_intersect("crates/sa-a", "crates/sa-ab"));
        assert!(!paths_intersect("src/foo", "src/foobar/baz.rs"));
        // 整仓通配与任何路径都有交集
        assert!(paths_intersect(".", "crates/sa-store/src/lib.rs"));
    }

    #[test]
    fn effect_and_touches_conflict_matrix_obeys_framework_rules() {
        // pure & read 始终可并行，即使 touches 完全相同
        assert!(!steps_conflict(
            StepEffect::Read,
            &["crates/sa-engine".into()],
            StepEffect::Read,
            &["crates/sa-engine".into()],
        ));
        assert!(!steps_conflict(
            StepEffect::Pure,
            &["crates/sa-engine".into()],
            StepEffect::Read,
            &["crates/sa-engine".into()],
        ));

        // 两个写同一目录或父子目录必须串行
        assert!(steps_conflict(
            StepEffect::Write,
            &["crates/sa-engine".into()],
            StepEffect::Write,
            &["crates/sa-engine/src/tasks.rs".into()],
        ));
        // 写步骤未填 touches 保守视为整仓，必须与任何写串行
        assert!(steps_conflict(
            StepEffect::Write,
            &[],
            StepEffect::Write,
            &["crates/sa-store".into()],
        ));
        // 两个写互不相交的目录可以并行
        assert!(!steps_conflict(
            StepEffect::Write,
            &["crates/sa-engine".into()],
            StepEffect::Write,
            &["crates/sa-store".into()],
        ));
        // 读和写有交集时必须串行；无交集时可并行
        assert!(steps_conflict(
            StepEffect::Read,
            &["crates/sa-engine".into()],
            StepEffect::Write,
            &["crates/sa-engine/src/lib.rs".into()],
        ));
        assert!(!steps_conflict(
            StepEffect::Read,
            &["docs".into()],
            StepEffect::Write,
            &["crates/sa-engine".into()],
        ));
        // external 一律串行
        assert!(steps_conflict(
            StepEffect::External,
            &["docs".into()],
            StepEffect::Read,
            &["web".into()],
        ));
    }

    #[test]
    fn select_runnable_steps_enforces_room_global_budget_and_touches() {
        let room_id = RoomId::from("room_1".to_string());
        let task_id = TaskId::from("task_1".to_string());
        let mut s1 = make_step("s1", StepEffect::Read, &["crates/a"], &[]);
        s1.budget = Some(StepBudget {
            cny: Some(0.6),
            minutes: None,
        });
        let mut s2 = make_step("s2", StepEffect::Read, &["crates/a"], &[]);
        s2.budget = Some(StepBudget {
            cny: Some(0.6),
            minutes: None,
        });
        let plan = make_plan(&task_id, vec![s1, s2]);

        // 剩余预算 1.0：s1(0.6) 可放行，s2(0.6) 超过剩余 0.4 被暂缓
        let (runnable, summary) = evaluate_plan_schedule(
            &plan,
            &room_id,
            "/repo",
            &[],
            &SchedulerLimits {
                room_max_parallel: 3,
                global_max_parallel: 3,
                remaining_budget: Some(1.0),
            },
        );
        assert_eq!(runnable.len(), 1);
        assert_eq!(runnable[0].id, "s1");
        assert_eq!(summary.deferred_by_limits, vec!["s2"]);

        // 房间上限为 1：同样只放 1 个
        let (runnable_cap, _) = evaluate_plan_schedule(
            &plan,
            &room_id,
            "/repo",
            &[],
            &SchedulerLimits {
                room_max_parallel: 1,
                global_max_parallel: 3,
                remaining_budget: None,
            },
        );
        assert_eq!(runnable_cap.len(), 1);
    }

    #[test]
    fn running_step_retains_conflict_protection_alongside_independent_pending_step() {
        let room_id = RoomId::from("room_1".to_string());
        let task_a = TaskId::from("task_a".to_string());
        let task_b = TaskId::from("task_b".to_string());

        // 任务 A 有两个独立的写步骤：alpha 已标为 Running，beta 仍是 Pending（就绪）。
        let mut s_alpha = make_step("alpha", StepEffect::Write, &["crates/alpha"], &[]);
        s_alpha.status = StepStatus::Running;
        let s_beta = make_step("beta", StepEffect::Write, &["crates/beta"], &[]);
        let plan_a = make_plan(&task_a, vec![s_alpha, s_beta]);

        let slot_a = task_slot_from_plan(&room_id, "/repo", &task_a, Some(&plan_a));
        assert_eq!(slot_a.effect, StepEffect::Write);
        assert!(slot_a.touches.iter().any(|p| p == "crates/alpha"));
        assert!(slot_a.touches.iter().any(|p| p == "crates/beta"));

        // 排队中的任务 B 要写 crates/alpha，必须继续被任务 A 的运行中步骤拦住！
        let plan_b = make_plan(
            &task_b,
            vec![make_step(
                "b1",
                StepEffect::Write,
                &["crates/alpha/lib.rs"],
                &[],
            )],
        );
        let slot_b = task_slot_from_plan(&room_id, "/repo", &task_b, Some(&plan_b));
        assert!(
            !can_admit_task_slot(
                &slot_b,
                std::slice::from_ref(&slot_a),
                &SchedulerLimits::default()
            ),
            "任务 A 正在运行 alpha 写步骤时，不得放行同目录的任务 B"
        );

        // 重试场景兜底：当只有 Failed 步骤时，依然保留其 Write 范围保护。
        let mut s_failed = make_step("f1", StepEffect::Write, &["crates/alpha"], &[]);
        s_failed.status = StepStatus::Failed;
        let plan_retry = make_plan(&task_a, vec![s_failed]);
        let retry_slot = task_slot_from_plan(&room_id, "/repo", &task_a, Some(&plan_retry));
        assert_eq!(retry_slot.effect, StepEffect::Write);
        assert!(!can_admit_task_slot(
            &slot_b,
            std::slice::from_ref(&retry_slot),
            &SchedulerLimits::default()
        ));
    }

    #[tokio::test]
    async fn plan_scheduler_runs_reads_in_parallel_and_serializes_same_dir_writes() {
        let engine = Arc::new(Engine::new(Store::open_in_memory().unwrap()).unwrap());
        let bot = engine
            .create_bot("开发", sa_protocol::ModelTier::Strong, "")
            .unwrap();
        let room = engine.create_room("调度测试").unwrap();
        engine.add_room_member(&room.id, &bot.id).unwrap();
        let task = engine
            .create_task(sa_engine::NewTask {
                room_id: room.id.clone(),
                title: "并行读与串行写测试".into(),
                scope: "验证调度规则".into(),
                acceptance: String::new(),
                owner_bot_id: Some(bot.id),
                created_by: Sender::User,
                workspace: String::new(),
            })
            .unwrap();

        // r1、r2 为读同一目录；w1、w2 依赖 r1/r2 且写同一目录 crates/sa-engine；e1 为 external。
        engine
            .update_plan(
                &task.id,
                vec![
                    make_step("r1", StepEffect::Read, &["crates/sa-engine"], &[]),
                    make_step("r2", StepEffect::Read, &["crates/sa-engine"], &[]),
                    make_step(
                        "w1",
                        StepEffect::Write,
                        &["crates/sa-engine"],
                        &["r1", "r2"],
                    ),
                    make_step(
                        "w2",
                        StepEffect::Write,
                        &["crates/sa-engine/src/tasks.rs"],
                        &["r1", "r2"],
                    ),
                    make_step("e1", StepEffect::External, &[], &["w1", "w2"]),
                ],
                "初始化测试计划",
            )
            .unwrap();

        // 若 r1 和 r2 没有真正并行，2 方 Barrier 会直接超时失败！
        let read_barrier = Arc::new(Barrier::new(2));
        let active_writes = Arc::new(AtomicUsize::new(0));
        let max_concurrent_writes = Arc::new(AtomicUsize::new(0));
        let write_intervals = Arc::new(std::sync::Mutex::new(
            Vec::<(String, Instant, Instant)>::new(),
        ));

        let scheduler = PlanScheduler::new(
            engine.clone(),
            SchedulerLimits {
                room_max_parallel: 3,
                global_max_parallel: 3,
                remaining_budget: None,
            },
        );
        let rb = read_barrier.clone();
        let aw = active_writes.clone();
        let mcw = max_concurrent_writes.clone();
        let wi = write_intervals.clone();

        let report = scheduler
            .execute(&room.id, &task.id, CancellationToken::new(), move |ctx| {
                let rb = rb.clone();
                let aw = aw.clone();
                let mcw = mcw.clone();
                let wi = wi.clone();
                async move {
                    match ctx.step.id.as_str() {
                        "r1" | "r2" => {
                            tokio::time::timeout(Duration::from_secs(3), rb.wait())
                                .await
                                .map_err(|_| "两个读步骤未能真正并行执行".to_string())?;
                            Ok(format!("{} 读取完成", ctx.step.id))
                        }
                        "w1" | "w2" => {
                            let start = Instant::now();
                            let prev = aw.fetch_add(1, Ordering::SeqCst);
                            let now_active = prev + 1;
                            mcw.fetch_max(now_active, Ordering::SeqCst);
                            tokio::time::sleep(Duration::from_millis(60)).await;
                            aw.fetch_sub(1, Ordering::SeqCst);
                            let end = Instant::now();
                            wi.lock().unwrap().push((ctx.step.id.clone(), start, end));
                            Ok(format!("{} 写入完成", ctx.step.id))
                        }
                        _ => Ok("外部步骤完成".into()),
                    }
                }
            })
            .await
            .unwrap();

        assert_eq!(report.completed_steps.len(), 5);
        assert!(report.failed_steps.is_empty());
        assert_eq!(
            max_concurrent_writes.load(Ordering::SeqCst),
            1,
            "写同一目录的两个步骤绝不能并发"
        );
        let intervals = write_intervals.lock().unwrap();
        assert_eq!(intervals.len(), 2);
        assert!(
            intervals[0].2 <= intervals[1].1,
            "第二个写步骤必须等第一个写步骤结束后才开始"
        );
    }
}
