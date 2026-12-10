//! 自我画像和事前预估（01 主控与执行 第 3、5 节）：
//! 每个任务节点结束时按「形态 × 角色 × 语言 × Bot × 模型」累计成绩；写计划时用这些成绩给剩下的步骤预估；
//! 节点结束时再把当时的预估和结果记下来，按配置版本算 Brier 分数，看 Myriad 对自己了解得准不准。

use crate::{Engine, Result};
use sa_protocol::{
    Bot, BotId, EstimateBasis, Harness, ModelTier, Node, NodeState, NodeVerdict, PlanEstimate,
    PlanStep, SelfProfile, StepEstimate, StepStatus, TaskId,
};
use sa_store::profile::{self, ProfileKey, Totals};
use sa_store::{bots, plans, tasks, Connection};
use std::collections::HashMap;

/// 现在只有代码这一种工作形态（其他形态在 P11 通过插件加入）。
pub const FORM_CODE: &str = "code";
/// 样本少于这个数就不用这一格的数字。
pub const MIN_SAMPLES: u32 = 5;
/// 历史成功率低于这个数，主控派活前要先告诉你。
pub const WEAK_BELOW: f64 = 0.4;
const DEFAULT_SUCCESS: f64 = 0.7;
const DEFAULT_COST: f64 = 0.05;
const DEFAULT_TIME_MS: i64 = 5 * 60 * 1000;

/// 从步骤要碰的文件推出主要语言：按扩展名数，取最多的那种；看不出来时为空串。
pub fn lang_of(touches: &[String]) -> String {
    let mut counts: HashMap<&'static str, usize> = HashMap::new();
    for path in touches {
        let ext = path
            .rsplit('/')
            .next()
            .and_then(|name| name.rsplit_once('.'))
            .map(|(_, ext)| ext.to_ascii_lowercase());
        let lang = match ext.as_deref() {
            Some("rs") => "rust",
            Some("ts" | "tsx") => "typescript",
            Some("js" | "jsx" | "mjs" | "cjs") => "javascript",
            Some("py") => "python",
            Some("go") => "go",
            Some("java" | "kt") => "jvm",
            Some("c" | "h" | "cc" | "cpp" | "hpp") => "c",
            Some("css" | "scss" | "html") => "web",
            Some("md" | "txt") => "docs",
            Some("toml" | "yaml" | "yml" | "json") => "config",
            Some("sql") => "sql",
            Some("sh") => "shell",
            _ => continue,
        };
        *counts.entry(lang).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)))
        .map(|(lang, _)| lang.to_string())
        .unwrap_or_default()
}

/// 内置任务运行默认用的档位；主控重试时可以指定别的档位。
pub const TASK_RUN_TIER: ModelTier = ModelTier::Strong;

/// 画像里「模型」这一维：内置 Bot 记实际跑的档位（不是 Bot 配置的档位），
/// 外部 harness 记 harness 名（它们自己管模型）。
pub fn model_of(bot: &Bot, tier: ModelTier) -> String {
    if bot.harness == Harness::Builtin {
        tier.as_str().to_string()
    } else {
        bot.harness.as_str().to_string()
    }
}

fn key_for(
    bot_id: &BotId,
    bot: Option<&Bot>,
    tier: ModelTier,
    step: Option<&PlanStep>,
) -> ProfileKey {
    ProfileKey {
        form: FORM_CODE.into(),
        role: step.map(|s| s.role.trim().to_string()).unwrap_or_default(),
        lang: step.map(|s| lang_of(&s.touches)).unwrap_or_default(),
        bot_id: bot_id.to_string(),
        model: bot.map(|b| model_of(b, tier)).unwrap_or_default(),
    }
}

fn from_totals(step_id: &str, totals: Totals, basis: EstimateBasis) -> StepEstimate {
    let n = f64::from(totals.n.max(1));
    StepEstimate {
        step_id: step_id.to_string(),
        success: f64::from(totals.success) / n,
        cost: totals.cost_sum / n,
        time_ms: (totals.time_sum as f64 / n).round() as i64,
        samples: totals.n,
        basis,
    }
}

