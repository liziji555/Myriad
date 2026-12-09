//! 任务计划（01 主控与执行 第 2 节）：
//! 计划是一张结构化步骤表，每次修改落盘为一条新修订并发出 `plan.updated` 事件。
//! 允许增加步骤、修改未开始的步骤、替换失败步骤、取消步骤；不允许修改已完成步骤的结论。

use crate::{now_ms, to_json, Audit, Engine, EngineError, Result};
use sa_protocol::{
    EventKind, PlanRevision, PlanStep, PlanStepChangeKind, PlanStepDiff, RoomId, StepStatus,
    TaskId, TaskPlan,
};
use sa_store::{events, plans, rooms, tasks, Transaction};
use std::collections::{HashMap, HashSet};

pub const MAX_PLAN_STEPS: usize = 50;
pub const MAX_STEP_ID_CHARS: usize = 32;
pub const MAX_STEP_TEXT_CHARS: usize = 1_000;
pub const MAX_PLAN_REASON_CHARS: usize = 500;
pub const MAX_STEP_TOUCHES: usize = 20;

/// 快捷局部更新单步状态时的补丁（供 `plan_update` 轻量更新步骤进度使用）。
#[derive(Debug, Clone)]
pub struct PlanStepPatch {
    pub id: String,
    pub status: Option<StepStatus>,
    pub outcome: Option<String>,
}

impl Engine {
    /// 新建或更新一个任务的完整步骤计划，按 01 第 2.3 节校验不可变规则、计算差异、落库并发 `plan.updated` 事件。
    pub fn update_plan(
        &self,
        task_id: &TaskId,
        steps: Vec<PlanStep>,
        reason: &str,
    ) -> Result<PlanRevision> {
        let reason = normalize_reason(reason)?;
        let steps = normalize_steps(steps)?;
        let now = now_ms();
        let (plan, room_id, seq) = self.store.write(|tx| {
            let Some(task) = tasks::get(tx, task_id)? else {
                return Ok(Err(EngineError::NotFound("没有这个任务".into())));
            };
            let prev = plans::latest(tx, task_id)?;
            match write_plan_in_tx(
                tx,
                &task.room_id,
                &task.id,
                prev.as_ref(),
                steps,
                &reason,
                now,
            )? {
                Ok((plan, seq)) => Ok(Ok((plan, task.room_id, seq))),
                Err(err) => Ok(Err(err)),
            }
        })??;
        self.publish(seq);
        self.audit(
            Audit::user(
                "plan.updated",
                format!(
                    "更新了任务计划（第 {} 版，共 {} 步）",
                    plan.revision,
                    plan.steps.len()
                ),
            )
            .room(&room_id)
            .task(Some(task_id))
            .detail(&plan.reason),
        );
        Ok(plan)
    }

    /// 基于当前最新计划，在**同一个写事务**内读取最新版、应用局部状态/结论补丁并落库，
    /// 避免并发场景下覆盖主控刚补充的待处理步骤。
    pub fn patch_plan_steps(
        &self,
        task_id: &TaskId,
        patches: Vec<PlanStepPatch>,
        reason: &str,
    ) -> Result<PlanRevision> {
        if patches.is_empty() {
            return Err(EngineError::Invalid("至少要提供一条步骤更新".into()));
        }
        let reason = normalize_reason(reason)?;
        let now = now_ms();
        let (plan, room_id, seq) = self.store.write(|tx| {
            let Some(task) = tasks::get(tx, task_id)? else {
                return Ok(Err(EngineError::NotFound("没有这个任务".into())));
            };
            let Some(prev) = plans::latest(tx, task_id)? else {
                return Ok(Err(EngineError::Invalid(
                    "这个任务还没有落盘计划，请先提供完整 steps 建计划".into(),
                )));
            };
            let mut steps = prev.steps.clone();
            for patch in &patches {
                let id = patch.id.trim();
                let Some(step) = steps.iter_mut().find(|s| s.id == id) else {
                    return Ok(Err(EngineError::Invalid(format!(
                        "计划里没有编号为「{id}」的步骤"
                    ))));
                };
                if let Some(status) = patch.status {
                    step.status = status;
                }
                if let Some(outcome) = &patch.outcome {
                    step.outcome = outcome.clone();
                }
            }
            let steps = match normalize_steps(steps) {
                Ok(steps) => steps,
                Err(err) => return Ok(Err(err)),
            };
            match write_plan_in_tx(
                tx,
                &task.room_id,
                &task.id,
                Some(&prev),
                steps,
                &reason,
                now,
            )? {
                Ok((plan, seq)) => Ok(Ok((plan, task.room_id, seq))),
                Err(err) => Ok(Err(err)),
            }
        })??;
        self.publish(seq);
        self.audit(
            Audit::user(
                "plan.updated",
                format!(
                    "更新了任务计划（第 {} 版，共 {} 步）",
                    plan.revision,
                    plan.steps.len()
                ),
            )
            .room(&room_id)
            .task(Some(task_id))
            .detail(&plan.reason),
        );
        Ok(plan)
    }

