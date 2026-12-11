//! 领域层：房间、Bot、消息、事件的业务规则。
//!
//! 约定：所有状态变更都经过这里，并且「改状态」和「记事件」在同一个事务里。
//! 这一层不调用模型、不发 HTTP。

mod antigens;
mod audit;
mod budget;
mod candidates;
pub mod cron;
mod desks;
mod distill;
mod experiences;
mod external;
mod gates;
mod gene_pack;
mod handoffs;
mod maintenance;
mod master;
mod messages;
mod nodes;
mod plans;
mod profile;
pub mod protected;
mod queue;
mod redteam;
mod reflexes;
mod replay;
mod result_card;
mod retire;
mod routines;
mod rules;
mod selection;
mod tasks;
mod team;
mod templates;
mod trace;
mod versions;

use sa_protocol::{
    Bot, BotId, BotKind, Event, EventKind, Message, MessageDelta, MessageId, Millis, ModelTier,
    Room, RoomId,
};
use sa_store::{bots, events, rooms, Store, StoreError};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, watch};

pub use antigens::{AntibodyCheck, ANTIGEN_AFTER, ANTIGEN_WINDOW_MS};
pub use audit::{
    Audit, AuditFilter, AUDIT_KEEP_DAYS, MAX_AUDIT_DETAIL_CHARS, MAX_AUDIT_SUMMARY_CHARS,
};
pub use budget::{micros_to_cost, NewNotice, TaskSpend, UsageBreakdown};
pub use candidates::{
    entry_files, method_id, method_label, stored_files, NewCandidate, TrialTransition, WorkingCopy,
    CANDIDATE_ITEMS, CANDIDATE_METHODS, CANDIDATE_PROMOTED, CANDIDATE_REJECTED, CANDIDATE_STATE,
    CANDIDATE_TRIAL, DEFAULT_TRIAL_TARGET, EVOLUTION_ROLE, EVOLVED_SKILLS_PLUGIN, FILE_ITEMS,
    TRIAL_ROLLBACK_CONSECUTIVE_FAILURES,
};
pub use desks::Desk;
pub use distill::{
    find_mentor_pairs, mentor_material, mentor_steps, parse_skill_draft, skill_markdown, ChatTurn,
    MentorPair, SkillDraft, StagedSkill, DISTILL_ORIGIN, DISTILL_SCAN_MS, MAX_MENTOR_STEPS,
    MENTOR_WINDOW_MS,
};
pub use experiences::{
    rule_scope, suggest_rule, text_similarity, DUPLICATE_SIMILARITY, FAILURE_EXPERIENCE_LIMIT,
    MAX_EXPERIENCE_CHARS, MAX_PROACTIVE_CHARS, MAX_SKILL_CHARS, MAX_SUGGESTION_CHARS,
    PROACTIVE_LIMIT,
};
pub use external::{Incoming, IncomingKind, Receipt, PAIRING_TTL_MS};
pub use gates::{
    evaluate_l1_direct, evaluate_l2_trace, evaluate_l3_arena, GateLevel, GateReport, GateThresholds,
};
pub use gene_pack::{
    sanitize_gene_text, GeneExperience, GeneImportReport, GenePack, GENE_PACK_SCHEMA,
};
pub use handoffs::{
    HandoffFilter, HandoffPatch, NewHandoff, MAX_HANDOFF_DEPTH, MAX_HANDOFF_FANOUT,
    MAX_HANDOFF_SUMMARY_CHARS,
};
pub use maintenance::{
    trigram_jaccard, EvolutionMode, EvolutionSettings, TidyReport, TIDY_MERGE_SIMILARITY,
    TIDY_MIN_USES_FOR_RETIRE, TIDY_MIN_WIN_RATE, TIDY_STALE_MS,
};
pub use master::{
    action_label, canonical_approach_key, validate_retry_approach, NewMasterDecision,
    DEFAULT_MAX_STEP_RETRIES,
};
pub use messages::UsageRecord;
pub use nodes::{
    extract_executable_check, make_failure_signature, normalize_signature_detail, NewNode,
    NodeFinish,
};
pub use plans::{
    format_plan_brief, next_plan_steps, step_status_label, validate_plan_revision, PlanStepPatch,
    MAX_PLAN_REASON_CHARS, MAX_PLAN_STEPS, MAX_STEP_ID_CHARS, MAX_STEP_TEXT_CHARS,
};
pub use profile::{
    format_estimate, lang_of, model_of, FORM_CODE, MIN_SAMPLES, TASK_RUN_TIER, WEAK_BELOW,
};
pub use protected::{Protected, Role, SUITE_HOLDOUT};
pub use redteam::{check_candidate_text, RedTeamFinding, RedTeamReport};
pub use reflexes::{GuardVerdict, ReflexReplay, ReflexScope, Suspect, TrialReport, REFLEX_TOOL};
pub use replay::{
    compare_runs, compare_versions, new_replay_run_id, sign_test, MetricComparison,
    ReplayComparison, BASELINE_SIZE, SUITE_BASELINE, SUITE_HISTORY,
};
pub use result_card::{
    extract_check_counts, one_line_conclusion, DEFAULT_CURRENCY, NODE_END_VETO_PREFIX,
};
pub use retire::RETIRE_AFTER;
pub use routines::{
    RoutinePatch, MAX_ROOM_ROUTINES, MAX_ROUTINE_FAILURES, MAX_ROUTINE_TITLE_CHARS,
};
pub use sa_store::candidates::Candidate;
pub use sa_store::external::Outbound;
pub use sa_store::nodes::StepCheckRecord;
pub use sa_store::replay::{ReplayCheck, ReplayRun, ReplayTask};
pub use sa_store::tasks::Workdir;
pub use selection::{pareto_front, thompson_sample_parent, LineageNode};
pub use tasks::{
    state_label, NewTask, RunOutcome, MAX_ACTIVE_TASKS, MAX_TASK_TEXT_CHARS, MAX_TASK_TITLE_CHARS,
};
pub use team::{
    find_mentions, BotPatch, BotProfileOptions, DEFAULT_MASTER_NAME, LEGACY_MASTER_NAME,
    MAX_BOT_NAME_CHARS, MAX_PERSONA_CHARS, MAX_ROOM_MEMBERS, MIN_ROOM_MEMBERS,
};