/// 一步交给 `bot` 做的预估：这一格样本够用这一格，不够用同形态的整体，再不够用默认值。
pub(crate) fn estimate_step(
    conn: &Connection,
    bot_id: &BotId,
    bot: Option<&Bot>,
    tier: ModelTier,
    step: &PlanStep,
) -> sa_store::Result<StepEstimate> {
    let key = key_for(bot_id, bot, tier, Some(step));
    if let Some(entry) = profile::get(conn, &key)?.filter(|e| e.n >= MIN_SAMPLES) {
        let totals = Totals {
            n: entry.n,
            success: entry.success,
            cost_sum: entry.cost_sum,
            time_sum: entry.time_sum_ms,
        };
        return Ok(from_totals(&step.id, totals, EstimateBasis::Exact));
    }
    let form = profile::form_totals(conn, &key.form)?;
    if form.n >= MIN_SAMPLES {
        return Ok(from_totals(&step.id, form, EstimateBasis::Form));
    }
    Ok(StepEstimate {
        step_id: step.id.clone(),
        success: DEFAULT_SUCCESS,
        cost: DEFAULT_COST,
        time_ms: DEFAULT_TIME_MS,
        samples: form.n,
        basis: EstimateBasis::Default,
    })
}

/// 给计划里还没做完的步骤（待处理、进行中）做预估：成功率相乘，花费相加，耗时取依赖链上最长的一条。
pub(crate) fn estimate_plan(
    conn: &Connection,
    task_id: &TaskId,
    steps: &[PlanStep],
) -> sa_store::Result<Option<PlanEstimate>> {
    let remaining: Vec<&PlanStep> = steps
        .iter()
        .filter(|s| matches!(s.status, StepStatus::Pending | StepStatus::Running))
        .collect();
    if remaining.is_empty() {
        return Ok(None);
    }
    let owner = tasks::get(conn, task_id)?.and_then(|t| t.owner_bot_id);
    let bot = match &owner {
        Some(id) => bots::get(conn, id)?,
        None => None,
    };
    let owner = owner.unwrap_or_else(|| BotId::from(String::new()));
    let mut estimates = Vec::with_capacity(remaining.len());
    for step in &remaining {
        estimates.push(estimate_step(
            conn,
            &owner,
            bot.as_ref(),
            TASK_RUN_TIER,
            step,
        )?);
    }
    let by_id: HashMap<&str, (&PlanStep, &StepEstimate)> = remaining
        .iter()
        .zip(&estimates)
        .map(|(s, e)| (s.id.as_str(), (*s, e)))
        .collect();
    let mut finish: HashMap<String, i64> = HashMap::new();
    let time_ms = remaining
        .iter()
        .map(|s| finish_time(&s.id, &by_id, &mut finish, 0))
        .max()
        .unwrap_or(0);
    let weak = estimates
        .iter()
        .filter(|e| e.basis != EstimateBasis::Default && e.success < WEAK_BELOW)
        .map(|e| e.step_id.clone())
        .collect();
    Ok(Some(PlanEstimate {
        success: estimates.iter().map(|e| e.success).product(),
        cost: estimates.iter().map(|e| e.cost).sum(),
        time_ms,
        steps: estimates,
        weak,
    }))
}

fn finish_time(
    id: &str,
    steps: &HashMap<&str, (&PlanStep, &StepEstimate)>,
    memo: &mut HashMap<String, i64>,
    depth: usize,
) -> i64 {
    if let Some(&t) = memo.get(id) {
        return t;
    }
    let Some((step, estimate)) = steps.get(id) else {
        return 0;
    };
    // 计划写入前已校验过没有环；这里再限一下深度，防止旧数据出问题时无限递归。
    let before = if depth > steps.len() {
        0
    } else {
        step.needs
            .iter()
            .map(|need| finish_time(need, steps, memo, depth + 1))
            .max()
            .unwrap_or(0)
    };
    let t = before + estimate.time_ms;
    memo.insert(id.to_string(), t);
    t
}