    /// 房间里所有已建计划任务的最新一版计划（含已完成任务）。
    pub fn list_room_plans(&self, room_id: &RoomId) -> Result<Vec<PlanRevision>> {
        self.store.read(|conn| {
            if rooms::get(conn, room_id)?.is_none() {
                return Ok(Err(EngineError::NotFound("没有这个房间".into())));
            }
            Ok(Ok(plans::latest_in_room(conn, room_id)?))
        })?
    }

    /// 查询任务的当前计划和历次修改历史（`GET /api/tasks/{id}/plan`）。
    pub fn get_task_plan(&self, task_id: &TaskId) -> Result<TaskPlan> {
        self.store.read(|conn| {
            if tasks::get(conn, task_id)?.is_none() {
                return Ok(Err(EngineError::NotFound("没有这个任务".into())));
            }
            let revisions = plans::list(conn, task_id)?;
            let current = revisions.last().cloned();
            Ok(Ok(TaskPlan {
                task_id: task_id.clone(),
                current,
                revisions,
            }))
        })?
    }

    /// 取任务的最新一版计划（不报错，未建计划时返回 `None`）。
    pub fn latest_plan(&self, task_id: &TaskId) -> Result<Option<PlanRevision>> {
        Ok(self.store.read(|conn| plans::latest(conn, task_id))?)
    }

    /// 把计划里处于 `running` 的步骤复位为 `pending`（用于服务优雅关闭或中断后重启接着做）。
    /// 若没有 `running` 步骤则返回 `Ok(None)`，不产生多余修订。
    pub fn reset_running_plan_steps(
        &self,
        task_id: &TaskId,
        reason: &str,
    ) -> Result<Option<PlanRevision>> {
        let reason = normalize_reason(reason)?;
        let now = now_ms();
        let outcome = self.store.write(|tx| {
            let Some(task) = tasks::get(tx, task_id)? else {
                return Ok(None);
            };
            reset_running_in_tx(tx, &task.room_id, task_id, &reason, now)
        })?;
        if let Some((plan, seq)) = outcome {
            self.publish(seq);
            Ok(Some(plan))
        } else {
            Ok(None)
        }
    }
}

/// 在落盘之前独立校验一份候选计划修订是否合法（原因长度、步骤格式、DAG、已完成步骤不可变等），
/// 供调度器在释放旧槽位前预先拦截非法更新。
pub fn validate_plan_revision(
    prev: Option<&PlanRevision>,
    steps: Vec<PlanStep>,
    reason: &str,
) -> Result<Vec<PlanStep>> {
    let _ = normalize_reason(reason)?;
    let normalized = normalize_steps(steps)?;
    check_immutable_done(prev, &normalized)?;
    Ok(normalized)
}

/// 在已有写事务内校验不可变规则、计算差异并写入新修订与 `plan.updated` 事件。
fn write_plan_in_tx(
    tx: &Transaction<'_>,
    room_id: &RoomId,
    task_id: &TaskId,
    prev: Option<&PlanRevision>,
    steps: Vec<PlanStep>,
    reason: &str,
    now: i64,
) -> sa_store::Result<Result<(PlanRevision, i64)>> {
    if let Err(err) = check_immutable_done(prev, &steps) {
        return Ok(Err(err));
    }
    let diff = compute_diff(prev, &steps);
    let revision = prev.map_or(1, |p| p.revision + 1);
    let estimate = crate::profile::estimate_plan(tx, task_id, &steps)?;
    let plan = PlanRevision {
        task_id: task_id.clone(),
        revision,
        steps,
        reason: reason.to_string(),
        diff,
        created_at: now,
        estimate,
    };
    plans::insert(tx, &plan)?;
    let seq = events::append(
        tx,
        Some(room_id),
        EventKind::PlanUpdated,
        &to_json(&plan),
        now,
    )?;
    Ok(Ok((plan, seq)))
}

