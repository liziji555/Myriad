//! 主控动作回路与固定格式「局面」（01 主控与执行 第 1.3 节、05 接口 第 6 节）：
//! - 七个动作：回答（`answer`）、规划（`plan`）、派活（`dispatch`）、重试（`retry`）、问你（`ask_user`）、交付（`deliver`）、放弃（`give_up`）；
//! - 固定格式「局面」：任务目标、计划和每步状态、最近回报的结论与失败签名、剩余预算、相关经验（严格上限 800 token），不把整段历史对话塞给主控；
//! - 重试硬规则：每步默认最多重试 2 次（共 3 次尝试），每次重试必须换做法（换 Bot / 换模型 / 换策略之一），不许原样重来；
//! - 超过 3 次尝试、没有新做法或预算用完时，主控选择「放弃」并输出结构化「说明卡」（做到哪 / 卡在哪 / 建议怎么办）；
//! - 提供 `ask_user` 主控工具发出「提问卡」。

use crate::room::db;
use crate::{work, Shared};
use async_trait::async_trait;
use sa_engine::{
    canonical_approach_key, micros_to_cost, step_status_label, validate_retry_approach, Engine,
    EngineError, NewMasterDecision, DEFAULT_MAX_STEP_RETRIES, FAILURE_EXPERIENCE_LIMIT,
};
use sa_protocol::{
    Bot, BotId, Experience, ExperienceId, FailureCode, MasterActionKind, ModelTier, Node,
    NodeState, NodeVerdict, RetryChangeKind, RoomId, SituationBrief, SituationBudget,
    SituationNode, SituationStep, StepStatus, TaskId, TaskState,
};
use sa_tools::{Tool, ToolCtx, ToolError, ToolResult};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// 01 第 1.3 节硬约束：相关经验注入上限（token）。
pub const EXPERIENCE_TOKEN_LIMIT: usize = 800;

/// 局面上展示的最近节点条数上限。
const MAX_SITUATION_NODES: usize = 5;

/// 主控给房间里主控 Bot 注入的动作规约说明（01 第 1.3 节）。
pub const MASTER_ACTIONS_GUIDE: &str = "\n\n【主控一轮动作规约】\n\
你每次被叫醒只看当前局面，从以下七个动作中选最合适的一个执行：\n\
1. 回答：能直接答清的问题直接回答。\n\
2. 规划：新任务或原计划已不适用时，调用 `plan_update` 写入/更新结构化步骤表。\n\
3. 派活：计划有就绪步骤时，用 `create_task` / `send_to_bot` / `ask_bot` 派给合适成员。\n\
4. 重试：节点失败且该步重试未满 2 次时，必须换做法（换 Bot、换模型档位或换策略），严禁原样重来。\n\
5. 问你：缺关键信息、要做不可逆操作或两个方案拿不准时，调用 `ask_user` 发出提问卡请用户定夺。\n\
6. 交付：所有步骤完成且客观验收通过后，调用 `deliver` 生成结构化结果卡并让任务进入交付验收。\n\
7. 放弃：同一步连续失败 3 次且无新做法，或预算用完时，给出说明卡写清做到哪、卡在哪、建议怎么办。";

/// 一次待执行的换做法重试方案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryPlan {
    pub kind: RetryChangeKind,
    pub bot_id: BotId,
    pub bot_name: String,
    pub model_tier: ModelTier,
    pub strategy: String,
    pub approach_key: String,
    pub what_changed: String,
    pub reason: String,
}

/// 节点失败后主控动作决策结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlannedMasterAction {
    /// 换做法重试（`Retry`）。
    Retry(RetryPlan),
    /// 放弃并输出说明卡（`GiveUp`）。
    GiveUp {
        reason: String,
        note: String,
        card_markdown: String,
    },
    /// 不自动触发重试（例如用户手动点停或用户打回等待人类指示）。
    Hold { reason: String },
}

/// 保守估算文本占用的 token 数：CJK 字符按 1 token 计，非空白 ASCII 字符每 3.5 个按 1 token 计。
pub fn estimate_tokens(text: &str) -> usize {
    let mut cjk = 0usize;
    let mut other = 0usize;
    for ch in text.chars() {
        if ch.is_whitespace() {
            continue;
        }
        if is_cjk(ch) {
            cjk += 1;
        } else {
            other += 1;
        }
    }
    let other_tokens = other.saturating_mul(2).div_ceil(7);
    cjk + other_tokens
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3000..=0x303F | 0xFF00..=0xFFEF
    )
}

/// 按 token 上限裁剪相关经验条目，保证总估算 token 绝不超过 `limit`（默认 800）。
pub fn cap_experiences(entries: &[String], limit: usize) -> (Vec<String>, usize) {
    if limit == 0 {
        return (vec![], 0);
    }
    let mut out = vec![];
    let mut used = 0usize;
    for raw in entries {
        let entry = raw.trim();
        if entry.is_empty() {
            continue;
        }
        let tokens = estimate_tokens(entry);
        if used + tokens <= limit {
            out.push(entry.to_string());
            used += tokens;
        } else if out.is_empty() {
            // 第一条本身超过上限时按字符截断到上限以内。
            let clipped = truncate_to_tokens(entry, limit);
            if !clipped.is_empty() {
                used = estimate_tokens(&clipped);
                out.push(clipped);
            }
            break;
        } else {
            break;
        }
    }
    (out, used)
}

fn truncate_to_tokens(text: &str, limit: usize) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        out.push(ch);
        if estimate_tokens(&out) > limit {
            out.pop();
            break;
        }
    }
    out.trim_end().to_string()
}

/// 构造固定格式的「局面」（01 第 1.3 节）：不把历史聊天全文塞给主控。
pub fn build_situation_brief(
    engine: &Engine,
    task_limit_usd: f64,
    task_id: &TaskId,
    extra_experiences: &[String],
) -> Result<SituationBrief, EngineError> {
    let task = engine.get_task(task_id)?;
    let plan = engine.latest_plan(task_id)?;
    let nodes = engine.list_task_nodes(task_id)?;
    let decisions = engine.list_master_decisions(task_id)?;
    let spend = engine
        .task_spend(task_id)
        .unwrap_or(sa_engine::TaskSpend { total: 0, floor: 0 });
    let spent = micros_to_cost(spend.total);
    let spent_since_resumed = micros_to_cost(spend.since_resumed());
    let remaining = if task_limit_usd > 0.0 {
        (task_limit_usd - spent_since_resumed).max(0.0)
    } else {
        f64::INFINITY
    };

    let steps: Vec<SituationStep> = plan
        .as_ref()
        .map(|p| {
            p.steps
                .iter()
                .map(|s| SituationStep {
                    id: s.id.clone(),
                    goal: s.goal.clone(),
                    status: s.status,
                    effect: s.effect,
                    check: s.check.clone(),
                    fallback: s.fallback.clone(),
                    outcome: s.outcome.clone(),
                })
                .collect()
        })
        .unwrap_or_default();

    let recent_nodes: Vec<SituationNode> = nodes
        .iter()
        .rev()
        .take(MAX_SITUATION_NODES)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|n| SituationNode {
            id: n.id,
            step_id: n.step_id,
            bot_id: n.bot_id,
            state: n.state,
            verdict: n.verdict,
            verdict_note: n.verdict_note,
            signatures: n.signatures,
            retry_of: n.retry_of,
            cost: n.cost,
        })
        .collect();

    let tried_approaches: Vec<String> = decisions
        .iter()
        .filter(|d| !d.approach_note.is_empty())
        .map(|d| d.approach_note.clone())
        .collect();

    // 汇总与当前局面相关的经验候选：步骤 fallback + 失败签名针对性建议 + 外部经验条目，再严格裁剪到 ≤ 800 token。
    let mut raw_experiences: Vec<String> = vec![];
    if let Some(estimate) = plan.as_ref().and_then(|p| p.estimate.as_ref()) {
        for e in estimate
            .steps
            .iter()
            .filter(|e| estimate.weak.contains(&e.step_id))
        {
            raw_experiences.push(format!(
                "步骤 {} 这类活历史成功率约 {:.0}%（{} 次）：派活前先告诉用户，建议换更强的模型或拆小",
                e.step_id,
                e.success * 100.0,
                e.samples
            ));
        }
    }
    if let Some(p) = &plan {
        for s in &p.steps {
            if !s.fallback.trim().is_empty() && s.status != StepStatus::Done {
                raw_experiences.push(format!("步骤 {} 预设兜底方案：{}", s.id, s.fallback.trim()));
            }
        }
    }
    if let Some(last_node) = recent_nodes.last() {
        for sig in &last_node.signatures {
            if let Some(hint) = strategy_for_failure_code(sig.code) {
                raw_experiences.push(format!("针对 {}：{}", sig.code.as_str(), hint));
            }
        }
    }
    raw_experiences.extend(extra_experiences.iter().cloned());
    let (experiences, experience_tokens) =
        cap_experiences(&raw_experiences, EXPERIENCE_TOKEN_LIMIT);

    Ok(SituationBrief {
        task_id: task.id,
        task_title: task.title,
        task_scope: task.scope,
        task_acceptance: task.acceptance,
        task_state: task.state,
        steps,
        recent_nodes,
        tried_approaches,
        budget: SituationBudget {
            task_spent: spent,
            task_limit: task_limit_usd,
            remaining: if remaining.is_finite() {
                remaining
            } else {
                -1.0
            },
        },
        experiences,
        experience_tokens,
    })
}