pub use templates::{
    parse_template, template_file_name, template_text, MAX_TEMPLATE_BOTS, MAX_TEMPLATE_BYTES,
    TEMPLATE_VERSION,
};
pub use trace::{
    append_trace, read_trace, redact_secrets, redact_value, room_trace_path, TraceQuery,
    TraceRecorder, REDACTED,
};
pub use versions::{VERSION_ITEMS, VERSION_STATE_ACTIVE};
pub const MAX_ROOM_NAME_CHARS: usize = 60;
pub const MAX_MESSAGE_CHARS: usize = 100_000;
/// 流式片段的广播缓冲。订阅者落后超过这个数会收到 `Lagged`，应当重新取快照。
const LIVE_BUFFER: usize = 1024;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0}")]
    NotFound(String),
    #[error(transparent)]
    Store(#[from] StoreError),
}

pub type Result<T> = std::result::Result<T, EngineError>;

/// 新房间的名字合不合规矩。
pub(crate) fn check_room_name(name: &str) -> Result<()> {
    let name = name.trim();
    if name.is_empty() {
        return Err(EngineError::Invalid("房间名不能为空".into()));
    }
    if name.chars().count() > MAX_ROOM_NAME_CHARS {
        return Err(EngineError::Invalid(format!(
            "房间名不能超过 {MAX_ROOM_NAME_CHARS} 个字"
        )));
    }
    Ok(())
}