/// 节点结束时更新画像，并把这一步当时的预估和结果记下来。取消和被打断的节点不算成绩。
pub(crate) fn after_node_finished(tx: &Connection, node: &Node, now: i64) -> sa_store::Result<()> {
    let Some(task_id) = &node.task_id else {
        return Ok(());
    };
    if matches!(node.state, NodeState::Cancelled | NodeState::Interrupted) {
        return Ok(());
    }
    let plan = plans::latest(tx, task_id)?;
    let step = node
        .step_id
        .as_deref()
        .and_then(|id| plan.as_ref()?.steps.iter().find(|s| s.id == id));
    let bot = bots::get(tx, &node.bot_id)?;
    let tier = node.model_tier.unwrap_or(TASK_RUN_TIER);
    let key = key_for(&node.bot_id, bot.as_ref(), tier, step);
    let success = node.state == NodeState::Succeeded && node.verdict == Some(NodeVerdict::Success);
    let time_ms = node
        .ended_at
        .map_or(0, |end| (end - node.started_at).max(0));
    let codes: Vec<&str> = node.signatures.iter().map(|s| s.code.as_str()).collect();
    profile::record(tx, &key, success, node.cost, time_ms, &codes, now)?;

    // 用节点开始时那一版计划的预估：节点跑的中途把步骤标成做完，后来的版本里就没有这一步了；
    // 做完以后再重跑的节点，开始时这一步已经不在预估里，不拿旧预估去算。
    let predicted = match node.step_id.as_deref() {
        Some(id) => plans::list(tx, task_id)?
            .into_iter()
            .rev()
            .find(|p| p.created_at <= node.started_at)
            .and_then(|p| p.estimate)
            .and_then(|e| e.steps.into_iter().find(|e| e.step_id == id))
            .map(|e| e.success),
        None => None,
    };
    if let Some(p) = predicted {
        profile::insert_prediction(tx, node.id.as_str(), &node.version_id, p, success, now)?;
    }
    Ok(())
}

/// 进度单顶部那一行：「预计成功率约 70%，花费约 2.00，约 15 分钟」，有低成功率的步骤时再加一行提醒。
pub fn format_estimate(estimate: &PlanEstimate) -> String {
    let minutes = (estimate.time_ms as f64 / 60_000.0).ceil().max(1.0) as i64;
    let mut out = format!(
        "预计成功率约 {:.0}%，花费约 {:.2}，约 {minutes} 分钟",
        estimate.success * 100.0,
        estimate.cost
    );
    if !estimate.weak.is_empty() {
        out.push_str(&format!(
            "\n步骤 {} 这类活历史成功率低于 {:.0}%：派活前先告诉用户，建议换更强的模型或拆小。",
            estimate.weak.join("、"),
            WEAK_BELOW * 100.0
        ));
    }
    out
}

impl Engine {
    /// 自我画像全貌：每一格的成绩和每个配置版本的校准分数。
    pub fn self_profile(&self) -> Result<SelfProfile> {
        Ok(self.store.read(|conn| {
            Ok(SelfProfile {
                entries: profile::list(conn)?,
                calibration: profile::calibration(conn)?,
            })
        })?)
    }