/// 在已有写事务内将 `running` 步骤复位为 `pending`，返回新建的 `PlanRevision` 及事件 `seq`。
pub(crate) fn reset_running_in_tx(
    tx: &Transaction<'_>,
    room_id: &sa_protocol::RoomId,
    task_id: &TaskId,
    reason: &str,
    now: i64,
) -> sa_store::Result<Option<(PlanRevision, i64)>> {
    let Some(prev) = plans::latest(tx, task_id)? else {
        return Ok(None);
    };
    if !prev.steps.iter().any(|s| s.status == StepStatus::Running) {
        return Ok(None);
    }
    let mut steps = prev.steps.clone();
    for step in &mut steps {
        if step.status == StepStatus::Running {
            step.status = StepStatus::Pending;
        }
    }
    let diff = compute_diff(Some(&prev), &steps);
    let estimate = crate::profile::estimate_plan(tx, task_id, &steps)?;
    let plan = PlanRevision {
        task_id: task_id.clone(),
        revision: prev.revision + 1,
        steps,
        reason: reason.to_string(),
        diff,
        created_at: now,
        estimate,
    };
    plans::insert(tx, &plan)?;
    let seq = events::append(
        tx,
        Some(room_id),
        EventKind::PlanUpdated,
        &to_json(&plan),
        now,
    )?;
    Ok(Some((plan, seq)))
}

/// 返回计划中当前就绪（`status == Pending` 且全部 `needs` 均为 `Done`）的下一步列表。
pub fn next_plan_steps(plan: &PlanRevision) -> Vec<&PlanStep> {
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

/// 生成给 Bot 或恢复提示使用的计划进度摘要，明确标出已完成步骤和下一个未完成步骤。
pub fn format_plan_brief(plan: &PlanRevision) -> String {
    let mut out = format!("【已落盘的任务计划（第 {} 版）】\n", plan.revision);
    if let Some(estimate) = &plan.estimate {
        out.push_str(&crate::profile::format_estimate(estimate));
        out.push('\n');
    }
    for step in &plan.steps {
        let badge = step_status_label(step.status);
        out.push_str(&format!("- [{}] {}：{}", badge, step.id, step.goal));
        if !step.needs.is_empty() {
            out.push_str(&format!("（依赖：{}）", step.needs.join(", ")));
        }
        if !step.check.is_empty() {
            out.push_str(&format!("｜验收：{}", step.check));
        }
        if !step.outcome.is_empty() {
            out.push_str(&format!("｜结论：{}", step.outcome));
        }
        out.push('\n');
    }
    let next = next_plan_steps(plan);
    if !next.is_empty() {
        out.push_str("\n【下一个应继续执行的未完成步骤】\n");
        for step in next {
            out.push_str(&format!("- {}：{}\n", step.id, step.goal));
        }
        out.push_str(
            "请勿重复执行已标记「已完成」的步骤；开始某步前调用 plan_update 标为 running，做完后标为 done 并写明 outcome。\n",
        );
    } else if plan
        .steps
        .iter()
        .all(|s| matches!(s.status, StepStatus::Done | StepStatus::Cancelled))
    {
        out.push_str("\n所有计划步骤均已结束，请核对验收标准后调用 report 交结果。\n");
    }
    out
}

pub fn step_status_label(status: StepStatus) -> &'static str {
    match status {
        StepStatus::Pending => "待处理",
        StepStatus::Running => "进行中",
        StepStatus::Done => "已完成",
        StepStatus::Failed => "失败",
        StepStatus::Cancelled => "已取消",
    }
}

fn normalize_reason(reason: &str) -> Result<String> {
    let reason = reason.trim();
    if reason.chars().count() > MAX_PLAN_REASON_CHARS {
        return Err(EngineError::Invalid(format!(
            "计划修改原因不能超过 {MAX_PLAN_REASON_CHARS} 个字"
        )));
    }
    Ok(reason.to_string())
}