pub struct Engine {
    store: Store,
    /// 最新事件的 seq。写入提交后更新，SSE 连接靠它被唤醒。
    head: watch::Sender<i64>,
    /// 正在写的 Bot 消息。流式片段只改这里并广播，不逐片落库；
    /// 步骤变化和结束时才把整条消息写回数据库。
    drafts: Mutex<HashMap<MessageId, Message>>,
    live: broadcast::Sender<MessageDelta>,
    /// 节点结果要不要算进画像、免疫草稿和规则退休的统计。回放时关掉：考试的成败不是平时的成绩。
    learning: AtomicBool,
    /// 轨迹目录（`traces/`）：查轨迹时要从这里找对话轮次的轨迹（`rooms/<房间>/<消息>.jsonl`）。
    traces: Mutex<Option<std::path::PathBuf>>,
}

impl Engine {
    pub fn new(store: Store) -> Result<Self> {
        let head = store.read(events::head)?;
        store.write(|tx| versions::ensure_baseline(tx, "升级到带配置版本的核心前的配置"))?;
        Ok(Self {
            store,
            head: watch::Sender::new(head),
            drafts: Mutex::new(HashMap::new()),
            live: broadcast::Sender::new(LIVE_BUFFER),
            learning: AtomicBool::new(true),
            traces: Mutex::new(None),
        })
    }

    /// 节点结果要不要算进画像、免疫草稿和规则退休的统计。默认要；回放时关掉。
    pub fn set_learning(&self, enabled: bool) {
        self.learning.store(enabled, Ordering::Relaxed);
    }

    pub(crate) fn learning(&self) -> bool {
        self.learning.load(Ordering::Relaxed)
    }

    /// 全新的数据库里放一个默认 Bot 和一个默认房间，让界面打开就有东西。
    pub fn ensure_defaults(&self) -> Result<()> {
        let now = now_ms();
        let seq = self.store.write(|tx| {
            if bots::count(tx)? > 0 || rooms::count(tx)? > 0 {
                return Ok(None);
            }
            let bot = Bot {
                id: BotId::new(),
                name: team::DEFAULT_MASTER_NAME.into(),
                kind: BotKind::Assistant,
                tier: ModelTier::Mid,
                persona: String::new(),
                enabled: true,
                created_at: now,
                harness: Default::default(),
                harness_command: String::new(),
                is_master: true,
                role: "总管".into(),
                avatar_shape: "orb".into(),
                avatar_color: "obsidian".into(),
                avatar_image: String::new(),
            };
            bots::insert(tx, &bot)?;
            events::append(tx, None, EventKind::BotCreated, &to_json(&bot), now)?;

            let room = new_room("开发房间".into(), Some(bot.id), now);
            rooms::insert(tx, &room)?;
            let seq = events::append(
                tx,
                Some(&room.id),
                EventKind::RoomCreated,
                &to_json(&room),
                now,
            )?;
            versions::ensure_baseline(tx, "初始配置")?;
            Ok(Some(seq))
        })?;
        if let Some(seq) = seq {
            self.publish(seq);
        }
        Ok(())
    }

    pub fn list_rooms(&self) -> Result<Vec<Room>> {
        Ok(self.store.read(rooms::list)?)
    }

    pub fn list_bots(&self) -> Result<Vec<Bot>> {
        Ok(self.store.read(bots::list)?)
    }

    pub fn get_room(&self, id: &RoomId) -> Result<Room> {
        self.store
            .read(|c| rooms::get(c, id))?
            .ok_or_else(|| EngineError::NotFound("没有这个房间".into()))
    }

    pub fn get_bot(&self, id: &BotId) -> Result<Bot> {
        self.store
            .read(|c| bots::get(c, id))?
            .ok_or_else(|| EngineError::NotFound("没有这个 Bot".into()))
    }