/// 将固定格式「局面」渲染为紧凑可读文本，直接注入主控输入或重跑提示中。
pub fn format_situation_brief(brief: &SituationBrief) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "【局面】任务「{}」（{}）\n- 目标：{}\n",
        brief.task_title,
        brief.task_state.as_str(),
        brief.task_scope.trim()
    ));
    if !brief.task_acceptance.trim().is_empty() {
        out.push_str(&format!("- 验收：{}\n", brief.task_acceptance.trim()));
    }
    if brief.budget.task_limit > 0.0 {
        out.push_str(&format!(
            "- 剩余预算：已花 ${:.4} / 上限 ${:.4}（余 ${:.4}）\n",
            brief.budget.task_spent,
            brief.budget.task_limit,
            brief.budget.remaining.max(0.0)
        ));
    } else {
        out.push_str(&format!(
            "- 剩余预算：已花 ${:.4}（未设单任务上限）\n",
            brief.budget.task_spent
        ));
    }
    if !brief.steps.is_empty() {
        out.push_str("【计划与每步状态】\n");
        for s in &brief.steps {
            let outcome = if s.outcome.trim().is_empty() {
                String::new()
            } else {
                format!(" → {}", s.outcome.trim())
            };
            out.push_str(&format!(
                "- [{}] {}（{} / {}）{}\n",
                step_status_label(s.status),
                s.id,
                s.effect.as_str(),
                s.goal.trim(),
                outcome
            ));
        }
    }
    if !brief.recent_nodes.is_empty() {
        out.push_str("【最近回报与失败签名】\n");
        for n in &brief.recent_nodes {
            let verdict = n.verdict.map(|v| v.as_str()).unwrap_or(n.state.as_str());
            let sigs = if n.signatures.is_empty() {
                "无".to_string()
            } else {
                n.signatures
                    .iter()
                    .map(|s| format!("{}: {}", s.code.as_str(), s.detail))
                    .collect::<Vec<_>>()
                    .join("；")
            };
            out.push_str(&format!(
                "- 节点 {}（步骤 {}，结论 {}）：{}｜签名：{}\n",
                n.id,
                n.step_id.as_deref().unwrap_or("无"),
                verdict,
                n.verdict_note,
                sigs
            ));
        }
    }
    if !brief.experiences.is_empty() {
        out.push_str(&format!(
            "【相关经验（{} / {} token）】\n",
            brief.experience_tokens, EXPERIENCE_TOKEN_LIMIT
        ));
        for exp in &brief.experiences {
            out.push_str(&format!("- {exp}\n"));
        }
    }
    out.trim_end().to_string()
}

/// 为房间内主控 Bot 拼装当前活跃/阻塞任务的局面摘要（严格受 800 token 经验预算约束）。
pub fn room_situation_block(engine: &Engine, room_id: &RoomId, task_limit_usd: f64) -> String {
    let Ok(tasks) = engine.list_tasks(room_id) else {
        return String::new();
    };
    let active: Vec<_> = tasks
        .into_iter()
        .filter(|t| !t.state.is_terminal())
        .take(3)
        .collect();
    if active.is_empty() {
        return String::new();
    }
    let mut blocks = vec![];
    for task in active {
        if let Ok(brief) = build_situation_brief(engine, task_limit_usd, &task.id, &[]) {
            let mut text = format_situation_brief(&brief);
            if let Ok(Some(plan)) = engine.latest_plan(&task.id) {
                let ws = engine
                    .task_source(&task.id)
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                let limits = crate::scheduler::SchedulerLimits {
                    remaining_budget: (brief.budget.task_limit > 0.0)
                        .then_some(brief.budget.remaining.max(0.0)),
                    ..Default::default()
                };
                let (_, summary) =
                    crate::scheduler::evaluate_plan_schedule(&plan, room_id, &ws, &[], &limits);
                if !summary.runnable_step_ids.is_empty() || !summary.deferred_by_conflict.is_empty()
                {
                    text.push_str("\n【调度视图】");
                    if !summary.runnable_step_ids.is_empty() {
                        text.push_str(&format!(
                            "\n- 可立即并行派发：{}",
                            summary.runnable_step_ids.join(", ")
                        ));
                    }
                    for (sid, why) in &summary.deferred_by_conflict {
                        text.push_str(&format!("\n- 需串行等待：{sid}（{why}）"));
                    }
                }
            }
            blocks.push(text);
        }
    }
    if blocks.is_empty() {
        String::new()
    } else {
        format!("\n\n【当前房间任务局面】\n{}", blocks.join("\n\n"))
    }
}

/// 针对失败节点选择主控下一步动作（`Retry` / `GiveUp` / `Hold`）：
/// - 预算用完（`F-BUDGET` 或剩余预算 ≤ 0）直接 `GiveUp`；
/// - 用户主动停止/打回保持 `Hold`；
/// - 尝试次数已达 `1 + max_retries`（默认 3 次）直接 `GiveUp` 并生成说明卡；
/// - 否则在「步骤 fallback → 换 Bot → 换模型档位 → 针对性策略」中挑出第一个未尝试过的新做法，
///   并经 `validate_retry_approach` 强校验（绝不原样重来）。
#[allow(clippy::too_many_arguments)]
pub fn pick_next_action(
    brief: &SituationBrief,
    failed_node: &Node,
    current_tier: ModelTier,
    available_switch_tiers: &[ModelTier],
    room_bots: &[Bot],
    tried_keys: &[String],
    tried_notes: &[String],
    attempt_count: usize,
    max_retries: usize,
) -> PlannedMasterAction {
    // 1. 用户退回不自动重试；手动停止也不自动重试。
    if failed_node
        .signatures
        .iter()
        .any(|s| s.code == FailureCode::UserReject)
    {
        return PlannedMasterAction::Hold {
            reason: "用户退回的任务等待明确指示后再继续".into(),
        };
    }

    // 2. 预算用完：立刻放弃并给说明卡（01 第 1.3 节）。
    let budget_exhausted = failed_node
        .signatures
        .iter()
        .any(|s| s.code == FailureCode::Budget)
        || (brief.budget.task_limit > 0.0 && brief.budget.remaining <= 0.0);
    if budget_exhausted {
        let reason = "任务预算已用完，不再自动重试".to_string();
        let card = format_explanation_card(
            brief,
            failed_node,
            attempt_count,
            tried_notes,
            &reason,
            &[
                "提高该任务或每日预算上限后点击「继续」",
                "或者把当前改动拆分缩小范围再继续",
            ],
        );
        return PlannedMasterAction::GiveUp {
            reason: reason.clone(),
            note: reason,
            card_markdown: card,
        };
    }

    // 2b. 模型鉴权/密钥错误：换策略或同密钥重试无意义，直接放弃并提示检查密钥。
    if is_auth_failure(failed_node) {
        let reason = "模型服务鉴权或密钥错误，无法通过自动重试恢复".to_string();
        let card = format_explanation_card(
            brief,
            failed_node,
            attempt_count,
            tried_notes,
            &reason,
            &["请到设置页检查并更新模型服务 API 密钥，测试连通后再点击「继续」"],
        );
        return PlannedMasterAction::GiveUp {
            reason: reason.clone(),
            note: reason,
            card_markdown: card,
        };
    }

    // 3. 达到同一步最多尝试次数（1 次初始 + max_retries 次重试 = 3 次）：放弃并给说明卡。
    let max_attempts = max_retries.saturating_add(1);
    if attempt_count >= max_attempts {
        let reason = format!(
            "同一步已连续失败 {} 次（已换做法重试 {} 次），达到重试上限",
            attempt_count, max_retries
        );
        let card = format_explanation_card(
            brief,
            failed_node,
            attempt_count,
            tried_notes,
            &reason,
            &suggestions_for_node(failed_node),
        );
        return PlannedMasterAction::GiveUp {
            reason: reason.clone(),
            note: reason,
            card_markdown: card,
        };
    }

    // 4. 构造候选「换做法」列表（步骤 fallback → 换 Bot → 换模型档位 → 失败签名对应策略 → 兜底保守策略）。
    let current_bot = room_bots.iter().find(|b| b.id == failed_node.bot_id);
    let current_bot_name = current_bot
        .map(|b| b.name.clone())
        .unwrap_or_else(|| failed_node.bot_id.to_string());
    let step_fallback = failed_node
        .step_id
        .as_deref()
        .and_then(|sid| brief.steps.iter().find(|s| s.id == sid))
        .map(|s| s.fallback.trim().to_string())
        .filter(|s| !s.is_empty());

    let mut candidates: Vec<RetryPlan> = vec![];

    // 4a. 步骤显式声明的 fallback 策略
    if let Some(fb) = step_fallback {
        let key = canonical_approach_key(&failed_node.bot_id, current_tier, &fb);
        candidates.push(RetryPlan {
            kind: RetryChangeKind::SwitchStrategy,
            bot_id: failed_node.bot_id.clone(),
            bot_name: current_bot_name.clone(),
            model_tier: current_tier,
            strategy: fb.clone(),
            approach_key: key,
            what_changed: format!("换策略（步骤兜底）：{fb}"),
            reason: format!("按步骤预设兜底策略换做法重试：{fb}"),
        });
    }

    // 4b. 换同房间里其他已启用的 Bot
    for other in room_bots {
        if other.enabled && other.id != failed_node.bot_id {
            let key = canonical_approach_key(&other.id, other.tier, "");
            candidates.push(RetryPlan {
                kind: RetryChangeKind::SwitchBot,
                bot_id: other.id.clone(),
                bot_name: other.name.clone(),
                model_tier: other.tier,
                strategy: String::new(),
                approach_key: key,
                what_changed: format!(
                    "换 Bot：由「{}」改为「{}」执行",
                    current_bot_name, other.name
                ),
                reason: format!(
                    "原负责人「{}」执行失败，改派房间成员「{}」尝试",
                    current_bot_name, other.name
                ),
            });
        }
    }

    // 4c. 换模型档位（仅对支持切换且能解析出不同模型配置的内置 Bot 生成候选；外部 CLI harness 忽略档位故不生成）
    for &tier in available_switch_tiers {
        if tier != current_tier {
            let key = canonical_approach_key(&failed_node.bot_id, tier, "");
            candidates.push(RetryPlan {
                kind: RetryChangeKind::SwitchModel,
                bot_id: failed_node.bot_id.clone(),
                bot_name: current_bot_name.clone(),
                model_tier: tier,
                strategy: String::new(),
                approach_key: key,
                what_changed: format!(
                    "换模型档位：从 {} 切换为 {}",
                    tier_label(current_tier),
                    tier_label(tier)
                ),
                reason: format!(
                    "当前模型档位（{}）执行失败，切换至 {} 重试",
                    tier_label(current_tier),
                    tier_label(tier)
                ),
            });
        }
    }

    // 4d. 失败签名针对性策略
    let primary_code = failed_node
        .signatures
        .first()
        .map(|s| s.code)
        .unwrap_or(FailureCode::Other);
    if let Some(hint) = strategy_for_failure_code(primary_code) {
        let key = canonical_approach_key(&failed_node.bot_id, current_tier, hint);
        candidates.push(RetryPlan {
            kind: RetryChangeKind::SwitchStrategy,
            bot_id: failed_node.bot_id.clone(),
            bot_name: current_bot_name.clone(),
            model_tier: current_tier,
            strategy: hint.to_string(),
            approach_key: key,
            what_changed: format!("换策略（{}）：{hint}", primary_code.as_str()),
            reason: format!("命中失败签名 {}，切换针对性策略重试", primary_code.as_str()),
        });
    }

    // 4e. 二级保守最小改动策略（用于单 Bot 单档位环境也能有第二条不重复策略）
    let conservative = "停止沿用上次实现思路，先复现并拆解最小可验证改动，逐项通过验收条件后再汇报";
    let key = canonical_approach_key(&failed_node.bot_id, current_tier, conservative);
    candidates.push(RetryPlan {
        kind: RetryChangeKind::SwitchStrategy,
        bot_id: failed_node.bot_id.clone(),
        bot_name: current_bot_name,
        model_tier: current_tier,
        strategy: conservative.to_string(),
        approach_key: key,
        what_changed: format!("换策略（保守拆解）：{conservative}"),
        reason: "上一做法仍未通过，改用最小可验证改动策略重试".into(),
    });

    // 5. 逐一通过领域层硬校验，挑出第一个不重复且未超上限的新做法。
    for cand in candidates {
        if validate_retry_approach(tried_keys, &cand.approach_key, max_retries).is_ok() {
            return PlannedMasterAction::Retry(cand);
        }
    }

    let reason = "没有剩余未尝试的新做法，停止重试并交由你决策".to_string();
    let card = format_explanation_card(
        brief,
        failed_node,
        attempt_count,
        tried_notes,
        &reason,
        &suggestions_for_node(failed_node),
    );
    PlannedMasterAction::GiveUp {
        reason: reason.clone(),
        note: reason,
        card_markdown: card,
    }
}