fn normalize_steps(raw: Vec<PlanStep>) -> Result<Vec<PlanStep>> {
    if raw.is_empty() {
        return Err(EngineError::Invalid("计划里至少要有一个步骤".into()));
    }
    if raw.len() > MAX_PLAN_STEPS {
        return Err(EngineError::Invalid(format!(
            "一份计划最多包含 {MAX_PLAN_STEPS} 个步骤"
        )));
    }
    let mut seen = HashSet::with_capacity(raw.len());
    let mut steps = Vec::with_capacity(raw.len());
    for mut step in raw {
        step.id = step.id.trim().to_string();
        if step.id.is_empty()
            || step.id.chars().count() > MAX_STEP_ID_CHARS
            || step.id.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(EngineError::Invalid(format!(
                "步骤编号「{}」无效：不能为空、不能含空格，且不超过 {MAX_STEP_ID_CHARS} 个字",
                step.id
            )));
        }
        if !seen.insert(step.id.clone()) {
            return Err(EngineError::Invalid(format!(
                "步骤编号「{}」在计划里重复了",
                step.id
            )));
        }
        step.goal = step.goal.trim().to_string();
        if step.goal.is_empty() {
            return Err(EngineError::Invalid(format!(
                "步骤「{}」的目标（goal）不能为空",
                step.id
            )));
        }
        if step.goal.chars().count() > MAX_STEP_TEXT_CHARS
            || step.check.trim().chars().count() > MAX_STEP_TEXT_CHARS
            || step.fallback.trim().chars().count() > MAX_STEP_TEXT_CHARS
            || step.outcome.trim().chars().count() > MAX_STEP_TEXT_CHARS
            || step.role.trim().chars().count() > 64
        {
            return Err(EngineError::Invalid(format!(
                "步骤「{}」的文字描述超过长度上限",
                step.id
            )));
        }
        step.role = step.role.trim().to_string();
        step.check = step.check.trim().to_string();
        step.fallback = step.fallback.trim().to_string();
        step.outcome = step.outcome.trim().to_string();
        if step.status == StepStatus::Done && step.outcome.is_empty() {
            return Err(EngineError::Invalid(format!(
                "将步骤「{}」标记为已完成（done）时必须写明结论（outcome）",
                step.id
            )));
        }
        step.needs = step
            .needs
            .into_iter()
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .collect();
        step.touches = step
            .touches
            .into_iter()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .take(MAX_STEP_TOUCHES)
            .collect();
        if let Some(budget) = &step.budget {
            if let Some(cny) = budget.cny {
                if !cny.is_finite() || cny < 0.0 {
                    return Err(EngineError::Invalid(format!(
                        "步骤「{}」的金额预算无效",
                        step.id
                    )));
                }
            }
        }
        steps.push(step);
    }

    // 校验依赖存在且无环（DAG）。
    let index: HashMap<&str, usize> = steps
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();
    for step in &steps {
        for dep in &step.needs {
            if dep == &step.id {
                return Err(EngineError::Invalid(format!(
                    "步骤「{}」不能依赖自己",
                    step.id
                )));
            }
            if !index.contains_key(dep.as_str()) {
                return Err(EngineError::Invalid(format!(
                    "步骤「{}」依赖的前置步骤「{dep}」不在计划里",
                    step.id
                )));
            }
        }
    }
    // 0 = 未访问，1 = 栈上，2 = 已确认无环
    let mut color = vec![0u8; steps.len()];
    for start in 0..steps.len() {
        if color[start] == 0 && has_cycle(start, &steps, &index, &mut color) {
            return Err(EngineError::Invalid("计划的步骤依赖里存在循环".into()));
        }
    }
    Ok(steps)
}

fn has_cycle(
    node: usize,
    steps: &[PlanStep],
    index: &HashMap<&str, usize>,
    color: &mut [u8],
) -> bool {
    color[node] = 1;
    for dep in &steps[node].needs {
        if let Some(&next) = index.get(dep.as_str()) {
            if color[next] == 1 || (color[next] == 0 && has_cycle(next, steps, index, color)) {
                return true;
            }
        }
    }
    color[node] = 2;
    false
}

/// 01 第 2.3 节硬规则：不允许修改已结束步骤（done）的结论，也不允许将其删除或改回未完成。
fn check_immutable_done(prev: Option<&PlanRevision>, next: &[PlanStep]) -> Result<()> {
    let Some(prev) = prev else {
        return Ok(());
    };
    let next_by_id: HashMap<&str, &PlanStep> = next.iter().map(|s| (s.id.as_str(), s)).collect();
    for old in &prev.steps {
        if old.status != StepStatus::Done {
            continue;
        }
        let Some(updated) = next_by_id.get(old.id.as_str()) else {
            return Err(EngineError::Invalid(format!(
                "不允许删除已完成的步骤「{}」",
                old.id
            )));
        };
        if updated.status != StepStatus::Done {
            return Err(EngineError::Invalid(format!(
                "不允许把已完成的步骤「{}」改回其他状态",
                old.id
            )));
        }
        if updated.goal != old.goal || (!old.outcome.is_empty() && updated.outcome != old.outcome) {
            return Err(EngineError::Invalid(format!(
                "不允许修改已完成步骤「{}」的目标或结论",
                old.id
            )));
        }
    }
    Ok(())
}