    /// 新建房间（供已有内部测试与单 Bot 夹具使用的快捷方法；不自动塞 Bot）。
    pub fn create_room(&self, name: &str) -> Result<Room> {
        let name = name.trim();
        check_room_name(name)?;
        let now = now_ms();
        let (room, seq) = self.store.write(|tx| {
            let room = new_room(name.to_string(), None, now);
            rooms::insert(tx, &room)?;
            let seq = events::append(
                tx,
                Some(&room.id),
                EventKind::RoomCreated,
                &to_json(&room),
                now,
            )?;
            Ok((room, seq))
        })?;
        self.publish(seq);
        self.audit(
            Audit::user("room.created", format!("新建了房间「{}」", room.name)).room(&room.id),
        );
        Ok(room)
    }

    /// 新建房间：成员数硬性要求 2–6 个，不自动塞 Bot；如指定了入口 Bot，它必须是成员之一。
    pub fn create_room_with(&self, req: &sa_protocol::CreateRoomRequest) -> Result<Room> {
        let name = req.name.trim();
        check_room_name(name)?;
        let now = now_ms();
        let wanted_members = req.member_bot_ids.clone().unwrap_or_default();
        let wanted_host = req.host_bot_id.clone();
        let wanted_discussion = req.discussion;
        let (room, seq) = self.store.write(|tx| {
            let all_bots = bots::list(tx)?;
            let mut members: Vec<BotId> = Vec::new();
            for id in &wanted_members {
                if !all_bots.iter().any(|b| &b.id == id) {
                    return Ok(Err(EngineError::NotFound("指定的成员 Bot 不存在".into())));
                }
                if !members.contains(id) {
                    members.push(id.clone());
                }
            }
            // 1 个成员是和这个 Bot 的单聊；群聊要 2 到 6 个。
            if members.len() != 1
                && !(team::MIN_ROOM_MEMBERS..=team::MAX_ROOM_MEMBERS).contains(&members.len())
            {
                return Ok(Err(EngineError::Invalid(format!(
                    "房间成员数须为 1 个（单聊）或 {} 到 {} 个（群聊）",
                    team::MIN_ROOM_MEMBERS,
                    team::MAX_ROOM_MEMBERS
                ))));
            }
            let host = if let Some(ref h) = wanted_host {
                if !all_bots.iter().any(|b| &b.id == h) {
                    return Ok(Err(EngineError::NotFound("指定的主控 Bot 不存在".into())));
                }
                if !members.contains(h) {
                    return Ok(Err(EngineError::Invalid(
                        "入口 Bot 必须先是这个房间的成员".into(),
                    )));
                }
                Some(h.clone())
            } else {
                members.first().cloned()
            };
            let mut room = new_room(name.to_string(), host, now);
            room.member_bot_ids = members;
            if let Some(discussion) = wanted_discussion {
                room.discussion = discussion;
            }
            rooms::insert(tx, &room)?;
            let seq = events::append(
                tx,
                Some(&room.id),
                EventKind::RoomCreated,
                &to_json(&room),
                now,
            )?;
            Ok(Ok((room, seq)))
        })??;
        self.publish(seq);
        self.audit(
            Audit::user("room.created", format!("新建了房间「{}」", room.name)).room(&room.id),
        );
        Ok(room)
    }