/// 生成 01 第 1.3 节固定三段式「说明卡」：做到哪、卡在哪、建议怎么办。
pub fn format_explanation_card(
    brief: &SituationBrief,
    failed_node: &Node,
    attempt_count: usize,
    tried_notes: &[String],
    reason: &str,
    suggestions: &[&str],
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "【说明卡】任务「{}」暂时无法自动完成，已停止重试\n\n",
        brief.task_title
    ));

    // 1. 做到哪
    out.push_str("### 做到哪\n");
    let done_steps: Vec<&SituationStep> = brief
        .steps
        .iter()
        .filter(|s| s.status == StepStatus::Done)
        .collect();
    if brief.steps.is_empty() {
        out.push_str(&format!(
            "- 当前无多步计划，任务停在「{}」。\n",
            brief.task_state.as_str()
        ));
    } else if done_steps.is_empty() {
        out.push_str(&format!(
            "- 计划共 {} 步，目前尚未有步骤通过验收。\n",
            brief.steps.len()
        ));
    } else {
        out.push_str(&format!(
            "- 已完成 {}/{} 步：\n",
            done_steps.len(),
            brief.steps.len()
        ));
        for s in done_steps {
            let suffix = if s.outcome.trim().is_empty() {
                String::new()
            } else {
                format!("（{}）", s.outcome.trim())
            };
            out.push_str(&format!("  - {}：{}{suffix}\n", s.id, s.goal.trim()));
        }
    }

    // 2. 卡在哪
    out.push_str("\n### 卡在哪\n");
    out.push_str(&format!(
        "- 原因：{reason}\n- 卡住步骤：{}\n- 已尝试次数：{} 次（含 {} 次换做法重试）\n",
        failed_node.step_id.as_deref().unwrap_or("主步骤"),
        attempt_count,
        attempt_count.saturating_sub(1)
    ));
    if !failed_node.signatures.is_empty() {
        let sig_text = failed_node
            .signatures
            .iter()
            .map(|s| format!("`{}` {}", s.code.as_str(), s.detail))
            .collect::<Vec<_>>()
            .join("；");
        out.push_str(&format!("- 失败签名：{sig_text}\n"));
    } else if !failed_node.verdict_note.trim().is_empty() {
        out.push_str(&format!(
            "- 观察器结论：{}\n",
            failed_node.verdict_note.trim()
        ));
    }
    if !tried_notes.is_empty() {
        out.push_str("- 已尝试过的做法：\n");
        for (i, note) in tried_notes.iter().enumerate() {
            out.push_str(&format!("  {}. {}\n", i + 1, note));
        }
    }

    // 3. 建议怎么办
    out.push_str("\n### 建议怎么办\n");
    if suggestions.is_empty() {
        out.push_str(
            "- 请查看最近一次运行的工具输出与失败签名，补充信息或调整要求后点击「继续」。\n",
        );
    } else {
        for s in suggestions {
            out.push_str(&format!("- {s}\n"));
        }
    }
    out.trim_end().to_string()
}

fn strategy_for_failure_code(code: FailureCode) -> Option<&'static str> {
    match code {
        FailureCode::Test => {
            Some("先单独运行失败测试用例并阅读完整断言差异，定位根因后再做最小修复")
        }
        FailureCode::Build => Some("先运行编译/类型检查逐条修复首个根源错误，避免连带修改无关文件"),
        FailureCode::Timeout => Some("缩小单次验证命令范围并定位慢步骤，避免在全量阻塞命令上超时"),
        FailureCode::Loop => Some("停止重复相同工具调用，改用不同的检索或验证手段获取新证据"),
        FailureCode::NoProgress => Some("梳理已有信息直接动手修改并验证，不要继续反复只读浏览"),
        FailureCode::Scope => Some("将改动严格收敛到当前步骤声明的 touches 路径，撤销范围外修改"),
        FailureCode::BadPath => Some("先列出目录结构确认真实文件路径与符号名，再执行读写操作"),
        FailureCode::Perm => Some("改用无需高危权限的替代方案，或先向用户说明需要批准的操作"),
        FailureCode::Tool => Some("避开报错的工具调用方式，改用基础文件/命令行工具完成等价步骤"),
        FailureCode::Model => Some("精简单次上下文并分小步输出，避免模型接口报错或格式截断"),
        FailureCode::Context => Some("先整理阶段摘要并分步提交，只读取与当前步骤直接相关的文件"),
        FailureCode::Other => Some("重新核对步骤目标与验收条件，换一种实现路径并先自测验收命令"),
        FailureCode::Budget | FailureCode::UserReject => None,
    }
}

fn suggestions_for_node(node: &Node) -> Vec<&'static str> {
    let mut out = vec![];
    for sig in &node.signatures {
        let hint = match sig.code {
            FailureCode::Test => {
                "检查测试断言或验收条件是否需要更新，或在任务里补充期望行为后点击「继续」"
            }
            FailureCode::Build => "检查依赖版本或类型接口变动，补充上下文后换更强模型继续",
            FailureCode::Timeout => "缩短验收命令耗时或调大步骤时间预算后再重试",
            FailureCode::Scope => "确认是否需要扩大计划步骤的 touches 范围，或让 Bot 仅改限定目录",
            FailureCode::Perm => "批准对应命令权限，或在房间设置里调整权限模式后点击「继续」",
            FailureCode::Budget => "提高该任务或每日预算上限后点击「继续」",
            FailureCode::Context => "把当前任务拆成更小的子步骤后继续执行",
            _ => "查看运行详情与失败签名，补充关键信息或调整计划后点击「继续」",
        };
        if !out.contains(&hint) {
            out.push(hint);
        }
    }
    if out.is_empty() {
        out.push("查看节点失败结论并补充关键背景或人工介入修复后，再点击「继续」");
    }
    out
}

fn is_auth_failure(node: &Node) -> bool {
    // 仅识别由模型服务或执行 harness 终端错误生成的 `FailureCode::Model` 凭证签名；
    // 验收命令或工具输出里的 `401 Unauthorized: permission denied` 归类为 Perm/Test/Tool，绝不误判为模型密钥错误。
    node.signatures.iter().any(|s| {
        s.code == FailureCode::Model && crate::observer::is_model_credential_error(&s.detail)
    })
}

/// 计算当前 Bot 可真实切换且解析到不同底层模型配置的候选档位列表：
/// - 外部 CLI harness（Codex / ClaudeCode 等）不消费 `ModelTier`，直接返回空；
/// - 内置 Bot 仅保留可成功解析且 `model` 名称不同于当前模型与先前候选的档位。
fn compute_distinct_switch_tiers(
    models: &dyn crate::ModelRouter,
    bot: Option<&Bot>,
    current_tier: ModelTier,
) -> Vec<ModelTier> {
    if bot.is_some_and(|b| b.harness != sa_protocol::Harness::Builtin) {
        return vec![];
    }
    let current_model = models
        .resolve(current_tier)
        .ok()
        .map(|m| m.model)
        .unwrap_or_default();
    let mut seen_models: HashSet<String> = HashSet::new();
    if !current_model.is_empty() {
        seen_models.insert(current_model);
    }
    let mut out = vec![];
    for tier in [ModelTier::Strong, ModelTier::Mid, ModelTier::Cheap] {
        if tier == current_tier {
            continue;
        }
        if let Ok(resolved) = models.resolve(tier) {
            if !resolved.model.trim().is_empty() && seen_models.insert(resolved.model) {
                out.push(tier);
            }
        }
    }
    out
}

