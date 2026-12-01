//! 结构化结果卡（01 主控与执行 第 1.1、6 节 & 05 接口 第 6 节 `deliver`）：
//!
//! 任何任务进入 `Review`（无论是执行 Bot 调用 `report(done)` 还是主控调用 `deliver` 工具），
//! 都会在同一数据库事务内汇总生成完整的结构化 `ResultCard` 并挂到交付卡消息（`MessageKind::Delivery`）上：
//! - 一句话结论；
//! - 生成和修改的文件（附变动类型，前端可点开查看 Diff）；
//! - 跑过的检查和结果（命令、通过/失败数、状态与简述）；
//! - 花费、耗时、用了几个节点、几次重试；
//! - 与预估的对比（汇总计划步骤预算或待 P3 自我画像接入）；
//! - 分支、PR 与独立目录信息（供前端五个结果卡按钮使用）。

use crate::master::insert_decision_in_tx;
use crate::messages::add_message;
use crate::tasks::save_task;
use crate::{micros_to_cost, now_ms, Audit, Engine, EngineError, NewMasterDecision, Result};
use sa_protocol::{
    ArtifactKind, BotId, MasterActionKind, Message, MessageId, MessageKind, MessageState,
    ResultCard, ResultCardCheck, ResultCardEstimateComparison, ResultCardFile, RetryChangeKind,
    RoomId, Sender, Task, TaskId, TaskState,
};
use sa_store::{messages, nodes, plans, rooms, tasks, usage, Transaction};
use std::collections::HashMap;

/// 默认货币标签（未配置时按 CNY 展示）。
pub const DEFAULT_CURRENCY: &str = "CNY";

/// 从单次检查输出里尽可能提取 `(passed, failed)` 计数（支持 `cargo test`、`vitest`/`jest`、`pytest` 等常见输出）；
/// 提取不到时按检查成败兜底返回 `(1, 0)` 或 `(0, 1)`。
pub fn extract_check_counts(output: &str, passed_overall: bool) -> (u32, u32) {
    let mut passed: Option<u32> = None;
    let mut failed: Option<u32> = None;

    for line in output.lines() {
        let low = line.to_lowercase();
        if let Some(n) = find_number_before(&low, " passed") {
            passed = Some(passed.unwrap_or(0).saturating_add(n));
        }
        if let Some(n) = find_number_before(&low, " failed") {
            failed = Some(failed.unwrap_or(0).saturating_add(n));
        }
    }

    match (passed, failed) {
        (Some(p), Some(f)) if p > 0 || f > 0 => (p, f),
        (Some(p), None) if p > 0 => (p, if passed_overall { 0 } else { 1 }),
        (None, Some(f)) if f > 0 => (0, f),
        _ => {
            if passed_overall {
                (1, 0)
            } else {
                (0, 1)
            }
        }
    }
}

fn find_number_before(line: &str, needle: &str) -> Option<u32> {
    let idx = line.find(needle)?;
    let prefix = line[..idx].trim_end();
    let digits: String = prefix
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse::<u32>().ok()
    }
}

/// 提取简洁的一句话结论（取首行非空文字，最长 240 字符）。
pub fn one_line_conclusion(summary: &str, fallback_title: &str) -> String {
    let first = summary
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let cleaned = first.trim_start_matches('#').trim();
    if cleaned.is_empty() {
        format!("已完成任务「{fallback_title}」")
    } else {
        cleaned.chars().take(240).collect()
    }
}

