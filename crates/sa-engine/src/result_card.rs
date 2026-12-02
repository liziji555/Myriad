//! 结构化结果卡（01 主控与执行 第 1.1、6 节 & 05 接口 第 6 节 `deliver`）：
//!
//! 任何任务进入 `Review`（无论是执行 Bot 调用 `report(done)` 还是主控调用 `deliver` 工具），
//! 都会在同一数据库事务内汇总生成完整的结构化 `ResultCard` 并挂到交付卡消息（`MessageKind::Delivery`）上：
//! - 一句话结论；
//! - 生成和修改的文件（附变动类型及受体积约束的固化 Diff 快照，历史结果卡和验收清理后仍可原样查看）；
//! - 跑过的检查和结果（命令、实测通过/失败数、状态与简述；跨重试保留前序已通过步骤的实测计数）；
//! - 花费、耗时、用了几个节点、几次重试；
//! - 与预估的对比（汇总计划步骤预算或待 P3 自我画像接入）；
//! - 分支、PR 与独立目录信息（供前端五个结果卡按钮使用）。

use crate::master::insert_decision_in_tx;
use crate::messages::add_message;
use crate::tasks::save_task;
use crate::{
    extract_executable_check, micros_to_cost, now_ms, Audit, Engine, EngineError,
    NewMasterDecision, Result,
};
use sa_protocol::{
    ArtifactKind, BotId, DeskDiff, MasterActionKind, Message, MessageId, MessageKind, MessageState,
    ResultCard, ResultCardCheck, ResultCardEstimateComparison, ResultCardFile, RetryChangeKind,
    RoomId, Sender, StepStatus, Task, TaskId, TaskState,
};
use sa_store::{messages, nodes, plans, rooms, tasks, usage, Transaction};
use std::collections::HashMap;

/// 默认货币标签（未配置时按 CNY 展示）。
pub const DEFAULT_CURRENCY: &str = "CNY";

/// `node_end` 钩子要求继续时写入节点结论的标准前缀，用于交付门禁识别尚未解除的拦截。
pub const NODE_END_VETO_PREFIX: &str = "[node_end 钩子要求继续]";