fn tier_label(tier: ModelTier) -> &'static str {
    match tier {
        ModelTier::Cheap => "轻量档（cheap）",
        ModelTier::Mid => "均衡档（mid）",
        ModelTier::Strong => "高强档（strong）",
    }
}

/// 节点客观失败后的主控自动决策入口（由 `work.rs` 在原子提交运行与节点后调用）：
/// - 最多自动重试 `DEFAULT_MAX_STEP_RETRIES`（2）次，每次强制换做法；
/// - 达到 3 次尝试或预算用完时，自动发出结构化「说明卡」并停止重试。
pub(crate) async fn handle_failed_task_node(
    shared: &Arc<Shared>,
    task_id: &TaskId,
    failed_node: &Node,
    used_tier: ModelTier,
) {
    if !shared
        .master_auto_retry
        .load(std::sync::atomic::Ordering::Relaxed)
        || shared.shutdown.is_cancelled()
    {
        return;
    }

    let (engine, models, tid, node) = (
        shared.engine.clone(),
        shared.models.clone(),
        task_id.clone(),
        failed_node.clone(),
    );
    let task_limit = shared.settings.budget.task_limit;
    let outcome = db(move || {
        let task = engine.get_task(&tid)?;
        // 仅处理仍处于 Blocked 的任务（若已被人取消、验收或恢复则不干预）。
        if task.state != TaskState::Blocked {
            return Ok(None);
        }
        let room = engine.get_room(&task.room_id)?;
        let all_bots = engine.list_bots()?;
        let room_bots: Vec<Bot> = room
            .member_bot_ids
            .iter()
            .filter_map(|id| all_bots.iter().find(|b| &b.id == id && b.enabled).cloned())
            .collect();
        let master_bot_id = room_bots
            .iter()
            .find(|b| b.is_master)
            .or_else(|| {
                room.host_bot_id
                    .as_ref()
                    .and_then(|hid| room_bots.iter().find(|b| &b.id == hid))
            })
            .or_else(|| room_bots.first())
            .map(|b| b.id.clone())
            .unwrap_or_else(|| node.bot_id.clone());

        // 每个失败签名都查；精确签名命中的排在同代码的前面，同一档里按成绩排。
        let mut experiences: Vec<Experience> = vec![];
        for sig in &node.signatures {
            match engine.experiences_for_failure(sig.code, &sig.detail_hash, FAILURE_EXPERIENCE_LIMIT)
            {
                Ok(found) => {
                    for e in found {
                        if !experiences.iter().any(|x| x.id == e.id) {
                            experiences.push(e);
                        }
                    }
                }
                Err(error) => tracing::warn!(task = %tid, "查经验失败：{error}"),
            }
        }
        experiences.sort_by(|a, b| {
            a.detail_hash
                .is_none()
                .cmp(&b.detail_hash.is_none())
                .then(b.score.total_cmp(&a.score))
        });
        experiences.truncate(FAILURE_EXPERIENCE_LIMIT as usize);
        let lessons: Vec<String> = experiences
            .iter()
            .map(|e| format!("经验库（成绩 {:.2}）：{}", e.score, e.body))
            .collect();
        let brief = build_situation_brief(&engine, task_limit, &tid, &lessons)?;
        let situation_json = serde_json::to_string(&brief).unwrap_or_else(|_| "{}".into());
        let all_nodes = engine.list_task_nodes(&tid)?;
        let decisions = engine.list_master_decisions(&tid)?;

        // 只统计「最近一次 GiveUp / 成功节点之后」的当前失败波次（按有序列表位置切片，避免同毫秒时间戳误排）。
        let last_give_up_idx = decisions
            .iter()
            .rposition(|d| d.action == MasterActionKind::GiveUp);
        let last_give_up_node = last_give_up_idx.and_then(|i| decisions[i].node_id.clone());
        let wave_decisions = match last_give_up_idx {
            Some(i) => &decisions[i + 1..],
            None => &decisions[..],
        };
        let last_success_idx = all_nodes
            .iter()
            .rposition(|n| n.verdict == Some(NodeVerdict::Success));
        let last_give_up_node_idx = last_give_up_node
            .as_ref()
            .and_then(|nid| all_nodes.iter().rposition(|n| &n.id == nid));
        let wave_node_start = match (last_success_idx, last_give_up_node_idx) {
            (Some(a), Some(b)) => a.max(b) + 1,
            (Some(a), None) => a + 1,
            (None, Some(b)) => b + 1,
            (None, None) => 0,
        };
        let wave_nodes = &all_nodes[wave_node_start.min(all_nodes.len())..];
        let wave_node_ids: HashSet<_> = wave_nodes.iter().map(|n| n.id.clone()).collect();

        // 沿 retry_of 链仅统计「当前失败步骤」的尝试次数，遇到不同命名步骤立即截断；
        // 若首轮运行时尚未建立计划（step_id == None）且它正是当前步骤重试链的直接前驱根，则显式归入本步骤。
        let by_id: HashMap<_, _> = wave_nodes.iter().map(|n| (n.id.clone(), n)).collect();
        let target_step = node.step_id.as_deref();
        let mut chain_len = 0usize;
        let mut pre_plan_root_id: Option<sa_protocol::NodeId> = None;
        let mut cursor = Some(&node);
        let mut visited: HashSet<_> = HashSet::new();
        while let Some(cur) = cursor {
            if !visited.insert(cur.id.clone()) || !wave_node_ids.contains(&cur.id) {
                break;
            }
            let cur_step = cur.step_id.as_deref();
            if cur_step == target_step {
                chain_len += 1;
            } else if target_step.is_some() && cur_step.is_none() {
                pre_plan_root_id = Some(cur.id.clone());
                chain_len += 1;
                break;
            } else {
                // 遇到不同命名步骤（如前序步骤 s1），绝不消耗当前步骤（如 s2）的重试名额。
                break;
            }
            cursor = cur
                .retry_of
                .as_ref()
                .and_then(|rid| by_id.get(rid).copied());
        }

        let matches_target_step =
            |step_opt: Option<&str>, nid_opt: Option<&sa_protocol::NodeId>| {
                if step_opt == target_step {
                    return true;
                }
                target_step.is_some()
                    && step_opt.is_none()
                    && pre_plan_root_id.is_some()
                    && nid_opt == pre_plan_root_id.as_ref()
            };

        // 收集当前失败步骤已试过的做法（严格按本步骤隔离）。
        let mut tried_keys: Vec<String> = vec![];
        let mut tried_notes: Vec<String> = vec![];
        let mut seen_keys: HashSet<String> = HashSet::new();
        for d in wave_decisions.iter().filter(|d| {
            matches!(
                d.action,
                MasterActionKind::Dispatch | MasterActionKind::Retry
            ) && !d.approach_key.is_empty()
                && d.node_id
                    .as_ref()
                    .is_none_or(|nid| wave_node_ids.contains(nid))
                && matches_target_step(d.step_id.as_deref(), d.node_id.as_ref())
        }) {
            if seen_keys.insert(d.approach_key.clone()) {
                tried_keys.push(d.approach_key.clone());
                if !d.approach_note.is_empty() {
                    tried_notes.push(d.approach_note.clone());
                }
            }
        }

        // 若本轮（通常是第 1 次初始尝试）的做法还未记入决策表，补记一条初始尝试，确保后续重试不能原样重来。
        let fallback_initial_key = canonical_approach_key(&node.bot_id, used_tier, "");
        if tried_keys.is_empty() {
            let bot_name = room_bots
                .iter()
                .find(|b| b.id == node.bot_id)
                .map(|b| b.name.as_str())
                .unwrap_or(node.bot_id.as_str());
            let initial_note = format!("初始尝试：{bot_name}（{}）", tier_label(used_tier));
            let _ = engine.record_master_decision(NewMasterDecision {
                room_id: task.room_id.clone(),
                task_id: Some(tid.clone()),
                step_id: node.step_id.clone(),
                node_id: Some(node.id.clone()),
                action: MasterActionKind::Dispatch,
                reason: "记录首次尝试做法，用于后续重试去重".into(),
                approach_kind: RetryChangeKind::Initial,
                approach_key: fallback_initial_key.clone(),
                approach_note: initial_note.clone(),
                model_tier: Some(used_tier),
                situation_json: situation_json.clone(),
            });
            seen_keys.insert(fallback_initial_key.clone());
            tried_keys.push(fallback_initial_key);
            tried_notes.push(initial_note);
        }

        let wave_failed_nodes = wave_nodes
            .iter()
            .filter(|n| {
                n.state.is_finished()
                    && (n.verdict == Some(NodeVerdict::Failure)
                        || matches!(n.state, NodeState::Failed | NodeState::TimedOut))
                    && matches_target_step(n.step_id.as_deref(), Some(&n.id))
            })
            .count();
        let attempt_count = chain_len.max(wave_failed_nodes).max(tried_keys.len());

        let failed_step = node.step_id.as_deref().and_then(|id| {
            engine
                .latest_plan(&tid)
                .ok()
                .flatten()?
                .steps
                .into_iter()
                .find(|s| s.id == id)
        });
        let route = rank_by_profile(
            &engine,
            &room_bots,
            failed_step.as_ref(),
            &node,
            &tried_keys,
        );
        let room_bots = route.bots;

        let current_bot = room_bots.iter().find(|b| b.id == node.bot_id);
        let available_switch_tiers =
            compute_distinct_switch_tiers(models.as_ref(), current_bot, used_tier);

        // 经验编号不算做法的一部分：同一句做法换个经验编号，或和步骤兜底同一句，都不算换了做法。
        let tried_approaches: Vec<String> = tried_keys
            .iter()
            .map(|k| approach_base(k).to_string())
            .collect();
        let planned = pick_next_action(
            &brief,
            &node,
            used_tier,
            &available_switch_tiers,
            &room_bots,
            &tried_approaches,
            &tried_notes,
            attempt_count,
            DEFAULT_MAX_STEP_RETRIES,
        );
        let current_bot_name = current_bot
            .map(|b| b.name.clone())
            .unwrap_or_else(|| node.bot_id.to_string());
        let planned = prefer_experience(
            planned,
            &experiences,
            &node,
            &current_bot_name,
            used_tier,
            &tried_keys,
            DEFAULT_MAX_STEP_RETRIES,
        );

        match planned {
            PlannedMasterAction::Retry(plan) => {
                let short_note = format!(
                    "主控换做法重试（第 {}/{} 次）：{}",
                    attempt_count, DEFAULT_MAX_STEP_RETRIES, plan.what_changed
                );
                let retry_input = format!(
                    "【主控换做法重试（第 {}/{} 次重试）】\n- 本次调整：{}\n- 原因：{}\n\n{}",
                    attempt_count,
                    DEFAULT_MAX_STEP_RETRIES,
                    plan.what_changed,
                    plan.reason,
                    format_situation_brief(&brief)
                );
                let new_owner = if plan.bot_id != node.bot_id {
                    Some(&plan.bot_id)
                } else {
                    None
                };
                if !route.candidates.is_empty() {
                    engine.append_task_trace(
                        &tid,
                        "route",
                        json!({
                            "step": node.step_id,
                            "chosen": plan.bot_id,
                            "change": plan.kind,
                            "explored": route.explored,
                            "candidates": route.candidates,
                        }),
                    );
                }
                if let Some(id) = experience_in_key(&plan.approach_key) {
                    engine.append_task_trace(
                        &tid,
                        "experience",
                        json!({ "step": node.step_id, "node": node.id, "id": id, "used": plan.strategy }),
                    );
                }
                // 原子提交：标记旧节点 Reported + 记录 Retry 决策 + 任务回到 Open（绝不重置 spend_floor，且不受 8000 字长简介阻塞）。
                engine.queue_auto_retry(
                    &tid,
                    &short_note,
                    &retry_input,
                    new_owner,
                    Some(&node.id),
                    NewMasterDecision {
                        room_id: task.room_id.clone(),
                        task_id: Some(tid.clone()),
                        step_id: node.step_id.clone(),
                        node_id: Some(node.id.clone()),
                        action: MasterActionKind::Retry,
                        reason: plan.reason.clone(),
                        approach_kind: plan.kind,
                        approach_key: plan.approach_key.clone(),
                        approach_note: plan.what_changed.clone(),
                        model_tier: Some(plan.model_tier),
                        situation_json,
                    },
                )?;
                Ok(Some(true))
            }
            PlannedMasterAction::GiveUp {
                reason,
                note,
                card_markdown,
            } => {
                let _ = engine.mark_node_reported(&node.id);
                engine.record_master_decision(NewMasterDecision {
                    room_id: task.room_id.clone(),
                    task_id: Some(tid.clone()),
                    step_id: node.step_id.clone(),
                    node_id: Some(node.id.clone()),
                    action: MasterActionKind::GiveUp,
                    reason,
                    approach_kind: RetryChangeKind::Initial,
                    approach_key: String::new(),
                    approach_note: "停止重试并输出说明卡".into(),
                    model_tier: None,
                    situation_json,
                })?;
                engine.post_explanation_card(
                    &task.room_id,
                    &master_bot_id,
                    Some(&tid),
                    &card_markdown,
                    &note,
                )?;
                Ok(Some(false))
            }
            PlannedMasterAction::Hold { .. } => Ok(Some(false)),
        }
    })
    .await;

    match outcome {
        Ok(Some(true)) => {
            work::kick(shared);
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(task = %task_id, "主控失败处理未完成：{error}");
        }
    }
}

