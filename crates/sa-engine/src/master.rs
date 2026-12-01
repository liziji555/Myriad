//! 主控动作领域规则（01 主控与执行 第 1.3 节）：
//! - 记录主控的七类动作决策与理由（回答 / 规划 / 派活 / 重试 / 问你 / 交付 / 放弃）；
//! - 强制执行单步重试硬规则：每步默认最多重试 2 次（共 3 次尝试），每次重试必须换做法（换 Bot / 换模型 / 换策略之一），不许原样重来；
//! - 提供提问卡（`MessageKind::Question`）与说明卡（`MessageKind::Explanation`）的原子落盘接口。

use crate::messages::add_message;
use crate::tasks::save_task;
use crate::{now_ms, Audit, Engine, EngineError, Result};
use sa_protocol::{
    BotId, MasterActionKind, MasterDecision, Message, MessageId, MessageKind, MessageState,
    ModelTier, NodeId, RetryChangeKind, RoomId, Sender, TaskId, TaskState,
};
use sa_store::{master, rooms, tasks};
use sha2::{Digest, Sha256};

/// 单步默认最多重试次数（1 次初始尝试 + 2 次重试 = 共 3 次）。
pub const DEFAULT_MAX_STEP_RETRIES: usize = 2;

#[derive(Debug, Clone)]
pub struct NewMasterDecision {
    pub room_id: RoomId,
    pub task_id: Option<TaskId>,
    pub step_id: Option<String>,
    pub node_id: Option<NodeId>,
    pub action: MasterActionKind,
    pub reason: String,
    pub approach_kind: RetryChangeKind,
    pub approach_key: String,
    pub approach_note: String,
    pub model_tier: Option<ModelTier>,
    pub situation_json: String,
}