    /// 把 `step` 交给 `bot` 用 `tier` 档位做的预估，路由给候选打分用。
    pub fn estimate_step(
        &self,
        bot: &Bot,
        tier: ModelTier,
        step: &PlanStep,
    ) -> Result<StepEstimate> {
        Ok(self
            .store
            .read(|conn| estimate_step(conn, &bot.id, Some(bot), tier, step))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NewNode, NewTask, NodeFinish};
    use sa_protocol::{FailureCode, ModelTier, NodeSourceKind, Sender, StepEffect, Task};
    use sa_store::Store;

    fn step(id: &str, needs: &[&str]) -> PlanStep {
        PlanStep {
            id: id.into(),
            goal: format!("做 {id}"),
            role: "写代码".into(),
            needs: needs.iter().map(|n| (*n).to_string()).collect(),
            effect: StepEffect::Write,
            touches: vec![format!("src/{id}.rs")],
            check: String::new(),
            budget: None,
            fallback: String::new(),
            status: StepStatus::Pending,
            outcome: String::new(),
        }
    }

    fn setup() -> (Engine, Bot, Task) {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        let bot = engine.create_bot("工程师", ModelTier::Mid, "").unwrap();
        let room = engine.create_room("开发").unwrap();
        engine.add_room_member(&room.id, &bot.id).unwrap();
        let task = engine
            .create_task(NewTask {
                room_id: room.id,
                title: "画像".into(),
                scope: "测试画像".into(),
                acceptance: String::new(),
                owner_bot_id: Some(bot.id.clone()),
                created_by: Sender::User,
                workspace: String::new(),
            })
            .unwrap();
        (engine, bot, task)
    }

    fn run(engine: &Engine, task: &Task, bot: &Bot, step: &str, ok: bool) {
        run_on(engine, task, bot, step, ok, None);
    }

    fn run_on(
        engine: &Engine,
        task: &Task,
        bot: &Bot,
        step: &str,
        ok: bool,
        model_tier: Option<ModelTier>,
    ) {
        let node = engine
            .create_node(NewNode {
                source_kind: NodeSourceKind::TaskRun,
                source_id: "run".into(),
                room_id: task.room_id.clone(),
                task_id: Some(task.id.clone()),
                step_id: Some(step.into()),
                bot_id: bot.id.clone(),
                version_id: String::new(),
                model_tier,
                retry_of: None,
                state: NodeState::Running,
            })
            .unwrap();
        let signatures = if ok {
            vec![]
        } else {
            vec![crate::make_failure_signature(FailureCode::Test, "1 failed")]
        };
        engine
            .finish_node(
                &node.id,
                NodeFinish {
                    state: if ok {
                        NodeState::Succeeded
                    } else {
                        NodeState::Failed
                    },
                    verdict: if ok {
                        NodeVerdict::Success
                    } else {
                        NodeVerdict::Failure
                    },
                    verdict_note: String::new(),
                    signatures,
                    cost: 0.4,
                    trajectory_path: String::new(),
                },
            )
            .unwrap();
    }

    #[test]
    fn language_comes_from_the_files_a_step_touches() {
        let touches = |paths: &[&str]| paths.iter().map(|p| (*p).to_string()).collect::<Vec<_>>();
        assert_eq!(lang_of(&touches(&["a/b.rs", "c.rs", "web/x.tsx"])), "rust");
        assert_eq!(lang_of(&touches(&["crates/sa-store"])), "");
    }

    #[test]
    fn estimates_fall_back_until_a_cell_has_five_samples() {
        let (engine, bot, task) = setup();
        let plan = engine
            .update_plan(
                &task.id,
                vec![step("s1", &[]), step("s2", &["s1"])],
                "初始计划",
            )
            .unwrap();
        let estimate = plan.estimate.unwrap();
        assert_eq!(estimate.steps[0].basis, EstimateBasis::Default);
        assert!((estimate.success - DEFAULT_SUCCESS * DEFAULT_SUCCESS).abs() < 1e-9);
        assert_eq!(estimate.time_ms, 2 * DEFAULT_TIME_MS);
        assert!(estimate.weak.is_empty());
        assert!(format_estimate(&estimate).starts_with("预计成功率约 49%"));

        for ok in [true, false, false, false, false] {
            run(&engine, &task, &bot, "s1", ok);
        }
        let profile = engine.self_profile().unwrap();
        assert_eq!(profile.entries.len(), 1);
        let cell = &profile.entries[0];
        assert_eq!(
            (cell.role.as_str(), cell.lang.as_str(), cell.model.as_str()),
            ("写代码", "rust", "strong")
        );
        assert_eq!((cell.n, cell.success), (5, 1));
        assert_eq!(cell.failures.get("F-TEST"), Some(&4));
        // 5 个节点都是按默认 70% 预估的。
        let calibration = &profile.calibration[0];
        assert_eq!(calibration.n, 5);
        let expected = (0.3f64.powi(2) + 4.0 * 0.7f64.powi(2)) / 5.0;
        assert!((calibration.brier - expected).abs() < 1e-9);

        // s1、s2 同角色、同语言，是同一格，样本够了；s3 是 TypeScript，退回同形态的整体。
        let plan = engine
            .update_plan(
                &task.id,
                vec![step("s1", &[]), step("s2", &["s1"]), {
                    let mut s = step("s3", &[]);
                    s.touches = vec!["web/a.tsx".into()];
                    s
                }],
                "加一步",
            )
            .unwrap();
        let estimate = plan.estimate.unwrap();
        assert_eq!(estimate.steps[0].basis, EstimateBasis::Exact);
        assert!((estimate.steps[0].success - 0.2).abs() < 1e-9);
        assert!((estimate.steps[0].cost - 0.4).abs() < 1e-9);
        assert_eq!(estimate.steps[2].basis, EstimateBasis::Form);
        assert_eq!(estimate.weak, ["s1", "s2", "s3"]);
        assert!(format_estimate(&estimate).contains("建议换更强的模型或拆小"));
    }

    #[test]
    fn nodes_are_credited_to_the_tier_they_ran_on() {
        let (engine, bot, task) = setup();
        engine
            .update_plan(&task.id, vec![step("s1", &[])], "初始计划")
            .unwrap();
        for _ in 0..5 {
            run_on(&engine, &task, &bot, "s1", true, Some(ModelTier::Cheap));
        }
        let profile = engine.self_profile().unwrap();
        assert_eq!(profile.entries.len(), 1);
        assert_eq!(profile.entries[0].model, "cheap");

        // 默认按强档位跑，便宜档位的成绩不算这一格的。
        let estimate = engine
            .estimate_step(&bot, TASK_RUN_TIER, &step("s1", &[]))
            .unwrap();
        assert_eq!(estimate.basis, EstimateBasis::Form);
    }

    #[test]
    fn a_step_marked_done_before_its_node_ends_is_still_calibrated() {
        let (engine, bot, task) = setup();
        engine
            .update_plan(
                &task.id,
                vec![step("s1", &[]), step("s2", &["s1"])],
                "初始计划",
            )
            .unwrap();
        let node = engine
            .create_node(NewNode {
                source_kind: NodeSourceKind::TaskRun,
                source_id: "run".into(),
                room_id: task.room_id.clone(),
                task_id: Some(task.id.clone()),
                step_id: Some("s1".into()),
                bot_id: bot.id.clone(),
                version_id: String::new(),
                model_tier: None,
                retry_of: None,
                state: NodeState::Running,
            })
            .unwrap();
        // 真实的节点干一会儿才会标完成；这里让「标完成」的那版计划晚于节点开始。
        std::thread::sleep(std::time::Duration::from_millis(5));
        let mut done = step("s1", &[]);
        done.status = sa_protocol::StepStatus::Done;
        done.outcome = "做完了".into();
        engine
            .update_plan(&task.id, vec![done, step("s2", &["s1"])], "s1 做完")
            .unwrap();
        engine
            .finish_node(
                &node.id,
                NodeFinish {
                    state: NodeState::Succeeded,
                    verdict: NodeVerdict::Success,
                    verdict_note: String::new(),
                    signatures: vec![],
                    cost: 0.1,
                    trajectory_path: String::new(),
                },
            )
            .unwrap();
        assert_eq!(engine.self_profile().unwrap().calibration[0].n, 1);

        // 做完以后验收没过又重跑：这次没有新的预估，不再计入校准。
        std::thread::sleep(std::time::Duration::from_millis(5));
        let retry = engine
            .create_node(NewNode {
                source_kind: NodeSourceKind::TaskRun,
                source_id: "run".into(),
                room_id: task.room_id.clone(),
                task_id: Some(task.id.clone()),
                step_id: Some("s1".into()),
                bot_id: bot.id.clone(),
                version_id: String::new(),
                model_tier: None,
                retry_of: Some(node.id.clone()),
                state: NodeState::Running,
            })
            .unwrap();
        engine
            .finish_node(
                &retry.id,
                NodeFinish {
                    state: NodeState::Failed,
                    verdict: NodeVerdict::Failure,
                    verdict_note: String::new(),
                    signatures: vec![],
                    cost: 0.1,
                    trajectory_path: String::new(),
                },
            )
            .unwrap();
        assert_eq!(engine.self_profile().unwrap().calibration[0].n, 1);
    }

    #[test]
    fn cancelled_nodes_are_not_counted() {
        let (engine, bot, task) = setup();
        engine
            .update_plan(&task.id, vec![step("s1", &[])], "初始计划")
            .unwrap();
        let node = engine
            .create_node(NewNode {
                source_kind: NodeSourceKind::TaskRun,
                source_id: "run".into(),
                room_id: task.room_id.clone(),
                task_id: Some(task.id.clone()),
                step_id: Some("s1".into()),
                bot_id: bot.id.clone(),
                version_id: String::new(),
                model_tier: None,
                retry_of: None,
                state: NodeState::Running,
            })
            .unwrap();
        engine
            .finish_node(
                &node.id,
                NodeFinish {
                    state: NodeState::Cancelled,
                    verdict: NodeVerdict::Failure,
                    verdict_note: String::new(),
                    signatures: vec![],
                    cost: 0.0,
                    trajectory_path: String::new(),
                },
            )
            .unwrap();
        assert!(engine.self_profile().unwrap().entries.is_empty());
    }

    #[test]
    fn nodes_finished_while_learning_is_off_are_not_counted_and_draft_nothing() {
        let (engine, bot, task) = setup();
        engine
            .update_plan(&task.id, vec![step("s1", &[])], "初始计划")
            .unwrap();
        engine.set_learning(false);
        for _ in 0..3 {
            run(&engine, &task, &bot, "s1", false);
        }
        assert!(engine.self_profile().unwrap().entries.is_empty());
        let drafts = engine.list_reflexes().unwrap();
        assert!(
            drafts.iter().all(|r| !r.name.starts_with("免疫·")),
            "{drafts:?}"
        );

        engine.set_learning(true);
        run(&engine, &task, &bot, "s1", false);
        assert_eq!(engine.self_profile().unwrap().entries.len(), 1);
        assert!(engine
            .list_reflexes()
            .unwrap()
            .iter()
            .all(|r| !r.name.starts_with("免疫·")));
    }
}