/// 在已有写事务中汇总构建任务的结构化 `ResultCard`（01 主控与执行 第 6 节）。
/// `preserve_prior_checks` 为 `true` 时（用于主控 `deliver` 工具收口交付），保留前一次交付卡里收集到的
/// 检查细节与计数，同时以最新 `extra_checks` 与持久化 `step_checks` 的状态为准。
pub(crate) fn build_result_card_in_tx(
    tx: &Transaction<'_>,
    task: &Task,
    summary_text: &str,
    extra_checks: &[ResultCardCheck],
    currency: &str,
    now: i64,
    preserve_prior_checks: bool,
) -> sa_store::Result<ResultCard> {
    let currency = if currency.trim().is_empty() {
        DEFAULT_CURRENCY.to_string()
    } else {
        currency.trim().to_string()
    };

    let conclusion = one_line_conclusion(summary_text, &task.title);

    // 1. 生成和修改的文件 + 分支/PR 链接
    let mut files: Vec<ResultCardFile> = Vec::new();
    let mut branch = task.branch.clone();
    let mut pr_url: Option<String> = None;
    for artifact in &task.artifacts {
        match artifact.kind {
            ArtifactKind::File => files.push(ResultCardFile {
                path: artifact.reference.clone(),
                change: if artifact.summary.trim().is_empty() {
                    "修改".into()
                } else {
                    artifact.summary.trim().to_string()
                },
            }),
            ArtifactKind::Branch => {
                if branch.is_none() && !artifact.reference.trim().is_empty() {
                    branch = Some(artifact.reference.clone());
                }
            }
            ArtifactKind::Pr => {
                if !artifact.reference.trim().is_empty() {
                    pr_url = Some(artifact.reference.clone());
                }
            }
            ArtifactKind::Report => {}
        }
    }

    // 2. 跑过的检查和结果（合并本轮显式收集的检查 + 数据库持久化的 step_checks + 可选保留的前次交付检查）
    let prior_checks: Vec<ResultCardCheck> = if preserve_prior_checks {
        messages::latest_result_card_for_task(tx, &task.id)?
            .map(|c| c.checks)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let prior_by_cmd: HashMap<&str, &ResultCardCheck> =
        prior_checks.iter().map(|c| (c.command.trim(), c)).collect();

    let mut checks: Vec<ResultCardCheck> = Vec::new();
    let mut check_idx: HashMap<String, usize> = HashMap::new();
    for check in extra_checks {
        let cmd = check.command.trim();
        if cmd.is_empty() {
            continue;
        }
        if let Some(&idx) = check_idx.get(cmd) {
            checks[idx] = check.clone();
        } else {
            check_idx.insert(cmd.to_string(), checks.len());
            checks.push(check.clone());
        }
    }
    let saved_checks = nodes::list_step_checks(tx, &task.id)?;
    let mut saved_entries: Vec<(&String, &(String, String))> = saved_checks.iter().collect();
    saved_entries.sort_by(|a, b| a.0.cmp(b.0));
    for (_step_id, (status, cmd)) in saved_entries {
        let cmd = cmd.trim();
        if cmd.is_empty() || check_idx.contains_key(cmd) {
            continue;
        }
        if let Some(prior) = prior_by_cmd.get(cmd) {
            if prior.status == *status {
                check_idx.insert(cmd.to_string(), checks.len());
                checks.push((*prior).clone());
                continue;
            }
        }
        let (passed, failed) = match status.as_str() {
            "passed" => (1, 0),
            "failed" => (0, 1),
            _ => (0, 0),
        };
        check_idx.insert(cmd.to_string(), checks.len());
        checks.push(ResultCardCheck {
            command: cmd.to_string(),
            passed,
            failed,
            status: status.clone(),
            detail: match status.as_str() {
                "passed" => "步骤客观验收通过".into(),
                "failed" => "步骤客观验收未通过".into(),
                _ => "待执行".into(),
            },
        });
    }
    for prior in &prior_checks {
        let cmd = prior.command.trim();
        if cmd.is_empty() || check_idx.contains_key(cmd) {
            continue;
        }
        check_idx.insert(cmd.to_string(), checks.len());
        checks.push(prior.clone());
    }

    // 3. 花费、耗时、节点数、重试次数
    let cost = micros_to_cost(usage::task_cost(tx, &task.id)?);
    let task_nodes = nodes::list_for_task(tx, &task.id)?;
    let task_runs = tasks::list_runs(tx, &task.id)?;

    let (node_count, retry_count, duration_ms) = if !task_nodes.is_empty() {
        let count = task_nodes.len() as u32;
        let retries = task_nodes.iter().filter(|n| n.retry_of.is_some()).count() as u32;
        let mut total_ms: u64 = 0;
        for n in &task_nodes {
            let end = n.ended_at.unwrap_or(now);
            if end > n.started_at {
                total_ms = total_ms.saturating_add((end - n.started_at) as u64);
            }
        }
        (count, retries, total_ms)
    } else {
        let count = task_runs.len() as u32;
        let retries = count.saturating_sub(1);
        let mut total_ms: u64 = 0;
        for r in &task_runs {
            let end = r.ended_at.unwrap_or(now);
            if end > r.started_at {
                total_ms = total_ms.saturating_add((end - r.started_at) as u64);
            }
        }
        if total_ms == 0 && now > task.created_at {
            total_ms = (now - task.created_at) as u64;
        }
        (count, retries, total_ms)
    };

    // 4. 与预估的对比（优先汇总落盘计划中各步骤的 budget.cny / budget.minutes）
    let latest_plan = plans::latest(tx, &task.id)?;
    let mut est_cost_sum = 0.0_f64;
    let mut has_est_cost = false;
    let mut est_min_sum = 0_u32;
    let mut has_est_min = false;
    if let Some(plan) = latest_plan {
        for step in &plan.steps {
            if let Some(b) = &step.budget {
                if let Some(cny) = b.cny {
                    if cny > 0.0 {
                        est_cost_sum += cny;
                        has_est_cost = true;
                    }
                }
                if let Some(mins) = b.minutes {
                    if mins > 0 {
                        est_min_sum = est_min_sum.saturating_add(mins);
                        has_est_min = true;
                    }
                }
            }
        }
    }
    let estimated_cost = has_est_cost.then_some(est_cost_sum);
    let estimated_minutes = has_est_min.then_some(est_min_sum);
    let actual_seconds = duration_ms / 1000;
    let comparison_summary = format_estimate_comparison(
        estimated_cost,
        cost,
        &currency,
        estimated_minutes,
        actual_seconds,
    );

    Ok(ResultCard {
        conclusion,
        files,
        checks,
        cost,
        currency,
        duration_ms,
        node_count,
        retry_count,
        estimate_comparison: ResultCardEstimateComparison {
            estimated_cost,
            actual_cost: cost,
            estimated_minutes,
            actual_seconds,
            summary: comparison_summary,
        },
        branch,
        pr_url,
        workdir: task.workdir.clone(),
    })
}

fn format_estimate_comparison(
    estimated_cost: Option<f64>,
    actual_cost: f64,
    currency: &str,
    estimated_minutes: Option<u32>,
    actual_seconds: u64,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(est) = estimated_cost {
        let delta = actual_cost - est;
        let trend = if delta.abs() < 0.005 {
            "与预估持平"
        } else if delta < 0.0 {
            "低于预估"
        } else {
            "高于预估"
        };
        parts.push(format!(
            "花费实际 {:.2} / 预计 {:.2} {}（{}）",
            actual_cost, est, currency, trend
        ));
    }
    if let Some(mins) = estimated_minutes {
        let est_secs = u64::from(mins) * 60;
        let trend = if actual_seconds <= est_secs {
            "按时完成"
        } else {
            "超出预计耗时"
        };
        parts.push(format!(
            "耗时实际 {} / 预计 {} 分钟（{}）",
            format_duration_zh(actual_seconds),
            mins,
            trend
        ));
    }
    if parts.is_empty() {
        "暂无事前预估（未声明步骤预算，P3 自我画像接入后自动对比）".into()
    } else {
        parts.join("；")
    }
}

fn format_duration_zh(secs: u64) -> String {
    if secs < 60 {
        format!("{secs} 秒")
    } else {
        let m = secs / 60;
        let s = secs % 60;
        if s == 0 {
            format!("{m} 分钟")
        } else {
            format!("{m} 分 {s} 秒")
        }
    }
}

impl Engine {
    /// 查询任务最新一张结构化结果卡（`GET /api/tasks/{id}/result` / `sa task result`）。
    pub fn task_result_card(&self, task_id: &TaskId) -> Result<Option<ResultCard>> {
        self.store.read(|conn| {
            if tasks::get(conn, task_id)?.is_none() {
                return Ok(Err(EngineError::NotFound("没有这个任务".into())));
            }
            Ok(Ok(messages::latest_result_card_for_task(conn, task_id)?))
        })?
    }

    /// 主控「交付」动作（01 第 1.3、6 节 & 05 第 6 节 `deliver` 工具）：
    /// 将任务推进至 `Review`（若尚未处于 `Review`），生成包含全部固定字段的结构化 `ResultCard`
    /// 并发出交付卡消息（`MessageKind::Delivery`），同时记录一条 `MasterActionKind::Deliver` 决策。
    pub fn deliver_task(
        &self,
        room_id: &RoomId,
        bot_id: &BotId,
        task_id: &TaskId,
        conclusion: &str,
        extra_checks: &[ResultCardCheck],
        currency: &str,
    ) -> Result<(Task, Message)> {
        let conclusion = conclusion.trim();
        if conclusion.is_empty() {
            return Err(EngineError::Invalid("交付结论不能为空".into()));
        }
        let now = now_ms();
        let (task, msg, seq) = self.store.write(|tx| {
            if rooms::get(tx, room_id)?.is_none() {
                return Ok(Err(EngineError::NotFound("没有这个房间".into())));
            }
            let Some(mut task) = tasks::get(tx, task_id)? else {
                return Ok(Err(EngineError::NotFound("没有这个任务".into())));
            };
            if &task.room_id != room_id {
                return Ok(Err(EngineError::Invalid("任务不属于当前房间".into())));
            }
            if task.state == TaskState::Working {
                return Ok(Err(EngineError::Invalid(
                    "任务仍在执行中，请等待执行完成或先停止后再交付".into(),
                )));
            }
            if task.state.is_terminal() {
                return Ok(Err(EngineError::Invalid(format!(
                    "任务已处于「{}」，不能再交付",
                    crate::state_label(task.state)
                ))));
            }
            if task.state != TaskState::Review {
                task.state = TaskState::Review;
                task.note = String::new();
                save_task(tx, &mut task, now)?;
            }
            sa_store::master::clear_pending_question(tx, &task.id)?;

            let result_card =
                build_result_card_in_tx(tx, &task, conclusion, extra_checks, currency, now, true)?;
            let delivery = Message {
                id: MessageId::new(),
                room_id: room_id.clone(),
                seq: 0,
                sender: Sender::Bot {
                    bot_id: bot_id.clone(),
                },
                kind: MessageKind::Delivery,
                content: conclusion.to_string(),
                steps: vec![],
                mentions: vec![],
                hop: 0,
                task_id: Some(task.id.clone()),
                run_id: None,
                origin: None,
                result_card: Some(result_card),
                reply_to: vec![],
                state: MessageState::Complete,
                error: None,
                rev: 1,
                created_at: now,
                updated_at: now,
            };
            let (delivery, seq) = add_message(tx, delivery)?;
            insert_decision_in_tx(
                tx,
                NewMasterDecision {
                    room_id: room_id.clone(),
                    task_id: Some(task.id.clone()),
                    step_id: None,
                    node_id: None,
                    action: MasterActionKind::Deliver,
                    reason: conclusion.chars().take(240).collect(),
                    approach_kind: RetryChangeKind::Initial,
                    approach_key: format!("deliver:{}", task.id.as_str()),
                    approach_note: "生成结构化结果卡并交付验收".into(),
                    model_tier: None,
                    situation_json: "{}".into(),
                },
                now,
            )?;
            Ok(Ok((task, delivery, seq)))
        })??;
        self.publish(seq);
        self.audit(
            Audit::system(
                "task.delivered",
                format!("主控生成结果卡并交付任务「{}」", task.title),
            )
            .room(room_id)
            .task(Some(&task.id))
            .detail(conclusion),
        );
        Ok((task, msg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_protocol::{
        ModelTier, PlanStep, Report, ReportStatus, RunState, StepBudget, StepEffect, StepStatus,
    };
    use sa_store::Store;

    #[test]
    fn extract_check_counts_parses_cargo_vitest_and_pytest_outputs() {
        assert_eq!(
            extract_check_counts("test result: ok. 12 passed; 0 failed; 0 ignored", true),
            (12, 0)
        );
        assert_eq!(
            extract_check_counts("Tests  199 passed (199)\nDuration 1.3s", true),
            (199, 0)
        );
        assert_eq!(
            extract_check_counts("2 failed, 8 passed in 0.42s", false),
            (8, 2)
        );
        assert_eq!(extract_check_counts("all good", true), (1, 0));
        assert_eq!(extract_check_counts("boom", false), (0, 1));
    }

    #[test]
    fn entering_review_always_attaches_complete_result_card_with_estimate_comparison() {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        let bot = engine.create_bot("工程师", ModelTier::Strong, "").unwrap();
        let room = engine.create_room("开发").unwrap();
        engine.add_room_member(&room.id, &bot.id).unwrap();
        let task = engine
            .create_task(crate::NewTask {
                room_id: room.id.clone(),
                title: "新增结果卡".into(),
                scope: "交付时附上完整结果卡".into(),
                acceptance: "cargo test 通过".into(),
                owner_bot_id: Some(bot.id.clone()),
                created_by: Sender::User,
                workspace: String::new(),
            })
            .unwrap();
        engine
            .update_plan(
                &task.id,
                vec![PlanStep {
                    id: "s1".into(),
                    goal: "实现并自测".into(),
                    role: "开发".into(),
                    needs: vec![],
                    effect: StepEffect::Write,
                    touches: vec!["crates/sa-engine".into()],
                    check: "cargo test -p sa-engine".into(),
                    budget: Some(StepBudget {
                        cny: Some(1.5),
                        minutes: Some(5),
                    }),
                    fallback: String::new(),
                    status: StepStatus::Pending,
                    outcome: String::new(),
                }],
                "建计划",
            )
            .unwrap();

        let (run, _, _) = engine.start_run(&task.id, &bot.id).unwrap();
        engine
            .finish_run_with_delivery(
                &run.id,
                crate::RunOutcome {
                    state: RunState::Succeeded,
                    report: Some(Report {
                        status: ReportStatus::Done,
                        summary: "已完成结果卡生成与单测验证\n细节见改动文件".into(),
                    }),
                    error: None,
                    task_state: Some(TaskState::Review),
                    note: String::new(),
                    artifacts: Some(vec![
                        (ArtifactKind::Branch, "sa/task-1".into(), "任务分支".into()),
                        (
                            ArtifactKind::File,
                            "crates/sa-engine/src/result_card.rs".into(),
                            "新增".into(),
                        ),
                    ]),
                },
                None,
                &[(
                    "s1".into(),
                    "passed".into(),
                    "cargo test -p sa-engine".into(),
                )],
                &[ResultCardCheck {
                    command: "cargo test -p sa-engine".into(),
                    passed: 64,
                    failed: 0,
                    status: "passed".into(),
                    detail: "test result: ok. 64 passed; 0 failed".into(),
                }],
                "CNY",
            )
            .unwrap();

        let card = engine
            .task_result_card(&task.id)
            .unwrap()
            .expect("进入 Review 必须生成结构化结果卡");
        assert_eq!(card.conclusion, "已完成结果卡生成与单测验证");
        assert_eq!(card.files.len(), 1);
        assert_eq!(card.files[0].path, "crates/sa-engine/src/result_card.rs");
        assert_eq!(card.checks.len(), 1);
        assert_eq!(card.checks[0].passed, 64);
        assert_eq!(card.checks[0].failed, 0);
        assert_eq!(card.node_count, 1);
        assert_eq!(card.retry_count, 0);
        assert_eq!(card.branch.as_deref(), Some("sa/task-1"));
        assert_eq!(card.estimate_comparison.estimated_cost, Some(1.5));
        assert_eq!(card.estimate_comparison.estimated_minutes, Some(5));
        assert!(card.estimate_comparison.summary.contains("预计 1.50 CNY"));
    }

    #[test]
    fn master_deliver_task_moves_to_review_and_records_decision() {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        let master = engine.create_bot("主控", ModelTier::Mid, "").unwrap();
        let room = engine.create_room("开发").unwrap();
        engine.add_room_member(&room.id, &master.id).unwrap();
        let task = engine
            .create_task(crate::NewTask {
                room_id: room.id.clone(),
                title: "调研总结".into(),
                scope: "汇总结论并交付".into(),
                acceptance: String::new(),
                owner_bot_id: Some(master.id.clone()),
                created_by: Sender::User,
                workspace: String::new(),
            })
            .unwrap();

        let (delivered, msg) = engine
            .deliver_task(
                &room.id,
                &master.id,
                &task.id,
                "调研完成，建议采用方案 B",
                &[ResultCardCheck {
                    command: "人工核对清单".into(),
                    passed: 3,
                    failed: 0,
                    status: "passed".into(),
                    detail: "全部通过".into(),
                }],
                "CNY",
            )
            .unwrap();
        assert_eq!(delivered.state, TaskState::Review);
        let card = msg.result_card.expect("deliver 必须带结果卡");
        assert_eq!(card.conclusion, "调研完成，建议采用方案 B");
        assert_eq!(card.checks[0].passed, 3);
        let decisions = engine.list_master_decisions(&task.id).unwrap();
        assert!(decisions
            .iter()
            .any(|d| d.action == MasterActionKind::Deliver));
    }
}