/// 做法来自经验库时，做法标识末尾带上经验编号，重试节点跑完后按它给经验记成绩。
const EXPERIENCE_KEY_TAG: &str = "|exp=";

fn experience_plan(exp: &Experience, node: &Node, bot_name: &str, tier: ModelTier) -> RetryPlan {
    RetryPlan {
        kind: RetryChangeKind::SwitchStrategy,
        bot_id: node.bot_id.clone(),
        bot_name: bot_name.to_string(),
        model_tier: tier,
        strategy: exp.body.clone(),
        approach_key: format!(
            "{}{EXPERIENCE_KEY_TAG}{}",
            canonical_approach_key(&node.bot_id, tier, &exp.body),
            exp.id
        ),
        what_changed: format!("按经验换做法：{}", exp.body),
        reason: format!(
            "经验库里有针对这个失败的做法（用过 {} 次，成了 {} 次）",
            exp.uses, exp.wins
        ),
    }
}

/// 失败签名查到的经验排在默认换法前面（03 第 2 节）；放弃、等你的决定不变。
pub fn prefer_experience(
    planned: PlannedMasterAction,
    experiences: &[Experience],
    failed_node: &Node,
    bot_name: &str,
    current_tier: ModelTier,
    tried_keys: &[String],
    max_retries: usize,
) -> PlannedMasterAction {
    if !matches!(planned, PlannedMasterAction::Retry(_)) {
        return planned;
    }
    let tried: Vec<String> = tried_keys
        .iter()
        .map(|k| approach_base(k).to_string())
        .collect();
    experiences
        .iter()
        .map(|e| experience_plan(e, failed_node, bot_name, current_tier))
        .find(|p| {
            validate_retry_approach(&tried, approach_base(&p.approach_key), max_retries).is_ok()
        })
        .map(PlannedMasterAction::Retry)
        .unwrap_or(planned)
}

/// 去掉经验编号后的做法标识。
fn approach_base(key: &str) -> &str {
    key.split_once(EXPERIENCE_KEY_TAG)
        .map_or(key, |(base, _)| base)
}

/// 做法标识里带的经验编号。
pub fn experience_in_key(key: &str) -> Option<ExperienceId> {
    key.rsplit_once(EXPERIENCE_KEY_TAG)
        .map(|(_, id)| ExperienceId::from(id.to_string()))
}

/// 重试节点跑完后，给它用的那条经验记一次成绩：用了几次、成了几次。
pub(crate) async fn score_experience(shared: &Arc<Shared>, node_id: sa_protocol::NodeId) {
    if !shared.learning.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let engine = shared.engine.clone();
    let result = db(move || {
        let node = engine.get_node(&node_id)?;
        let Some(task_id) = node.task_id.as_ref() else {
            return Ok(());
        };
        let won = match node.verdict {
            Some(NodeVerdict::Success) => true,
            Some(NodeVerdict::Failure) => false,
            _ => return Ok(()),
        };
        // 和 work.rs 找重试档位一样：从这个节点前面最近一个结束的节点往回找，跳过被打断的续跑，
        // 停在触发这次重试的失败节点上。`retry_of` 在计划往前走时可能指向别的步骤，不能直接用。
        let nodes = engine.list_task_nodes(task_id)?;
        let before = nodes
            .iter()
            .position(|n| n.id == node.id)
            .map_or(&nodes[..], |i| &nodes[..i]);
        let mut cursor = before.iter().rev().find(|n| n.state.is_finished());
        let mut failed = None;
        for _ in 0..8 {
            let Some(cur) = cursor else { break };
            if cur.verdict == Some(NodeVerdict::Failure)
                || matches!(cur.state, NodeState::Failed | NodeState::TimedOut)
            {
                failed = Some(cur.id.clone());
                break;
            }
            if cur.state != NodeState::Interrupted {
                break;
            }
            cursor = cur
                .retry_of
                .as_ref()
                .and_then(|rid| before.iter().find(|n| &n.id == rid));
        }
        let Some(failed) = failed else {
            return Ok(());
        };
        let used = engine
            .list_master_decisions(task_id)?
            .into_iter()
            .rev()
            .find(|d| d.action == MasterActionKind::Retry && d.node_id.as_ref() == Some(&failed))
            .and_then(|d| experience_in_key(&d.approach_key));
        if let Some(id) = used {
            engine.record_experience_use(&id, won)?;
            engine.append_task_trace(
                task_id,
                "experience",
                json!({ "node": node.id, "id": id, "won": won }),
            );
        }
        Ok::<_, EngineError>(())
    })
    .await;
    if let Err(error) = result {
        tracing::warn!("经验成绩没记上：{error}");
    }
}

/// 每 10 次换 Bot 有 1 次故意不选画像分最高的，免得新 Bot 一直没有样本（01 第 3 节）。
const EXPLORE_EVERY: u64 = 10;
/// 画像分 = 预计成功率 − 每单位花费扣这么多分：成功率差不多时选便宜的。
const COST_WEIGHT: f64 = 0.05;

pub(crate) struct ProfileRoute {
    /// 按画像分从高到低排好的房间 Bot，换 Bot 时按这个顺序挑。
    pub bots: Vec<Bot>,
    pub candidates: Vec<Value>,
    pub explored: bool,
}