/// 构造某次尝试的做法指纹：由 `(bot_id, model_tier, 归一化策略哈希)` 唯一确定。
/// 换 Bot、换模型、换策略条目任一维度都会得到不同的 `approach_key`。
pub fn canonical_approach_key(bot_id: &BotId, model_tier: ModelTier, strategy: &str) -> String {
    let norm_strategy = strategy
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let strategy_tag = if norm_strategy.is_empty() {
        "default".to_string()
    } else {
        let mut hasher = Sha256::new();
        hasher.update(norm_strategy.as_bytes());
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(12);
        for b in &digest[..6] {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        hex
    };
    format!(
        "bot={}|tier={}|strategy={}",
        bot_id.as_str(),
        model_tier.as_str(),
        strategy_tag
    )
}

/// 校验一次重试是否满足 01 第 1.3 节硬约束：
/// 1. `tried_keys` 代表已失败的尝试列表，其数量最多为 `max_retries`（即最多允许再做第 `max_retries + 1` 次，总计 3 次）；
/// 2. 新做法 `candidate_key` 必须不同于所有历史尝试的做法，禁止原样重来。
pub fn validate_retry_approach(
    tried_keys: &[String],
    candidate_key: &str,
    max_retries: usize,
) -> Result<()> {
    if candidate_key.trim().is_empty() {
        return Err(EngineError::Invalid("重试必须写明具体做法标识".into()));
    }
    if tried_keys.len() > max_retries {
        return Err(EngineError::Invalid(format!(
            "同一步已尝试 {} 次（最多允许重试 {} 次），不能继续重试",
            tried_keys.len(),
            max_retries
        )));
    }
    if tried_keys.iter().any(|k| k == candidate_key) {
        return Err(EngineError::Invalid(
            "重试必须换做法（换 Bot、换模型或换策略），不能原样重来".into(),
        ));
    }
    Ok(())
}

impl Engine {
    /// 持久化一条主控决策与理由，并写入审计日志。
    pub fn record_master_decision(&self, new: NewMasterDecision) -> Result<MasterDecision> {
        let now = now_ms();
        let decision = MasterDecision {
            id: format!("md_{}", uuid::Uuid::new_v4().simple()),
            room_id: new.room_id,
            task_id: new.task_id,
            step_id: new.step_id,
            node_id: new.node_id,
            action: new.action,
            reason: new.reason.trim().to_string(),
            approach_kind: new.approach_kind,
            approach_key: new.approach_key.trim().to_string(),
            approach_note: new.approach_note.trim().to_string(),
            model_tier: new.model_tier,
            created_at: now,
        };
        let situation_json = if new.situation_json.trim().is_empty() {
            "{}".to_string()
        } else {
            new.situation_json
        };
        self.store
            .write(|tx| master::insert(tx, &decision, &situation_json))?;
        let summary = format!(
            "主控动作「{}」{}",
            action_label(decision.action),
            if decision.approach_note.is_empty() {
                String::new()
            } else {
                format!("：{}", decision.approach_note)
            }
        );
        self.audit(
            Audit::system("master.decision", summary)
                .room(&decision.room_id)
                .task(decision.task_id.as_ref())
                .detail(&decision.reason),
        );
        Ok(decision)
    }

    pub fn list_master_decisions(&self, task_id: &TaskId) -> Result<Vec<MasterDecision>> {
        Ok(self
            .store
            .read(|conn| master::list_for_task(conn, task_id))?)
    }

    pub fn latest_retry_decision(&self, task_id: &TaskId) -> Result<Option<MasterDecision>> {
        Ok(self
            .store
            .read(|conn| master::latest_retry_for_task(conn, task_id))?)
    }

    /// 在房间发出主控「提问卡」（`MessageKind::Question`）；若绑定了任务，同时将任务置为「等你（Waiting）」。
    pub fn post_question_card(
        &self,
        room_id: &RoomId,
        bot_id: &BotId,
        task_id: Option<&TaskId>,
        content: &str,
        note: &str,
    ) -> Result<Message> {
        let content = content.trim();
        if content.is_empty() {
            return Err(EngineError::Invalid("提问卡内容不能为空".into()));
        }
        let now = now_ms();
        let (msg, seq) = self.store.write(|tx| {
            if rooms::get(tx, room_id)?.is_none() {
                return Ok(Err(EngineError::NotFound("没有这个房间".into())));
            }
            let mut target_task = None;
            if let Some(tid) = task_id {
                if let Some(task) = tasks::get(tx, tid)? {
                    if &task.room_id != room_id {
                        return Ok(Err(EngineError::Invalid("任务不属于当前房间".into())));
                    }
                    if task.state == TaskState::Working {
                        return Ok(Err(EngineError::Invalid(
                            "任务正在执行中，无法直接置为等待；请先停止该任务，或不传 task_id 直接提问"
                                .into(),
                        )));
                    }
                    target_task = Some(task);
                }
            }
            let msg = Message {
                id: MessageId::new(),
                room_id: room_id.clone(),
                seq: 0,
                sender: Sender::Bot {
                    bot_id: bot_id.clone(),
                },
                kind: MessageKind::Question,
                content: content.to_string(),
                steps: vec![],
                mentions: vec![],
                hop: 0,
                task_id: task_id.cloned(),
                run_id: None,
                origin: None,
                result_card: None,
                reply_to: vec![],
                state: MessageState::Complete,
                error: None,
                rev: 1,
                created_at: now,
                updated_at: now,
            };
            let (msg, mut seq) = add_message(tx, msg)?;
            if let Some(mut task) = target_task {
                let q_note = if note.trim().is_empty() {
                    content
                } else {
                    note.trim()
                };
                if matches!(
                    task.state,
                    TaskState::Open | TaskState::Blocked | TaskState::Waiting
                ) || (task.state == TaskState::Draft && task.owner_bot_id.is_some())
                {
                    task.state = TaskState::Waiting;
                    task.note = q_note.to_string();
                    seq = save_task(tx, &mut task, now)?;
                    master::set_pending_question(tx, &task.id, &msg.id, now)?;
                } else if task.state == TaskState::Draft {
                    // 未指定负责人的草稿保持 Draft，保留界面里的负责人选择器与回答框，避免回答后无法启动。
                    task.note = q_note.to_string();
                    seq = save_task(tx, &mut task, now)?;
                    master::set_pending_question(tx, &task.id, &msg.id, now)?;
                }
            }
            Ok(Ok((msg, seq)))
        })??;
        self.publish(seq);
        Ok(msg)
    }

    /// 在房间发出主控「说明卡」（`MessageKind::Explanation`），告知做到哪、卡在哪、建议怎么办；
    /// 若绑定了任务且未终结，保持/置为「卡住（Blocked）」并更新 `task.note`。
    pub fn post_explanation_card(
        &self,
        room_id: &RoomId,
        bot_id: &BotId,
        task_id: Option<&TaskId>,
        content: &str,
        note: &str,
    ) -> Result<Message> {
        let content = content.trim();
        if content.is_empty() {
            return Err(EngineError::Invalid("说明卡内容不能为空".into()));
        }
        let now = now_ms();
        let (msg, seq) = self.store.write(|tx| {
            if rooms::get(tx, room_id)?.is_none() {
                return Ok(Err(EngineError::NotFound("没有这个房间".into())));
            }
            if let Some(tid) = task_id {
                if let Some(mut task) = tasks::get(tx, tid)? {
                    // 仅当任务仍停在 Blocked 且尚无说明时补充；若用户已点击继续（Open/Working），绝不反向覆盖任务状态。
                    if &task.room_id == room_id
                        && task.state == TaskState::Blocked
                        && task.note.trim().is_empty()
                        && !note.trim().is_empty()
                    {
                        task.note = note.trim().to_string();
                        save_task(tx, &mut task, now)?;
                    }
                }
            }
            let msg = Message {
                id: MessageId::new(),
                room_id: room_id.clone(),
                seq: 0,
                sender: Sender::Bot {
                    bot_id: bot_id.clone(),
                },
                kind: MessageKind::Explanation,
                content: content.to_string(),
                steps: vec![],
                mentions: vec![],
                hop: 0,
                task_id: task_id.cloned(),
                run_id: None,
                origin: None,
                result_card: None,
                reply_to: vec![],
                state: MessageState::Complete,
                error: None,
                rev: 1,
                created_at: now,
                updated_at: now,
            };
            Ok(Ok(add_message(tx, msg)?))
        })??;
        self.publish(seq);
        Ok(msg)
    }
}

/// 在已有写事务内写入主控决策记录（供自动重试与主控动作原子提交）。
pub(crate) fn insert_decision_in_tx(
    tx: &sa_store::Transaction<'_>,
    new: NewMasterDecision,
    now: i64,
) -> sa_store::Result<MasterDecision> {
    let decision = MasterDecision {
        id: format!("md_{}", uuid::Uuid::new_v4().simple()),
        room_id: new.room_id,
        task_id: new.task_id,
        step_id: new.step_id,
        node_id: new.node_id,
        action: new.action,
        reason: new.reason.trim().to_string(),
        approach_kind: new.approach_kind,
        approach_key: new.approach_key.trim().to_string(),
        approach_note: new.approach_note.trim().to_string(),
        model_tier: new.model_tier,
        created_at: now,
    };
    let situation_json = if new.situation_json.trim().is_empty() {
        "{}".to_string()
    } else {
        new.situation_json
    };
    master::insert(tx, &decision, &situation_json)?;
    Ok(decision)
}

pub fn action_label(action: MasterActionKind) -> &'static str {
    match action {
        MasterActionKind::Answer => "回答",
        MasterActionKind::Plan => "规划",
        MasterActionKind::Dispatch => "派活",
        MasterActionKind::Retry => "重试",
        MasterActionKind::AskUser => "问你",
        MasterActionKind::Deliver => "交付",
        MasterActionKind::GiveUp => "放弃",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_retry_enforces_max_two_retries_and_distinct_approaches() {
        let b1 = BotId::from("bot_a".to_string());
        let b2 = BotId::from("bot_b".to_string());
        let a1 = canonical_approach_key(&b1, ModelTier::Strong, "");
        let a2 = canonical_approach_key(&b1, ModelTier::Strong, "换策略：先跑单测定位根因");
        let a3 = canonical_approach_key(&b2, ModelTier::Strong, "");
        let a4 = canonical_approach_key(&b1, ModelTier::Mid, "");

        // 原样重来被拒
        assert!(validate_retry_approach(std::slice::from_ref(&a1), &a1, 2).is_err());
        // 换策略允许（第 1 次重试）
        assert!(validate_retry_approach(std::slice::from_ref(&a1), &a2, 2).is_ok());
        // 换 Bot 允许（第 2 次重试）
        assert!(validate_retry_approach(&[a1.clone(), a2.clone()], &a3, 2).is_ok());
        // 已有 3 次尝试（1 初始 + 2 重试），第 3 次重试被拒
        assert!(validate_retry_approach(&[a1, a2, a3], &a4, 2).is_err());
    }

    #[test]
    fn question_card_keeps_unassigned_draft_in_draft_so_owner_can_be_selected() {
        let engine = Engine::new(sa_store::Store::open_in_memory().unwrap()).unwrap();
        let bot = engine.create_bot("主控", ModelTier::Mid, "").unwrap();
        let room = engine.create_room("开发").unwrap();
        engine.add_room_member(&room.id, &bot.id).unwrap();
        let draft = engine
            .create_task(crate::NewTask {
                room_id: room.id.clone(),
                title: "未分配草稿".into(),
                scope: "先确认目标表再指派负责人".into(),
                acceptance: String::new(),
                owner_bot_id: None,
                created_by: Sender::User,
                workspace: String::new(),
            })
            .unwrap();
        assert_eq!(draft.state, TaskState::Draft);

        engine
            .post_question_card(
                &room.id,
                &bot.id,
                Some(&draft.id),
                "【提问卡】迁哪张表？",
                "迁哪张表？",
            )
            .unwrap();
        let after = engine.get_task(&draft.id).unwrap();
        assert_eq!(after.state, TaskState::Draft);
        // 用户随后在草稿里选定负责人并回答，能够顺利启动进入 Open。
        let resumed = engine
            .resume_task(&draft.id, "迁 users 表", Some(&bot.id))
            .unwrap();
        assert_eq!(resumed.state, TaskState::Open);
    }

    #[test]
    fn follow_up_question_card_on_waiting_task_replaces_active_card_and_clears_on_resume() {
        let engine = Engine::new(sa_store::Store::open_in_memory().unwrap()).unwrap();
        let bot = engine.create_bot("主控", ModelTier::Mid, "").unwrap();
        let room = engine.create_room("开发").unwrap();
        engine.add_room_member(&room.id, &bot.id).unwrap();
        let task = engine
            .create_task(crate::NewTask {
                room_id: room.id.clone(),
                title: "订单迁移".into(),
                scope: "确认迁移目标表".into(),
                acceptance: String::new(),
                owner_bot_id: Some(bot.id.clone()),
                created_by: Sender::User,
                workspace: String::new(),
            })
            .unwrap();

        // 1. 首次提问卡让任务进入 Waiting
        engine
            .post_question_card(
                &room.id,
                &bot.id,
                Some(&task.id),
                "【提问卡】初版选项：\n1. old_a\n2. old_b",
                "初版目标表",
            )
            .unwrap();
        assert_eq!(engine.get_task(&task.id).unwrap().state, TaskState::Waiting);

        // 2. 任务仍在 Waiting 时主控发出追问卡（修改了选项）
        engine
            .post_question_card(
                &room.id,
                &bot.id,
                Some(&task.id),
                "【提问卡】修正后的目标表：\n1. orders_v2\n2. orders_archive",
                "修正后的目标表",
            )
            .unwrap();
        assert_eq!(engine.get_task(&task.id).unwrap().state, TaskState::Waiting);

        // 3. 用户回答「选项 2」，入队输入必须携带最新追问卡选项而非旧卡
        engine.resume_task(&task.id, "选项 2", None).unwrap();
        let input = engine.take_task_input(&task.id).unwrap();
        assert!(input.contains("orders_v2") && input.contains("orders_archive"));
        assert!(!input.contains("old_a"));
        assert!(input.contains("选项 2"));

        // 4. 若后续执行 Bot 运行结束自行进入 Waiting（needs_input）且没有新的主控提问卡，
        //    用户再次回复时只送达纯回答，不复用已清除的旧卡片。
        let (run, _, _) = engine.start_run(&task.id, &bot.id).unwrap();
        engine
            .finish_run(
                &run.id,
                crate::RunOutcome {
                    state: sa_protocol::RunState::Succeeded,
                    report: Some(sa_protocol::Report {
                        status: sa_protocol::ReportStatus::NeedsInput,
                        summary: "还需要确认超时秒数".into(),
                    }),
                    error: None,
                    task_state: Some(TaskState::Waiting),
                    note: "还需要确认超时秒数".into(),
                    artifacts: None,
                },
            )
            .unwrap();
        engine.resume_task(&task.id, "30 秒", None).unwrap();
        assert_eq!(engine.take_task_input(&task.id).unwrap(), "30 秒");
    }
}