fn compute_diff(prev: Option<&PlanRevision>, next: &[PlanStep]) -> Vec<PlanStepDiff> {
    let mut diff = vec![];
    let Some(prev) = prev else {
        for step in next {
            diff.push(PlanStepDiff {
                step_id: step.id.clone(),
                kind: PlanStepChangeKind::Added,
                summary: format!("新增步骤：{}", step.goal),
            });
        }
        return diff;
    };
    let old_map: HashMap<&str, &PlanStep> = prev.steps.iter().map(|s| (s.id.as_str(), s)).collect();
    let new_map: HashMap<&str, &PlanStep> = next.iter().map(|s| (s.id.as_str(), s)).collect();
    for step in next {
        match old_map.get(step.id.as_str()) {
            None => diff.push(PlanStepDiff {
                step_id: step.id.clone(),
                kind: PlanStepChangeKind::Added,
                summary: format!("新增步骤：{}", step.goal),
            }),
            Some(old) => {
                if old.status != step.status {
                    diff.push(PlanStepDiff {
                        step_id: step.id.clone(),
                        kind: PlanStepChangeKind::StatusChanged,
                        summary: format!(
                            "状态：{} → {}",
                            step_status_label(old.status),
                            step_status_label(step.status)
                        ),
                    });
                } else if *old != step {
                    diff.push(PlanStepDiff {
                        step_id: step.id.clone(),
                        kind: PlanStepChangeKind::Updated,
                        summary: format!("调整步骤：{}", step.goal),
                    });
                }
            }
        }
    }
    for old in &prev.steps {
        if !new_map.contains_key(old.id.as_str()) {
            diff.push(PlanStepDiff {
                step_id: old.id.clone(),
                kind: PlanStepChangeKind::Removed,
                summary: format!("移除步骤：{}", old.goal),
            });
        }
    }
    diff
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewTask;
    use sa_protocol::{ModelTier, Sender, StepEffect};
    use sa_store::Store;

    fn setup() -> (Engine, TaskId) {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        let bot = engine
            .create_bot("主控", ModelTier::Strong, "负责规划")
            .unwrap();
        let room = engine.create_room("开发").unwrap();
        engine.add_room_member(&room.id, &bot.id).unwrap();
        let task = engine
            .create_task(NewTask {
                room_id: room.id,
                title: "计划落盘测试".into(),
                scope: "写两步计划并验证".into(),
                acceptance: "测试通过".into(),
                owner_bot_id: Some(bot.id),
                created_by: Sender::User,
                workspace: String::new(),
            })
            .unwrap();
        (engine, task.id)
    }

    fn step(id: &str, goal: &str, needs: &[&str], effect: StepEffect) -> PlanStep {
        PlanStep {
            id: id.into(),
            goal: goal.into(),
            role: "开发".into(),
            needs: needs.iter().map(|s| (*s).into()).collect(),
            effect,
            touches: vec![],
            check: String::new(),
            budget: None,
            fallback: String::new(),
            status: StepStatus::Pending,
            outcome: String::new(),
        }
    }

    #[test]
    fn creates_updates_diffs_and_emits_plan_updated_event() {
        let (engine, task_id) = setup();
        let head = engine.event_head();
        let rev1 = engine
            .update_plan(
                &task_id,
                vec![
                    step("s1", "调研代码", &[], StepEffect::Read),
                    step("s2", "实现功能", &["s1"], StepEffect::Write),
                ],
                "拆成两步",
            )
            .unwrap();
        assert_eq!(rev1.revision, 1);
        assert_eq!(rev1.diff.len(), 2);
        assert_eq!(
            next_plan_steps(&rev1)
                .iter()
                .map(|s| s.id.as_str())
                .collect::<Vec<_>>(),
            vec!["s1"]
        );

        let rev2 = engine
            .patch_plan_steps(
                &task_id,
                vec![PlanStepPatch {
                    id: "s1".into(),
                    status: Some(StepStatus::Done),
                    outcome: Some("已找到入口".into()),
                }],
                "第一步做完",
            )
            .unwrap();
        assert_eq!(rev2.revision, 2);
        assert_eq!(rev2.diff.len(), 1);
        assert_eq!(rev2.diff[0].kind, PlanStepChangeKind::StatusChanged);
        assert_eq!(
            next_plan_steps(&rev2)
                .iter()
                .map(|s| s.id.as_str())
                .collect::<Vec<_>>(),
            vec!["s2"]
        );

        let history = engine.get_task_plan(&task_id).unwrap();
        assert_eq!(history.revisions.len(), 2);
        assert_eq!(history.current, Some(rev2));

        let events = engine.events_after(head, 50).unwrap();
        let plan_events: Vec<_> = events
            .iter()
            .filter(|e| e.kind == EventKind::PlanUpdated)
            .collect();
        assert_eq!(plan_events.len(), 2);
    }

    #[test]
    fn enforces_dag_and_immutability_of_done_steps() {
        let (engine, task_id) = setup();
        // 循环依赖被拒。
        let cycle = engine.update_plan(
            &task_id,
            vec![
                step("s1", "A", &["s2"], StepEffect::Read),
                step("s2", "B", &["s1"], StepEffect::Read),
            ],
            "有环",
        );
        assert!(cycle.is_err());

        // 缺少依赖被拒。
        let missing = engine.update_plan(
            &task_id,
            vec![step("s1", "A", &["s9"], StepEffect::Read)],
            "缺依赖",
        );
        assert!(missing.is_err());

        // 合法两步计划，其中 s1 标记完成。
        let mut s1 = step("s1", "调研", &[], StepEffect::Read);
        s1.status = StepStatus::Done;
        s1.outcome = "结论 A".into();
        let mut s2 = step("s2", "编码", &["s1"], StepEffect::Write);
        s2.status = StepStatus::Failed;
        engine
            .update_plan(&task_id, vec![s1.clone(), s2.clone()], "记录状态")
            .unwrap();

        // 修改已完成步骤结论：被拒。
        let mut altered = s1.clone();
        altered.outcome = "篡改结论".into();
        assert!(engine
            .update_plan(&task_id, vec![altered, s2.clone()], "改已完成")
            .is_err());

        // 删除已完成步骤：被拒。
        assert!(engine.update_plan(&task_id, vec![s2], "删已完成").is_err());

        // 把失败步骤 s2 换成新做法并新增 s3：允许。
        let mut s2_retry = step("s2", "换用方案 B 编码", &["s1"], StepEffect::Write);
        s2_retry.status = StepStatus::Pending;
        let s3 = step("s3", "跑测试", &["s2"], StepEffect::Read);
        let rev2 = engine
            .update_plan(&task_id, vec![s1, s2_retry, s3], "失败步骤换做法")
            .unwrap();
        assert_eq!(rev2.revision, 2);
        assert_eq!(rev2.steps.len(), 3);
    }

    #[test]
    fn default_effect_is_external_when_omitted_in_json() {
        let parsed: PlanStep = serde_json::from_str(r#"{"id":"s1","goal":"推送分支"}"#).unwrap();
        assert_eq!(parsed.effect, StepEffect::External);
        assert_eq!(parsed.status, StepStatus::Pending);
    }

    #[test]
    fn rejects_done_step_without_outcome_and_lists_room_plans() {
        let (engine, task_id) = setup();
        let room_id = engine.get_task(&task_id).unwrap().room_id;

        // 标为 done 但不给结论：拒绝，防止空结论永久锁死。
        let mut s1_empty = step("s1", "调研", &[], StepEffect::Read);
        s1_empty.status = StepStatus::Done;
        assert!(engine
            .update_plan(&task_id, vec![s1_empty], "空结论")
            .is_err());

        engine
            .update_plan(
                &task_id,
                vec![step("s1", "调研", &[], StepEffect::Read)],
                "建计划",
            )
            .unwrap();
        assert!(engine
            .patch_plan_steps(
                &task_id,
                vec![PlanStepPatch {
                    id: "s1".into(),
                    status: Some(StepStatus::Done),
                    outcome: None,
                }],
                "缺结论",
            )
            .is_err());

        let done = engine
            .patch_plan_steps(
                &task_id,
                vec![PlanStepPatch {
                    id: "s1".into(),
                    status: Some(StepStatus::Done),
                    outcome: Some("已确认模块结构".into()),
                }],
                "补齐结论完成",
            )
            .unwrap();
        let room_plans = engine.list_room_plans(&room_id).unwrap();
        assert_eq!(room_plans, vec![done]);
    }
}