/// 用自我画像给可以接手的 Bot 排序。没有失败的步骤（还没建计划）时不排。
pub(crate) fn rank_by_profile(
    engine: &Engine,
    room_bots: &[Bot],
    step: Option<&sa_protocol::PlanStep>,
    failed: &Node,
    tried_keys: &[String],
) -> ProfileRoute {
    let Some(step) = step else {
        return ProfileRoute {
            bots: room_bots.to_vec(),
            candidates: vec![],
            explored: false,
        };
    };
    let mut scored: Vec<(f64, Bot, Value)> = room_bots
        .iter()
        .map(|bot| {
            // 换 Bot 重试时按它自己配置的档位跑，所以按这个档位的画像打分。
            let Ok(e) = engine.estimate_step(bot, bot.tier, step) else {
                return (0.0, bot.clone(), json!({ "bot": bot.id }));
            };
            let score = e.success - COST_WEIGHT * e.cost;
            let detail = json!({
                "bot": bot.id,
                "score": (score * 1000.0).round() / 1000.0,
                "success": e.success,
                "cost": e.cost,
                "samples": e.samples,
                "basis": e.basis,
            });
            (score, bot.clone(), detail)
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let others: Vec<usize> = scored
        .iter()
        .enumerate()
        .filter(|(_, (_, b, _))| {
            b.id != failed.bot_id
                && b.enabled
                && !tried_keys.contains(&sa_engine::canonical_approach_key(&b.id, b.tier, ""))
        })
        .map(|(i, _)| i)
        .collect();
    let explored =
        others.len() >= 2 && stable_hash(failed.id.as_str()).is_multiple_of(EXPLORE_EVERY);
    if explored {
        scored.swap(others[0], others[1]);
    }
    let candidates = scored.iter().map(|(_, _, d)| d.clone()).collect();
    ProfileRoute {
        bots: scored.into_iter().map(|(_, b, _)| b).collect(),
        candidates,
        explored,
    }
}

fn stable_hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h: u64, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// `ask_user` 主控工具（05 接口 第 6 节、01 主控与执行 第 1.3 节「问你」）：
/// 缺信息、要做不可逆操作或两个方案拿不准时，在房间发出结构化「提问卡」。
pub(crate) struct AskUserTool {
    pub shared: Arc<Shared>,
    pub room_id: RoomId,
    pub bot_id: BotId,
    pub default_task_id: Option<TaskId>,
}

#[derive(Deserialize)]
struct AskUserInput {
    question: String,
    #[serde(default)]
    context: String,
    #[serde(default)]
    options: Vec<String>,
    #[serde(default)]
    recommended: String,
    #[serde(default)]
    task_id: Option<String>,
}

#[async_trait]
impl Tool for AskUserTool {
    fn name(&self) -> &str {
        "ask_user"
    }

    fn description(&self) -> String {
        "向用户发出一张结构化提问卡：当缺少关键信息、即将执行不可逆操作或两个方案拿不准时调用。若关联任务，会把任务暂停为「等你」直到用户回复。".into()
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "question": {
                    "type": "string",
                    "description": "要请用户定夺的具体问题（必填）"
                },
                "context": {
                    "type": "string",
                    "description": "背景或现状说明（可选）"
                },
                "options": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "供用户选择的候选方案列表（可选）"
                },
                "recommended": {
                    "type": "string",
                    "description": "主控推荐的方案及简短理由（可选）"
                },
                "task_id": {
                    "type": "string",
                    "description": "关联的任务 ID（可选；若提供则同时把该任务置为 Waiting）"
                }
            },
            "required": ["question"]
        })
    }

    fn title(&self, input: &Value) -> String {
        let q: String = input["question"]
            .as_str()
            .unwrap_or("")
            .trim()
            .chars()
            .take(60)
            .collect();
        if q.is_empty() {
            "发提问卡".into()
        } else {
            format!("提问：{q}")
        }
    }

    fn is_read_only(&self, _input: &Value) -> bool {
        true
    }

    fn finishes_once_started(&self) -> bool {
        true
    }

    async fn call(&self, input: Value, _ctx: &ToolCtx) -> ToolResult {
        let parsed: AskUserInput =
            serde_json::from_value(input).map_err(|e| ToolError(format!("提问卡参数不对：{e}")))?;
        let question = parsed.question.trim();
        if question.is_empty() {
            return Err(ToolError::new("question 不能为空"));
        }
        let task_id = parsed
            .task_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| TaskId::from(s.to_string()))
            .or_else(|| self.default_task_id.clone());

        let mut card = format!("【提问卡】{question}\n");
        if !parsed.context.trim().is_empty() {
            card.push_str(&format!("\n### 背景\n{}\n", parsed.context.trim()));
        }
        let options: Vec<&str> = parsed
            .options
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if !options.is_empty() {
            card.push_str("\n### 可选方案\n");
            for (i, opt) in options.iter().enumerate() {
                card.push_str(&format!("{}. {opt}\n", i + 1));
            }
        }
        if !parsed.recommended.trim().is_empty() {
            card.push_str(&format!("\n### 建议\n{}\n", parsed.recommended.trim()));
        }

        let (engine, room_id, bot_id, question_owned) = (
            self.shared.engine.clone(),
            self.room_id.clone(),
            self.bot_id.clone(),
            question.to_string(),
        );
        let msg = db(move || {
            let msg = engine.post_question_card(
                &room_id,
                &bot_id,
                task_id.as_ref(),
                card.trim_end(),
                &question_owned,
            )?;
            let _ = engine.record_master_decision(NewMasterDecision {
                room_id: room_id.clone(),
                task_id: task_id.clone(),
                step_id: None,
                node_id: None,
                action: MasterActionKind::AskUser,
                reason: question_owned,
                approach_kind: RetryChangeKind::Initial,
                approach_key: String::new(),
                approach_note: "发出提问卡等待用户回复".into(),
                model_tier: None,
                situation_json: "{}".into(),
            });
            Ok(msg)
        })
        .await
        .map_err(|e| ToolError(format!("提问卡没发出去：{e}")))?;

        Ok(format!(
            "提问卡已发出（消息 {}）。请直接结束本轮，等待用户答复后再继续。",
            msg.id
        ))
    }
}

/// 主控专属 `deliver` 工具（01 主控与执行 第 1.3、6 节 & 05 接口 第 6 节）：
/// 生成包含全部固定字段的结构化结果卡，并将任务推进至「待验收（Review）」交付给用户。
pub(crate) struct DeliverTool {
    pub shared: Arc<Shared>,
    pub room_id: RoomId,
    pub bot_id: BotId,
}

#[async_trait]
impl Tool for DeliverTool {
    fn name(&self) -> &str {
        "deliver"
    }