    /// 删掉房间：级联删除房间下全部关联数据，保留 `events` / `audit` / `usage`，并追加落库的 `room.deleted` 事件。
    pub fn delete_room(&self, id: &RoomId) -> Result<()> {
        let now = now_ms();
        let (seq, name) = self.store.write(|tx| {
            let Some(room) = rooms::get(tx, id)? else {
                return Ok(Err(EngineError::NotFound("没有这个房间".into())));
            };
            rooms::delete(tx, id)?;
            let seq = events::append(
                tx,
                Some(id),
                EventKind::RoomDeleted,
                &to_json(&sa_protocol::RoomRef { id: id.clone() }),
                now,
            )?;
            Ok(Ok((seq, room.name)))
        })??;
        self.drafts
            .lock()
            .unwrap()
            .retain(|_, draft| &draft.room_id != id);
        self.publish(seq);
        self.audit(Audit::user("room.deleted", format!("删掉了房间「{name}」")).room(id));
        // 房间里的对话轮次轨迹跟着删掉，删掉的消息不能再被搜出来。
        if let Some(dir) = self.traces.lock().unwrap().clone() {
            let room_traces = dir.join("rooms").join(id.as_str());
            if let Err(error) = std::fs::remove_dir_all(&room_traces) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    tracing::warn!(path = %room_traces.display(), "房间的对话轨迹没删掉：{error}");
                }
            }
        }
        Ok(())
    }

    pub fn events_after(&self, cursor: i64, limit: u32) -> Result<Vec<Event>> {
        Ok(self.store.read(|c| events::list_after(c, cursor, limit))?)
    }

    /// 当前最新事件的 seq。
    pub fn event_head(&self) -> i64 {
        *self.head.borrow()
    }

    /// 订阅「有新事件」的通知；收到后用 [`Engine::events_after`] 取内容。
    pub fn subscribe(&self) -> watch::Receiver<i64> {
        self.head.subscribe()
    }

    /// 记录插件安装、状态变更或卸载事件（05-接口 第 4 节 `PluginUpdated`），唤醒全部 SSE 客户端。
    pub fn record_plugin_updated(&self, payload: &sa_protocol::PluginUpdatedEvent) -> Result<()> {
        let now = now_ms();
        let json = to_json(payload);
        let seq = self
            .store
            .write(|tx| events::append(tx, None, EventKind::PluginUpdated, &json, now))?;
        self.publish(seq);
        Ok(())
    }

    fn publish(&self, seq: i64) {
        // 通知发生在释放数据库锁之后，两个写入者的通知可能乱序，所以只前进不后退。
        self.head.send_if_modified(|head| {
            let advanced = seq > *head;
            if advanced {
                *head = seq;
            }
            advanced
        });
    }
}

fn new_room(name: String, host: Option<BotId>, now: Millis) -> Room {
    Room {
        discussion: Default::default(),
        rounds: sa_protocol::DEFAULT_ROUNDS,
        share: None,
        permission: Default::default(),
        id: RoomId::new(),
        name,
        member_bot_ids: host.iter().cloned().collect(),
        host_bot_id: host,
        created_at: now,
        updated_at: now,
    }
}

fn to_json<T: serde::Serialize>(value: &T) -> serde_json::Value {
    serde_json::to_value(value).expect("协议类型总能序列化成 JSON")
}