/// 从单次检查输出里尽可能提取 `(passed, failed)` 计数（支持 `cargo test` 多 target 累加、
/// `vitest`/`jest`（忽略 `Test Files` / `Test Suites` 汇总行以免重复累加）、`pytest` 等常见输出）；
/// 提取不到时按检查成败兜底返回 `(1, 0)` 或 `(0, 1)`。
pub fn extract_check_counts(output: &str, passed_overall: bool) -> (u32, u32) {
    let mut test_passed: Option<u32> = None;
    let mut test_failed: Option<u32> = None;
    let mut suite_passed: Option<u32> = None;
    let mut suite_failed: Option<u32> = None;

    for raw_line in output.lines() {
        let stripped = strip_ansi(raw_line);
        let low = stripped.trim().to_ascii_lowercase();
        if low.is_empty() {
            continue;
        }
        let is_suite_line = low.starts_with("test files") || low.starts_with("test suites");
        let p = find_number_before(&low, " passed");
        let f = find_number_before(&low, " failed");
        if is_suite_line {
            if let Some(n) = p {
                suite_passed = Some(suite_passed.unwrap_or(0).saturating_add(n));
            }
            if let Some(n) = f {
                suite_failed = Some(suite_failed.unwrap_or(0).saturating_add(n));
            }
        } else {
            if let Some(n) = p {
                test_passed = Some(test_passed.unwrap_or(0).saturating_add(n));
            }
            if let Some(n) = f {
                test_failed = Some(test_failed.unwrap_or(0).saturating_add(n));
            }
        }
    }

    let (passed, failed) = if test_passed.is_some() || test_failed.is_some() {
        (test_passed, test_failed)
    } else {
        (suite_passed, suite_failed)
    };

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

/// 剥离测试运行器（如 Vitest / Jest）输出的 ANSI 颜色转义序列，避免干扰行首识别与数字解析。
fn strip_ansi(s: &str) -> String {
    if !s.contains('\x1b') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if matches!(chars.peek(), Some('[')) {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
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
/// `preserve_prior_delivery` 为 `true` 时（用于主控 `deliver` 工具收口交付），保留前一次交付卡里收集到的
/// 检查细节与文件 Diff 快照（同时以最新 `extra_checks`、`file_diffs` 与持久化 `step_checks` 为准）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_result_card_in_tx(
    tx: &Transaction<'_>,
    task: &Task,
    summary_text: &str,
    extra_checks: &[ResultCardCheck],
    file_diffs: &HashMap<String, DeskDiff>,
    currency: &str,
    now: i64,
    preserve_prior_delivery: bool,
) -> sa_store::Result<ResultCard> {
    let currency = if currency.trim().is_empty() {
        DEFAULT_CURRENCY.to_string()
    } else {
        currency.trim().to_string()
    };

    let conclusion = one_line_conclusion(summary_text, &task.title);

    let prior_card = if preserve_prior_delivery {
        messages::latest_result_card_for_task(tx, &task.id)?
    } else {
        None
    };
    let prior_diffs: HashMap<&str, &DeskDiff> = prior_card
        .as_ref()
        .map(|card| {
            card.files
                .iter()
                .filter_map(|f| f.diff.as_ref().map(|d| (f.path.as_str(), d)))
                .collect()
        })
        .unwrap_or_default();

    // 1. 生成和修改的文件 + 分支/PR 链接（绑定固化 Diff 快照）
    let mut files: Vec<ResultCardFile> = Vec::new();
    let mut branch = task.branch.clone();
    let mut pr_url: Option<String> = None;
    for artifact in &task.artifacts {
        match artifact.kind {
            ArtifactKind::File => {
                let diff = file_diffs.get(&artifact.reference).cloned().or_else(|| {
                    prior_diffs
                        .get(artifact.reference.as_str())
                        .cloned()
                        .cloned()
                });
                files.push(ResultCardFile {
                    path: artifact.reference.clone(),
                    change: if artifact.summary.trim().is_empty() {
                        "修改".into()
                    } else {
                        artifact.summary.trim().to_string()
                    },
                    diff,
                });
            }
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

    // 2. 跑过的检查和结果（合并本轮显式收集的检查 + 数据库持久化的 step_checks 完整记录 + 可选保留的前次交付检查）
    let latest_plan = plans::latest(tx, &task.id)?;
    let expected_step_cmds: HashMap<&str, String> = latest_plan
        .as_ref()
        .map(|plan| {
            plan.steps
                .iter()
                .filter_map(|s| extract_executable_check(&s.check).map(|cmd| (s.id.as_str(), cmd)))
                .collect()
        })
        .unwrap_or_default();

    let prior_checks: Vec<ResultCardCheck> = prior_card
        .as_ref()
        .map(|c| c.checks.clone())
        .unwrap_or_default();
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

    let saved_records = nodes::list_step_check_records(tx, &task.id)?;
    let mut saved_entries: Vec<(&String, &nodes::StepCheckRecord)> = saved_records.iter().collect();
    saved_entries.sort_by(|a, b| a.0.cmp(b.0));
    for (step_id, rec) in saved_entries {
        let cmd = rec.command.trim();
        if cmd.is_empty() || check_idx.contains_key(cmd) {
            continue;
        }
        // 若存在最新计划，仅复用与当前步骤可执行命令完全匹配的持久化记录，避免旧命令结果混入。
        if latest_plan.is_some() {
            match expected_step_cmds.get(step_id.as_str()) {
                Some(expected) if expected.trim() == cmd => {}
                _ => continue,
            }
        }
        if rec.passed.is_some() || rec.failed.is_some() {
            let detail = if !rec.detail.trim().is_empty() {
                rec.detail.clone()
            } else {
                default_step_check_detail(&rec.status)
            };
            check_idx.insert(cmd.to_string(), checks.len());
            checks.push(ResultCardCheck {
                command: cmd.to_string(),
                passed: rec.passed,
                failed: rec.failed,
                status: rec.status.clone(),
                detail,
            });
            continue;
        }
        if let Some(prior) = prior_by_cmd.get(cmd) {
            if prior.status == rec.status {
                check_idx.insert(cmd.to_string(), checks.len());
                checks.push((*prior).clone());
                continue;
            }
        }
        // 历史未持久化实测计数的旧记录：保留 passed/failed 为 None，不伪造“通过 1”。
        check_idx.insert(cmd.to_string(), checks.len());
        checks.push(ResultCardCheck {
            command: cmd.to_string(),
            passed: None,
            failed: None,
            status: rec.status.clone(),
            detail: if !rec.detail.trim().is_empty() {
                rec.detail.clone()
            } else {
                default_step_check_detail(&rec.status)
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

fn default_step_check_detail(status: &str) -> String {
    match status {
        "passed" => "步骤客观验收通过".into(),
        "failed" => "步骤客观验收未通过".into(),
        _ => "待执行".into(),
    }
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
    /// - 拒绝无负责人任务进入 `Review`（确保打回/继续修改均可重启执行）；
    /// - 在同一事务内校验最新计划的全部可执行客观验收命令均已持久化通过，禁止绕过失败/未跑检查交付；
    /// - 无条件递增 `task.rev` 并发出 `TaskUpdated` 事件（即使重发交付也通知打开着的任务面板刷新）；
    /// - 生成包含全部固定字段的结构化 `ResultCard`、发出交付卡消息并记录 `MasterActionKind::Deliver` 决策。
    #[allow(clippy::too_many_arguments)]
    pub fn deliver_task(
        &self,
        room_id: &RoomId,
        bot_id: &BotId,
        task_id: &TaskId,
        conclusion: &str,
        extra_checks: &[ResultCardCheck],
        file_diffs: &HashMap<String, DeskDiff>,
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
            if task.owner_bot_id.is_none() {
                return Ok(Err(EngineError::Invalid(
                    "任务还没有指定负责人，不能交付验收；请先指定负责的 Bot".into(),
                )));
            }

            // 客观验收门禁（01 第 4 节）：若计划声明了可执行验收命令，必须已有匹配的持久化 passed 记录；
            // 已取消（Cancelled）步骤视为跳过不再要求运行；主控传入的 extra_checks 仅作展示补充，不能替代门禁。
            if let Some(plan) = plans::latest(tx, &task.id)? {
                let saved_checks = nodes::list_step_check_records(tx, &task.id)?;
                for step in &plan.steps {
                    if step.status == StepStatus::Cancelled {
                        continue;
                    }
                    if step.status == StepStatus::Failed {
                        return Ok(Err(EngineError::Invalid(format!(
                            "步骤「{}」处于失败状态，不能直接交付验收",
                            step.id
                        ))));
                    }
                    if let Some(expected_cmd) = extract_executable_check(&step.check) {
                        let passed = saved_checks.get(&step.id).is_some_and(|rec| {
                            rec.status == "passed" && rec.command.trim() == expected_cmd.trim()
                        });
                        if !passed {
                            return Ok(Err(EngineError::Invalid(format!(
                                "步骤「{}」的客观验收检查尚未通过，不能绕过检查直接交付",
                                step.id
                            ))));
                        }
                    }
                }
            }

            // node_end 钩子拦截门禁：若任务尚未进入 Review，反向扫描已结束节点历史直到遇到一个真正通过的新节点；
            // 若在任何新通过节点之前存在被 node_end 钩子拦截的节点（中间即使出现被停止/取消/中断的后续节点也不算解除拦截），
            // 则禁止通过 deliver 手动绕过直接进入 Review。
            if task.state != TaskState::Review {
                let task_nodes = nodes::list_for_task(tx, &task.id)?;
                for node in task_nodes.iter().rev().filter(|n| n.state.is_finished()) {
                    if node.state == sa_protocol::NodeState::Succeeded
                        && node.verdict == Some(sa_protocol::NodeVerdict::Success)
                    {
                        break;
                    }
                    if node.verdict == Some(sa_protocol::NodeVerdict::Failure)
                        && node.verdict_note.contains(NODE_END_VETO_PREFIX)
                    {
                        return Ok(Err(EngineError::Invalid(format!(
                            "节点（{}）被 node_end 钩子拦截要求继续，且尚未有后续通过节点解除拦截，不能直接交付：{}",
                            node.id, node.verdict_note
                        ))));
                    }
                }
            }

            task.state = TaskState::Review;
            task.note = String::new();
            // 无论原本是否已在 Review，都推进 task.rev 并广播 TaskUpdated，确保侧边任务面板同步刷新最新结果卡。
            save_task(tx, &mut task, now)?;
            sa_store::master::clear_pending_question(tx, &task.id)?;

            let result_card = build_result_card_in_tx(
                tx,
                &task,
                conclusion,
                extra_checks,
                file_diffs,
                currency,
                now,
                true,
            )?;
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
    fn extract_check_counts_parses_cargo_vitest_jest_and_pytest_outputs() {
        // Cargo 多测试二进制累加
        let cargo_out = "\
running 12 tests
test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured
running 5 tests
test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured";
        assert_eq!(extract_check_counts(cargo_out, true), (17, 0));

        // Vitest 同时打印 Test Files 和 Tests：必须取 Tests 而不是相加
        let vitest_out = "\
\x1b[2m Test Files \x1b[22m \x1b[1m\x1b[32m2 passed\x1b[39m\x1b[22m (2)
\x1b[2m      Tests \x1b[22m \x1b[1m\x1b[32m18 passed\x1b[39m\x1b[22m (18)
   Duration  1.3s";
        assert_eq!(extract_check_counts(vitest_out, true), (18, 0));

        // Jest 同时打印 Test Suites 和 Tests：必须取 Tests 而不是相加
        let jest_out = "\
Test Suites: 1 failed, 2 passed, 3 total
Tests:       2 failed, 18 passed, 20 total";
        assert_eq!(extract_check_counts(jest_out, false), (18, 2));

        // pytest
        assert_eq!(
            extract_check_counts("2 failed, 8 passed in 0.42s", false),
            (8, 2)
        );
        assert_eq!(extract_check_counts("all good", true), (1, 0));
        assert_eq!(extract_check_counts("boom", false), (0, 1));
    }

    #[test]
    fn entering_review_always_attaches_complete_result_card_with_estimate_comparison_and_diffs() {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        let bot = engine.create_bot("小助手", ModelTier::Mid, "").unwrap();
        let room = engine.create_room("开发室").unwrap();
        engine.add_room_member(&room.id, &bot.id).unwrap();
        let task = engine
            .create_task(crate::NewTask {
                room_id: room.id.clone(),
                title: "实现结构化结果卡".into(),
                scope: "补齐字段并加测试".into(),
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
                    goal: "实现并跑测".into(),
                    role: "开发".into(),
                    needs: vec![],
                    effect: StepEffect::Write,
                    touches: vec!["src/lib.rs".into()],
                    check: "cargo test".into(),
                    fallback: String::new(),
                    budget: Some(StepBudget {
                        cny: Some(2.0),
                        minutes: Some(10),
                    }),
                    status: StepStatus::Done,
                    outcome: "完成".into(),
                }],
                "初始计划",
            )
            .unwrap();

        let (run, _, _) = engine.start_run(&task.id, &bot.id).unwrap();
        let mut diffs = HashMap::new();
        diffs.insert(
            "src/lib.rs".to_string(),
            DeskDiff {
                path: "src/lib.rs".into(),
                binary: false,
                truncated: false,
                patch: "@@ -1 +1 @@\n-old\n+new\n".into(),
            },
        );
        let finished = engine
            .finish_run_with_delivery(
                &run.id,
                crate::RunOutcome {
                    state: RunState::Succeeded,
                    task_state: Some(TaskState::Review),
                    note: String::new(),
                    report: Some(Report {
                        status: ReportStatus::Done,
                        summary: "已实现结构化结果卡并通过全部测试\n\n细节见文件列表。".into(),
                    }),
                    error: None,
                    artifacts: Some(vec![
                        (
                            ArtifactKind::Branch,
                            "sa/task-card".into(),
                            "任务分支".into(),
                        ),
                        (ArtifactKind::File, "src/lib.rs".into(), "修改".into()),
                    ]),
                },
                None,
                &[sa_store::nodes::StepCheckRecord {
                    step_id: "s1".into(),
                    status: "passed".into(),
                    command: "cargo test".into(),
                    passed: Some(15),
                    failed: Some(0),
                    detail: "test result: ok. 15 passed; 0 failed".into(),
                }],
                &[],
                &diffs,
                "CNY",
            )
            .unwrap();
        assert_eq!(finished.state, TaskState::Review);

        let card = engine
            .task_result_card(&task.id)
            .unwrap()
            .expect("进入 Review 必须生成结构化结果卡");
        assert_eq!(card.conclusion, "已实现结构化结果卡并通过全部测试");
        assert_eq!(card.files.len(), 1);
        assert_eq!(card.files[0].path, "src/lib.rs");
        assert_eq!(
            card.files[0].diff.as_ref().map(|d| d.patch.as_str()),
            Some("@@ -1 +1 @@\n-old\n+new\n")
        );
        assert_eq!(card.checks.len(), 1);
        assert_eq!(card.checks[0].passed, Some(15));
        assert_eq!(card.checks[0].failed, Some(0));
        assert_eq!(card.branch.as_deref(), Some("sa/task-card"));
        assert_eq!(card.estimate_comparison.estimated_cost, Some(2.0));
        assert_eq!(card.estimate_comparison.estimated_minutes, Some(10));
        assert!(card.estimate_comparison.summary.contains("预计 2.00 CNY"));
        assert!(card.estimate_comparison.summary.contains("预计 10 分钟"));
    }

    #[test]
    fn master_deliver_enforces_owner_and_acceptance_checks_and_bumps_rev_on_redelivery() {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        let bot = engine.create_bot("主控", ModelTier::Strong, "").unwrap();
        let room = engine.create_room("主控室").unwrap();
        engine.add_room_member(&room.id, &bot.id).unwrap();

        // 1. 无负责人草稿不允许直接交付
        let ownerless = engine
            .create_task(crate::NewTask {
                room_id: room.id.clone(),
                title: "未分配草稿".into(),
                scope: "先定负责人".into(),
                acceptance: String::new(),
                owner_bot_id: None,
                created_by: Sender::User,
                workspace: String::new(),
            })
            .unwrap();
        assert!(engine
            .deliver_task(
                &room.id,
                &bot.id,
                &ownerless.id,
                "想绕过负责人交付",
                &[],
                &HashMap::new(),
                "CNY",
            )
            .is_err());

        // 2. 带有失败/未通过客观检查的任务不允许主控绕过交付
        let task = engine
            .create_task(crate::NewTask {
                room_id: room.id.clone(),
                title: "重构调度器".into(),
                scope: "梳理并行调度逻辑".into(),
                acceptance: "全部单测通过".into(),
                owner_bot_id: Some(bot.id.clone()),
                created_by: Sender::User,
                workspace: String::new(),
            })
            .unwrap();
        engine
            .update_plan(
                &task.id,
                vec![
                    PlanStep {
                        id: "s1".into(),
                        goal: "修改并跑单测".into(),
                        role: "开发".into(),
                        needs: vec![],
                        effect: StepEffect::Write,
                        touches: vec!["src/scheduler.rs".into()],
                        check: "cargo test -p sa-orchestrator".into(),
                        fallback: String::new(),
                        budget: None,
                        status: StepStatus::Done,
                        outcome: "已完成修改".into(),
                    },
                    PlanStep {
                        id: "s2".into(),
                        goal: "已取消的可选基准检查".into(),
                        role: "开发".into(),
                        needs: vec![],
                        effect: StepEffect::Read,
                        touches: vec![],
                        check: "cargo bench".into(),
                        fallback: String::new(),
                        budget: None,
                        status: StepStatus::Cancelled,
                        outcome: String::new(),
                    },
                ],
                "带验收命令与已取消步骤的计划",
            )
            .unwrap();

        // 客观检查未跑过，即便主控自己传了 extra_checks 也不得放行
        assert!(engine
            .deliver_task(
                &room.id,
                &bot.id,
                &task.id,
                "试图绕过未跑检查",
                &[ResultCardCheck {
                    command: "cargo test -p sa-orchestrator".into(),
                    passed: Some(99),
                    failed: Some(0),
                    status: "passed".into(),
                    detail: "fake".into(),
                }],
                &HashMap::new(),
                "CNY",
            )
            .is_err());

        // 模拟一轮客观检查失败 -> 任务 Blocked -> 依然拒绝交付
        let (r1, _, _) = engine.start_run(&task.id, &bot.id).unwrap();
        engine
            .finish_run_with_delivery(
                &r1.id,
                crate::RunOutcome {
                    state: RunState::Succeeded,
                    task_state: Some(TaskState::Blocked),
                    note: "测试失败".into(),
                    report: None,
                    error: None,
                    artifacts: None,
                },
                None,
                &[sa_store::nodes::StepCheckRecord {
                    step_id: "s1".into(),
                    status: "failed".into(),
                    command: "cargo test -p sa-orchestrator".into(),
                    passed: Some(2),
                    failed: Some(1),
                    detail: "1 failed".into(),
                }],
                &[],
                &HashMap::new(),
                "CNY",
            )
            .unwrap();
        assert!(engine
            .deliver_task(
                &room.id,
                &bot.id,
                &task.id,
                "试图绕过失败检查",
                &[],
                &HashMap::new(),
                "CNY",
            )
            .is_err());

        // 客观检查持久化通过后允许交付，且再次重发交付会递增 task.rev
        let (r2, _, _) = engine
            .resume_task(&task.id, "修复测试", None)
            .and_then(|_| engine.start_run(&task.id, &bot.id))
            .unwrap();
        engine
            .finish_run_with_delivery(
                &r2.id,
                crate::RunOutcome {
                    state: RunState::Succeeded,
                    task_state: Some(TaskState::Waiting),
                    note: String::new(),
                    report: None,
                    error: None,
                    artifacts: None,
                },
                None,
                &[sa_store::nodes::StepCheckRecord {
                    step_id: "s1".into(),
                    status: "passed".into(),
                    command: "cargo test -p sa-orchestrator".into(),
                    passed: Some(18),
                    failed: Some(0),
                    detail: "18 passed; 0 failed".into(),
                }],
                &[],
                &HashMap::new(),
                "CNY",
            )
            .unwrap();

        let (delivered1, msg1) = engine
            .deliver_task(
                &room.id,
                &bot.id,
                &task.id,
                "调度器重构完成，18 项测试全过",
                &[],
                &HashMap::new(),
                "CNY",
            )
            .unwrap();
        assert_eq!(delivered1.state, TaskState::Review);
        assert_eq!(msg1.kind, MessageKind::Delivery);
        assert_eq!(
            msg1.result_card.as_ref().unwrap().checks[0].passed,
            Some(18)
        );

        let (delivered2, _) = engine
            .deliver_task(
                &room.id,
                &bot.id,
                &task.id,
                "更新交付结论：调度器重构完成，全部验收通过",
                &[],
                &HashMap::new(),
                "CNY",
            )
            .unwrap();
        assert!(
            delivered2.rev > delivered1.rev,
            "重发交付必须递增 task.rev 以便侧边面板刷新"
        );
        let decisions = engine.list_master_decisions(&task.id).unwrap();
        assert!(decisions
            .iter()
            .any(|d| d.action == MasterActionKind::Deliver));
    }
}