    fn description(&self) -> String {
        "当任务全部验收通过、可以交付给用户时调用：自动汇总文件改动、检查结果、花费耗时节点重试与预估对比，生成结构化结果卡并将任务推入待验收状态。".into()
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "task_id": {
                    "type": "string",
                    "description": "要交付的任务 ID。"
                },
                "conclusion": {
                    "type": "string",
                    "description": "给用户看的一句话结论（简明准确概括完成了什么）。"
                },
                "checks": {
                    "type": "array",
                    "description": "可选：额外补充的检查记录（已跑过的步骤客观验收会自动汇总，无需重复填）。",
                    "items": {
                        "type": "object",
                        "properties": {
                            "command": { "type": "string" },
                            "passed": { "type": "integer", "minimum": 0 },
                            "failed": { "type": "integer", "minimum": 0 },
                            "status": { "type": "string", "enum": ["passed", "failed", "skipped"] },
                            "detail": { "type": "string" }
                        },
                        "required": ["command"]
                    }
                }
            },
            "required": ["task_id", "conclusion"]
        })
    }

    fn title(&self, input: &Value) -> String {
        let task = input["task_id"].as_str().unwrap_or("").trim();
        if task.is_empty() {
            "交付结果卡".into()
        } else {
            format!("交付任务 {task}")
        }
    }

    /// 只是生成结构化结果卡并把任务推入待验收，不碰用户工作目录文件；真正改动回写需用户点「验收通过」。
    fn is_read_only(&self, _input: &Value) -> bool {
        true
    }

    async fn call(&self, args: Value, _ctx: &ToolCtx) -> Result<String, ToolError> {
        let task_id_raw = args
            .get("task_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        if task_id_raw.is_empty() {
            return Err(ToolError("task_id 不能为空".into()));
        }
        let conclusion = args
            .get("conclusion")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        if conclusion.is_empty() {
            return Err(ToolError("conclusion 不能为空".into()));
        }
        let mut extra_checks: Vec<sa_protocol::ResultCardCheck> = Vec::new();
        if let Some(items) = args.get("checks").and_then(|v| v.as_array()) {
            for item in items {
                let Some(cmd) = item.get("command").and_then(|v| v.as_str()).map(str::trim) else {
                    continue;
                };
                if cmd.is_empty() {
                    continue;
                }
                let failed = item.get("failed").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                let status = item
                    .get("status")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| if failed > 0 { "failed" } else { "passed" }.to_string());
                let passed = item
                    .get("passed")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as u32)
                    .unwrap_or_else(|| if status == "passed" { 1 } else { 0 });
                let detail = item
                    .get("detail")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                extra_checks.push(sa_protocol::ResultCardCheck {
                    command: cmd.to_string(),
                    passed: Some(passed),
                    failed: Some(failed),
                    status,
                    detail,
                });
            }
        }

        let currency = if self.shared.settings.budget.currency.trim().is_empty() {
            sa_engine::DEFAULT_CURRENCY.to_string()
        } else {
            self.shared.settings.budget.currency.clone()
        };
        let task_id = TaskId::from(task_id_raw.to_string());
        // 若任务仍保留独立工作目录，顺带固化受体积上限约束的文件 Diff 快照到结果卡。
        let (engine_pre, tid_pre) = (self.shared.engine.clone(), task_id.clone());
        let pre = db(move || {
            let task = engine_pre.get_task(&tid_pre)?;
            let wd = engine_pre.task_workdir(&tid_pre)?;
            let paths: Vec<String> = task
                .artifacts
                .iter()
                .filter(|a| a.kind == sa_protocol::ArtifactKind::File)
                .map(|a| a.reference.clone())
                .collect();
            Ok((wd, paths))
        })
        .await;
        let file_diffs = match pre {
            Ok((Some(wd), paths)) if !paths.is_empty() => {
                crate::workdir::snapshot_file_diffs(&wd, &paths).await
            }
            _ => std::collections::HashMap::new(),
        };

        let (engine, room_id, bot_id, conclusion_owned) = (
            self.shared.engine.clone(),
            self.room_id.clone(),
            self.bot_id.clone(),
            conclusion.to_string(),
        );
        let (task, msg) = db(move || {
            engine.deliver_task(
                &room_id,
                &bot_id,
                &task_id,
                &conclusion_owned,
                &extra_checks,
                &file_diffs,
                &currency,
            )
        })
        .await
        .map_err(|e| ToolError(format!("交付失败：{e}")))?;

        let card_summary = msg
            .result_card
            .as_ref()
            .map(|c| {
                format!(
                    "文件 {} 个，检查 {} 项，节点 {} 个，重试 {} 次",
                    c.files.len(),
                    c.checks.len(),
                    c.node_count,
                    c.retry_count
                )
            })
            .unwrap_or_default();

        Ok(format!(
            "结果卡已发出（消息 {}，任务 {} 已进入待验收；{}）。请直接向用户收口说明并等待验收。",
            msg.id, task.id, card_summary
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_protocol::{
        BotKind, FailureSignature, Harness, NodeId, NodeSourceKind, RoomId, StepEffect,
    };

    #[test]
    fn switching_bots_prefers_the_one_the_profile_says_does_this_step_best() {
        use sa_engine::{NewNode, NewTask, NodeFinish};
        let engine = Engine::new(sa_store::Store::open_in_memory().unwrap()).unwrap();
        let room = engine.create_room("开发").unwrap();
        let mut bots = vec![];
        for name in ["主控", "慢手", "快手"] {
            let bot = engine.create_bot(name, ModelTier::Mid, "").unwrap();
            engine.add_room_member(&room.id, &bot.id).unwrap();
            bots.push(bot);
        }
        let task = engine
            .create_task(NewTask {
                room_id: room.id.clone(),
                title: "画像路由".into(),
                scope: "测试".into(),
                acceptance: String::new(),
                owner_bot_id: Some(bots[0].id.clone()),
                created_by: sa_protocol::Sender::User,
                workspace: String::new(),
            })
            .unwrap();
        let step = sa_protocol::PlanStep {
            id: "s1".into(),
            goal: "改代码".into(),
            role: "写代码".into(),
            needs: vec![],
            effect: StepEffect::Write,
            touches: vec!["src/lib.rs".into()],
            check: String::new(),
            budget: None,
            fallback: String::new(),
            status: StepStatus::Pending,
            outcome: String::new(),
        };
        engine
            .update_plan(&task.id, vec![step.clone()], "初始计划")
            .unwrap();
        let mut last = None;
        for (bot, ok) in [(&bots[1], false), (&bots[2], true), (&bots[0], false)] {
            for _ in 0..5 {
                let node = engine
                    .create_node(NewNode {
                        source_kind: NodeSourceKind::TaskRun,
                        source_id: "run".into(),
                        room_id: room.id.clone(),
                        task_id: Some(task.id.clone()),
                        step_id: Some("s1".into()),
                        bot_id: bot.id.clone(),
                        version_id: String::new(),
                        model_tier: Some(bot.tier),
                        retry_of: None,
                        state: NodeState::Running,
                    })
                    .unwrap();
                let (state, verdict) = if ok {
                    (NodeState::Succeeded, NodeVerdict::Success)
                } else {
                    (NodeState::Failed, NodeVerdict::Failure)
                };
                last = Some(
                    engine
                        .finish_node(
                            &node.id,
                            NodeFinish {
                                state,
                                verdict,
                                verdict_note: String::new(),
                                signatures: vec![],
                                cost: 0.1,
                                trajectory_path: String::new(),
                            },
                        )
                        .unwrap(),
                );
            }
        }
        let failed = last.unwrap();
        let route = rank_by_profile(&engine, &bots, Some(&step), &failed, &[]);
        let order: Vec<&str> = route.bots.iter().map(|b| b.name.as_str()).collect();
        if route.explored {
            assert_eq!(order[0], "慢手");
        } else {
            assert_eq!(order[0], "快手");
        }
        assert_eq!(route.candidates.len(), 3);
        assert_eq!(route.candidates[0]["basis"], "exact");
        assert!(rank_by_profile(&engine, &bots, None, &failed, &[])
            .candidates
            .is_empty());
        // 只剩一个没试过的 Bot 时不探索：已经试过的 Bot 不会占掉第二名。
        let tried: Vec<String> = bots
            .iter()
            .filter(|b| b.name == "快手")
            .map(|b| sa_engine::canonical_approach_key(&b.id, b.tier, ""))
            .collect();
        assert!(!rank_by_profile(&engine, &bots, Some(&step), &failed, &tried).explored);
    }

    fn sample_bot(id: &str, name: &str, tier: ModelTier) -> Bot {
        Bot {
            id: BotId::from(id.to_string()),
            name: name.into(),
            kind: BotKind::Assistant,
            is_master: id == "bot_master",
            role: String::new(),
            avatar_shape: String::new(),
            avatar_color: String::new(),
            avatar_image: String::new(),
            tier,
            persona: String::new(),
            enabled: true,
            harness: Harness::Builtin,
            harness_command: String::new(),
            created_at: 1,
        }
    }

    fn sample_failed_node(bot_id: &str, code: FailureCode) -> Node {
        Node {
            id: NodeId::new(),
            source_kind: NodeSourceKind::TaskRun,
            source_id: "run_1".into(),
            room_id: RoomId::new(),
            task_id: Some(TaskId::new()),
            step_id: Some("s1".into()),
            bot_id: BotId::from(bot_id.to_string()),
            version_id: String::new(),
            model_tier: None,
            state: NodeState::Failed,
            verdict: Some(NodeVerdict::Failure),
            verdict_note: "客观验收失败".into(),
            signatures: vec![FailureSignature {
                code,
                detail_hash: "deadbeef".into(),
                detail: "assertion failed".into(),
            }],
            retry_of: None,
            cost: 0.05,
            started_at: 100,
            ended_at: Some(200),
            trajectory_path: String::new(),
        }
    }

    fn sample_brief(remaining: f64, task_limit: f64) -> SituationBrief {
        SituationBrief {
            task_id: TaskId::new(),
            task_title: "修复核心测试".into(),
            task_scope: "修好失败的单测".into(),
            task_acceptance: "cargo test 通过".into(),
            task_state: TaskState::Blocked,
            steps: vec![SituationStep {
                id: "s1".into(),
                goal: "定位并修复失败断言".into(),
                status: StepStatus::Pending,
                effect: StepEffect::Write,
                check: "cargo test".into(),
                fallback: "换用边界输入法排查".into(),
                outcome: String::new(),
            }],
            recent_nodes: vec![],
            tried_approaches: vec![],
            budget: SituationBudget {
                task_spent: 0.1,
                task_limit,
                remaining,
            },
            experiences: vec![],
            experience_tokens: 0,
        }
    }

    #[test]
    fn cap_experiences_enforces_800_token_limit() {
        let long_entries: Vec<String> = (0..30)
            .map(|i| {
                format!(
                    "经验条目 {i}：在修改 Rust 状态机时，必须先检查迁移脚本、事件顺序与前端类型生成是否保持完全一致，避免出现跨层不一致问题。"
                )
            })
            .collect();
        let (capped, tokens) = cap_experiences(&long_entries, EXPERIENCE_TOKEN_LIMIT);
        assert!(!capped.is_empty());
        assert!(capped.len() < long_entries.len());
        assert!(tokens <= EXPERIENCE_TOKEN_LIMIT);
    }

    #[test]
    fn failure_experience_goes_before_default_retries_and_is_not_reused() {
        let engine = Engine::new(sa_store::Store::open_in_memory().unwrap()).unwrap();
        let exp = engine
            .save_experience(sa_protocol::SaveExperienceRequest {
                kind: sa_protocol::ExperienceKind::Strategy,
                body: "当迁移测试失败时，先重建测试库再跑".into(),
                origin: None,
                state: None,
                code: Some(FailureCode::Test),
                detail_hash: Some("deadbeef".into()),
                source_task: None,
                evidence: None,
            })
            .unwrap();
        let same_body = engine
            .save_experience(sa_protocol::SaveExperienceRequest {
                kind: sa_protocol::ExperienceKind::Strategy,
                body: exp.body.clone(),
                origin: None,
                state: None,
                code: Some(FailureCode::Test),
                detail_hash: None,
                source_task: None,
                evidence: None,
            })
            .unwrap();
        assert_ne!(same_body.id, exp.id);
        let found = [exp.clone(), same_body];
        let bots = vec![sample_bot("bot_master", "主控", ModelTier::Strong)];
        let brief = sample_brief(1.0, 2.0);
        let node = sample_failed_node("bot_master", FailureCode::Test);
        let pick = |tried: &[String], attempt| {
            prefer_experience(
                pick_next_action(
                    &brief,
                    &node,
                    ModelTier::Strong,
                    &[],
                    &bots,
                    tried,
                    &[],
                    attempt,
                    DEFAULT_MAX_STEP_RETRIES,
                ),
                &found,
                &node,
                "主控",
                ModelTier::Strong,
                tried,
                DEFAULT_MAX_STEP_RETRIES,
            )
        };
        let mut tried = vec![canonical_approach_key(&node.bot_id, ModelTier::Strong, "")];

        let PlannedMasterAction::Retry(first) = pick(&tried, 1) else {
            panic!("第 1 次失败应该重试");
        };
        assert_eq!(first.strategy, exp.body);
        assert_eq!(experience_in_key(&first.approach_key), Some(exp.id.clone()));
        tried.push(first.approach_key);

        let PlannedMasterAction::Retry(second) = pick(&tried, 2) else {
            panic!("第 2 次失败应该重试");
        };
        assert_eq!(second.strategy, "换用边界输入法排查");
        assert_eq!(experience_in_key(&second.approach_key), None);
        tried.push(second.approach_key);

        assert!(matches!(
            pick(&tried, 3),
            PlannedMasterAction::GiveUp { .. }
        ));
    }

    #[test]
    fn pick_next_action_retries_at_most_twice_with_distinct_approaches_then_gives_up() {
        let bots = vec![
            sample_bot("bot_master", "主控", ModelTier::Strong),
            sample_bot("bot_worker", "工程师", ModelTier::Mid),
        ];
        let brief = sample_brief(1.0, 2.0);
        let node = sample_failed_node("bot_master", FailureCode::Test);

        let initial_key = canonical_approach_key(&node.bot_id, ModelTier::Strong, "");
        let mut tried_keys = vec![initial_key];
        let mut tried_notes = vec!["初始尝试：主控（高强档）".to_string()];

        // 第 1 次重试：必须换做法（非 initial_key）
        let first = pick_next_action(
            &brief,
            &node,
            ModelTier::Strong,
            &[ModelTier::Mid, ModelTier::Cheap],
            &bots,
            &tried_keys,
            &tried_notes,
            1,
            DEFAULT_MAX_STEP_RETRIES,
        );
        let plan1 = match first {
            PlannedMasterAction::Retry(p) => p,
            other => panic!("第 1 次失败后应重试，实际：{other:?}"),
        };
        assert!(!tried_keys.contains(&plan1.approach_key));
        tried_keys.push(plan1.approach_key.clone());
        tried_notes.push(plan1.what_changed.clone());

        // 第 2 次重试：必须再次换做法（不同于初始与第 1 次重试）
        let second = pick_next_action(
            &brief,
            &node,
            plan1.model_tier,
            &[ModelTier::Mid, ModelTier::Cheap],
            &bots,
            &tried_keys,
            &tried_notes,
            2,
            DEFAULT_MAX_STEP_RETRIES,
        );
        let plan2 = match second {
            PlannedMasterAction::Retry(p) => p,
            other => panic!("第 2 次失败后应重试，实际：{other:?}"),
        };
        assert!(!tried_keys.contains(&plan2.approach_key));
        assert_ne!(plan1.approach_key, plan2.approach_key);
        tried_keys.push(plan2.approach_key.clone());
        tried_notes.push(plan2.what_changed.clone());

        // 第 3 次失败后（已尝试 3 次 = 1 初始 + 2 重试）：必须放弃并产出三段式说明卡
        let third = pick_next_action(
            &brief,
            &node,
            plan2.model_tier,
            &[ModelTier::Mid, ModelTier::Cheap],
            &bots,
            &tried_keys,
            &tried_notes,
            3,
            DEFAULT_MAX_STEP_RETRIES,
        );
        match third {
            PlannedMasterAction::GiveUp { card_markdown, .. } => {
                assert!(card_markdown.contains("【说明卡】"));
                assert!(card_markdown.contains("### 做到哪"));
                assert!(card_markdown.contains("### 卡在哪"));
                assert!(card_markdown.contains("### 建议怎么办"));
            }
            other => panic!("第 3 次失败后应放弃并给说明卡，实际：{other:?}"),
        }
    }

    #[test]
    fn lone_harness_bot_never_picks_switch_model_and_uses_distinct_strategies() {
        let mut codex = sample_bot("bot_codex", "Codex", ModelTier::Strong);
        codex.harness = Harness::Codex;
        let bots = vec![codex];
        let mut brief = sample_brief(1.0, 2.0);
        brief.steps[0].fallback.clear();
        let node = sample_failed_node("bot_codex", FailureCode::Test);

        let initial_key = canonical_approach_key(&node.bot_id, ModelTier::Strong, "");
        let mut tried_keys = vec![initial_key];
        let mut tried_notes = vec!["初始尝试".to_string()];

        // 外部 CLI harness 不可切换模型档位（available_switch_tiers 为空），必须走不同策略。
        let first = pick_next_action(
            &brief,
            &node,
            ModelTier::Strong,
            &[],
            &bots,
            &tried_keys,
            &tried_notes,
            1,
            DEFAULT_MAX_STEP_RETRIES,
        );
        let p1 = match first {
            PlannedMasterAction::Retry(p) => p,
            other => panic!("预期重试，实际：{other:?}"),
        };
        assert_eq!(p1.kind, RetryChangeKind::SwitchStrategy);
        tried_keys.push(p1.approach_key.clone());
        tried_notes.push(p1.what_changed.clone());

        let second = pick_next_action(
            &brief,
            &node,
            ModelTier::Strong,
            &[],
            &bots,
            &tried_keys,
            &tried_notes,
            2,
            DEFAULT_MAX_STEP_RETRIES,
        );
        let p2 = match second {
            PlannedMasterAction::Retry(p) => p,
            other => panic!("预期第 2 次重试，实际：{other:?}"),
        };
        assert_eq!(p2.kind, RetryChangeKind::SwitchStrategy);
        assert_ne!(p1.approach_key, p2.approach_key);
    }

    #[test]
    fn budget_exhaustion_gives_up_immediately_without_retrying() {
        let bots = vec![sample_bot("bot_master", "主控", ModelTier::Strong)];
        let brief = sample_brief(0.0, 1.0);
        let node = sample_failed_node("bot_master", FailureCode::Budget);
        let initial_key = canonical_approach_key(&node.bot_id, ModelTier::Strong, "");

        let action = pick_next_action(
            &brief,
            &node,
            ModelTier::Strong,
            &[ModelTier::Mid],
            &bots,
            &[initial_key],
            &["初始尝试".into()],
            1,
            DEFAULT_MAX_STEP_RETRIES,
        );
        assert!(matches!(action, PlannedMasterAction::GiveUp { .. }));
    }

    #[test]
    fn app_config_test_failure_still_retries_while_missing_model_key_gives_up() {
        let bots = vec![sample_bot("bot_master", "主控", ModelTier::Strong)];
        let brief = sample_brief(1.0, 2.0);

        // 应用级测试失败输出「未配置测试数据库」：不能误判为模型凭证错误，必须正常重试。
        let mut app_fail = sample_failed_node("bot_master", FailureCode::Test);
        app_fail.signatures[0].detail = "cargo test (exit 101): 未配置测试数据库".into();
        let initial_key = canonical_approach_key(&app_fail.bot_id, ModelTier::Strong, "");
        let app_action = pick_next_action(
            &brief,
            &app_fail,
            ModelTier::Strong,
            &[],
            &bots,
            std::slice::from_ref(&initial_key),
            &["初始尝试".into()],
            1,
            DEFAULT_MAX_STEP_RETRIES,
        );
        assert!(matches!(app_action, PlannedMasterAction::Retry(_)));

        // 模型密钥缺失：直接放弃并提示检查密钥。
        let mut key_fail = sample_failed_node("bot_master", FailureCode::Model);
        key_fail.signatures[0].detail = "没有配置强档模型的密钥".into();
        let key_action = pick_next_action(
            &brief,
            &key_fail,
            ModelTier::Strong,
            &[ModelTier::Mid],
            &bots,
            std::slice::from_ref(&initial_key),
            &["初始尝试".into()],
            1,
            DEFAULT_MAX_STEP_RETRIES,
        );
        assert!(matches!(key_action, PlannedMasterAction::GiveUp { .. }));

        // 应用级验收命令报 `401 Unauthorized: permission denied`（由 observer 归类为 Perm 而非 Model）：
        // 绝不能误判为模型凭证错误，必须正常进入重试流程。
        let app_401_obs = crate::observer::observe(&crate::observer::ObservationInput {
            check: Some(crate::observer::CheckOutcome {
                command: "pytest".into(),
                exit_code: Some(1),
                timed_out: false,
                output: "AssertionError: 401 Unauthorized: permission denied".into(),
            }),
            ..Default::default()
        });
        assert!(app_401_obs
            .signatures
            .iter()
            .all(|s| s.code != FailureCode::Model));
        let mut app_401_node = sample_failed_node("bot_master", FailureCode::Perm);
        app_401_node.signatures = app_401_obs.signatures;
        app_401_node.verdict_note = app_401_obs.note;
        let app_401_action = pick_next_action(
            &brief,
            &app_401_node,
            ModelTier::Strong,
            &[],
            &bots,
            std::slice::from_ref(&initial_key),
            &["初始尝试".into()],
            1,
            DEFAULT_MAX_STEP_RETRIES,
        );
        assert!(matches!(app_401_action, PlannedMasterAction::Retry(_)));

        // Stop 钩子验证失败中包含 "invalid API key" 等应用测试文案：
        // error_source 为 VerificationHook，归类为 Test 而非 Model，必须正常进入重试而非放弃。
        let stop_hook_obs = crate::observer::observe(&crate::observer::ObservationInput {
            error: Some(
                "Stop 钩子验证未通过：test result: FAILED — invalid API key accepted by application"
                    .into(),
            ),
            error_source: crate::observer::TerminalErrorSource::VerificationHook,
            ..Default::default()
        });
        assert!(stop_hook_obs
            .signatures
            .iter()
            .all(|s| s.code != FailureCode::Model));
        let mut stop_hook_node = sample_failed_node("bot_master", FailureCode::Test);
        stop_hook_node.signatures = stop_hook_obs.signatures;
        stop_hook_node.verdict_note = stop_hook_obs.note;
        let stop_hook_action = pick_next_action(
            &brief,
            &stop_hook_node,
            ModelTier::Strong,
            &[],
            &bots,
            std::slice::from_ref(&initial_key),
            &["初始尝试".into()],
            1,
            DEFAULT_MAX_STEP_RETRIES,
        );
        assert!(matches!(stop_hook_action, PlannedMasterAction::Retry(_)));

        // Codex 等外部 harness 返回终端错误 `unexpected status 401 Unauthorized`（不带 HTTP 前缀）：
        // error_source 为 ModelOrHarness，observer 归类为 Model，主控识别为鉴权失败并直接放弃。
        let codex_obs = crate::observer::observe(&crate::observer::ObservationInput {
            error: Some("unexpected status 401 Unauthorized".into()),
            error_source: crate::observer::TerminalErrorSource::ModelOrHarness,
            ..Default::default()
        });
        assert!(codex_obs
            .signatures
            .iter()
            .any(|s| s.code == FailureCode::Model));
        let mut codex_fail = sample_failed_node("bot_master", FailureCode::Model);
        codex_fail.signatures = codex_obs.signatures;
        codex_fail.verdict_note = codex_obs.note;
        let codex_action = pick_next_action(
            &brief,
            &codex_fail,
            ModelTier::Strong,
            &[],
            &bots,
            &[initial_key],
            &["初始尝试".into()],
            1,
            DEFAULT_MAX_STEP_RETRIES,
        );
        assert!(matches!(codex_action, PlannedMasterAction::GiveUp { .. }));
    }
}