pub fn now_ms() -> Millis {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as Millis)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> Engine {
        Engine::new(Store::open_in_memory().unwrap()).unwrap()
    }

    #[test]
    fn ensure_defaults_seeds_once() {
        let engine = engine();
        engine.ensure_defaults().unwrap();
        engine.ensure_defaults().unwrap();

        let bots = engine.list_bots().unwrap();
        let rooms = engine.list_rooms().unwrap();
        assert_eq!(bots.len(), 1);
        assert_eq!(rooms.len(), 1);
        assert_eq!(rooms[0].host_bot_id.as_ref(), Some(&bots[0].id));
        assert_eq!(rooms[0].member_bot_ids, vec![bots[0].id.clone()]);
        assert_eq!(engine.event_head(), 2);
    }

    #[test]
    fn create_room_records_event_and_wakes_subscribers() {
        let engine = engine();
        engine.ensure_defaults().unwrap();
        let before = engine.event_head();
        let mut rx = engine.subscribe();
        rx.mark_unchanged();

        let room = engine.create_room("  个人助理  ").unwrap();
        assert_eq!(room.name, "个人助理");
        assert!(room.host_bot_id.is_none());
        assert!(room.member_bot_ids.is_empty());
        assert!(rx.has_changed().unwrap());

        let new_events = engine.events_after(before, 10).unwrap();
        assert_eq!(new_events.len(), 1);
        assert_eq!(new_events[0].kind, EventKind::RoomCreated);
        assert_eq!(new_events[0].room_id.as_ref(), Some(&room.id));
        assert_eq!(new_events[0].payload, to_json(&room));
        assert_eq!(engine.event_head(), new_events[0].seq);
    }

    #[test]
    fn create_room_without_bots_has_no_host() {
        let room = engine().create_room("空房间").unwrap();
        assert_eq!(room.host_bot_id, None);
        assert!(room.member_bot_ids.is_empty());
    }

    #[test]
    fn create_room_rejects_bad_names() {
        let engine = engine();
        assert!(matches!(
            engine.create_room("   "),
            Err(EngineError::Invalid(_))
        ));
        let long = "字".repeat(MAX_ROOM_NAME_CHARS + 1);
        assert!(matches!(
            engine.create_room(&long),
            Err(EngineError::Invalid(_))
        ));
        assert!(engine
            .create_room(&"字".repeat(MAX_ROOM_NAME_CHARS))
            .is_ok());
        assert_eq!(engine.event_head(), 1);
    }

    #[test]
    fn head_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.db");
        {
            let engine = Engine::new(Store::open(&path).unwrap()).unwrap();
            engine.ensure_defaults().unwrap();
        }
        let engine = Engine::new(Store::open(&path).unwrap()).unwrap();
        assert_eq!(engine.event_head(), 2);
        assert_eq!(engine.list_rooms().unwrap().len(), 1);
    }

    #[test]
    fn create_room_with_sets_members_host_and_discussion() {
        let engine = engine();
        let a = engine
            .create_bot("主控", sa_protocol::ModelTier::Strong, "")
            .unwrap();
        let b = engine
            .create_bot("前端专家", sa_protocol::ModelTier::Mid, "UI")
            .unwrap();

        let room = engine
            .create_room_with(&sa_protocol::CreateRoomRequest {
                name: "前端重构组".into(),
                member_bot_ids: Some(vec![b.id.clone(), a.id.clone(), b.id.clone()]),
                host_bot_id: Some(a.id.clone()),
                discussion: Some(sa_protocol::Discussion::Lead),
            })
            .unwrap();

        assert_eq!(room.name, "前端重构组");
        assert_eq!(room.member_bot_ids, vec![b.id.clone(), a.id.clone()]);
        assert_eq!(room.host_bot_id.as_ref(), Some(&a.id));
        assert_eq!(room.discussion, sa_protocol::Discussion::Lead);

        // 从存储回读也必须保持建房时的成员顺序，不能被 BotId 字典序打乱。
        let stored = engine.get_room(&room.id).unwrap();
        assert_eq!(stored.member_bot_ids, vec![b.id, a.id]);
    }

    #[test]
    fn create_room_with_allows_a_direct_chat_but_not_an_empty_or_oversized_group() {
        let engine = engine();
        let bots: Vec<_> = (0..7)
            .map(|i| {
                engine
                    .create_bot(&format!("b{i}"), sa_protocol::ModelTier::Mid, "")
                    .unwrap()
            })
            .collect();
        let req = |n: usize| sa_protocol::CreateRoomRequest {
            name: "r".into(),
            member_bot_ids: Some(bots[..n].iter().map(|b| b.id.clone()).collect()),
            host_bot_id: None,
            discussion: None,
        };
        let direct = engine.create_room_with(&req(1)).unwrap();
        assert_eq!(direct.member_bot_ids, vec![bots[0].id.clone()]);
        assert_eq!(direct.host_bot_id.as_ref(), Some(&bots[0].id));
        assert!(engine.create_room_with(&req(6)).is_ok());
        for n in [0, 7] {
            assert!(matches!(
                engine.create_room_with(&req(n)),
                Err(EngineError::Invalid(_))
            ));
        }
    }
}
