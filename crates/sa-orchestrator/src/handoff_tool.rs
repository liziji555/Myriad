//! 跨房间委派：`send_to_bot` 把活派给任意一个 Bot（在它的 1v1 房间里做），做完结果自动交回；
//! `read_team_activity` 让主控派活前先看看团队的忙闲。
//!
//! 这里还有委派的收尾：接手 Bot 的一轮结束时（见 `room::finished`）记下结果、往上汇报，
//! 人停下 Bot 或取消委派时级联取消子委派并停下正在做的 Bot。

use crate::room::db;
use crate::Shared;
use async_trait::async_trait;
use sa_engine::{EngineError, HandoffChange, HandoffFilter, NewHandoff, MAX_HANDOFF_PROMPT_CHARS};
use sa_protocol::{
    Bot, BotHandoff, BotId, BotWorkloadSnapshot, HandoffId, HandoffMode, HandoffState, MessageId,
    RoomId, TaskState,
};
use sa_tools::{Tool, ToolCtx, ToolError, ToolResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

/// 一轮是被人停下的时候，结果的结尾（和 `room::STOPPED` 一样）。
const STOPPED: &str = "被停下了";

pub(crate) struct SendToBotTool {
    pub shared: Arc<Shared>,
    pub room_id: RoomId,
    /// 谁在派活。
    pub from: Bot,
    /// 它这一轮的回复：委派记成在这条回复里派的。
    pub said_in: MessageId,
}

#[derive(Deserialize)]
struct SendInput {
    target_bot: String,
    message: String,
    #[serde(default)]
    wait: Option<bool>,
    #[serde(default)]
    room_id: Option<RoomId>,
}

#[async_trait]
impl Tool for SendToBotTool {
    fn name(&self) -> &'static str {
        "send_to_bot"
    }

    fn description(&self) -> String {
        "把一件活派给团队里任意一个 Bot（不用在同一个房间）：委派单会投进它的 1v1 房间（没有会自动建），它马上在那边独立开工。\
         这个工具不会等它做完：默认 wait=true，它做完后结果会自动作为【协作回报】回到这个房间并叫醒你，你再根据结果接着做；\
         同一轮派出的几件都做完才回报一次。wait=false 表示派出去就不管，做完不回报。\
         派完先简短告诉用户你派了什么，不要等待、不要催、不要重复派同一件事。\
         message 要写清楚目标、背景和交付要求，对方看不到你的对话。"
            .into()
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "target_bot": { "type": "string", "description": "接手的 Bot 的名字（或 ID）" },
                "message": { "type": "string", "description": "要它做的事：目标、背景、交付要求" },
                "wait": { "type": "boolean", "description": "做完是否把结果交回给你，默认 true" },
                "room_id": { "type": "string", "description": "可选：指定在哪个房间里做（它必须是成员）。不填就用它的 1v1 房间" }
            },
            "required": ["target_bot", "message"]
        })
    }

    fn title(&self, input: &Value) -> String {
        let name = input["target_bot"]
            .as_str()
            .unwrap_or("")
            .trim_start_matches('@');
        let message: String = input["message"]
            .as_str()
            .unwrap_or("")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let mut chars = message.chars();
        let mut short: String = chars.by_ref().take(40).collect();
        if chars.next().is_some() {
            short.push('…');
        }
        format!("委派 {name}：{short}")
    }

    /// 只是投一张委派单：接手的 Bot 要改文件、执行命令时照样要人批准。
    fn is_read_only(&self, _input: &Value) -> bool {
        true
    }

    async fn call(&self, input: Value, _ctx: &ToolCtx) -> ToolResult {
        let input: SendInput =
            serde_json::from_value(input).map_err(|e| ToolError(format!("参数不对：{e}")))?;
        let message = input.message.trim().to_string();
        if message.is_empty() {
            return Err(ToolError::new("message 是空的。要请它做什么，写清楚。"));
        }
        if message.chars().count() > MAX_HANDOFF_PROMPT_CHARS {
            return Err(ToolError(format!(
                "message 超过 {MAX_HANDOFF_PROMPT_CHARS} 个字。长的内容请写进文件，在 message 里告诉它去读哪个文件。"
            )));
        }
        if crate::budget::daily_exhausted(&self.shared).await {
            return Err(ToolError::new(
                "今天的花费到上限了，不能再派活。请直接把目前的情况告诉用户。",
            ));
        }
        let engine = self.shared.engine.clone();
        let bots = db(move || engine.list_bots())
            .await
            .map_err(|e| ToolError(format!("查不到团队成员：{e}")))?;
        let wanted = input.target_bot.trim().trim_start_matches('@');
        let target = bots
            .iter()
            .find(|bot| bot.id.as_str() == wanted)
            .or_else(|| {
                bots.iter()
                    .find(|bot| bot.name.to_lowercase() == wanted.to_lowercase())
            });
        let Some(target) = target else {
            let names: Vec<&str> = bots
                .iter()
                .filter(|bot| bot.enabled && bot.id != self.from.id)
                .map(|bot| bot.name.as_str())
                .collect();
            return Err(ToolError(format!(
                "团队里没有叫「{wanted}」的 Bot。可以派活的有：{}。",
                if names.is_empty() {
                    "（没有别的 Bot）".to_string()
                } else {
                    names.join("、")
                }
            )));
        };
        let mode = if input.wait.unwrap_or(true) {
            HandoffMode::Wait
        } else {
            HandoffMode::FireAndForget
        };
        let new = NewHandoff {
            from: self.from.id.clone(),
            to: target.id.clone(),
            origin_room: self.room_id.clone(),
            origin_message: Some(self.said_in.clone()),
            target_room: input.room_id,
            prompt: message,
            mode,
        };
        let engine = self.shared.engine.clone();
        let created = db(move || engine.create_handoff(new))
            .await
            .map_err(|e| ToolError(e.to_string()))?;
        self.shared.wake(&created.target_room.id);
        let where_ = if created.target_room.id == self.room_id {
            "就在这个房间里".to_string()
        } else {
            format!("在房间「{}」里", created.target_room.name)
        };
        let then = match mode {
            HandoffMode::Wait => "它做完后结果会自动回到这个房间并叫醒你（同一轮派出的都做完才回报一次）。现在不用等，也不要重复派；先简短告诉用户你派了什么活。",
            HandoffMode::FireAndForget => "这是不等结果的委派，它做完不会回报给你。",
        };
        Ok(format!(
            "已把活派给「{}」，{where_}开工（委派单 {}，协作树第 {} 层）。{then}",
            target.name, created.handoff.id, created.handoff.depth
        ))
    }
}

/// 主控看团队忙闲：每个 Bot 在哪说话、排队，手上有多少委派和任务；还有没结束的委派和最近结束的。
pub(crate) struct ReadTeamActivityTool {
    pub shared: Arc<Shared>,
}

#[derive(Serialize)]
struct HandoffLine {
    id: HandoffId,
    from: String,
    to: String,
    state: HandoffState,
    mode: HandoffMode,
    depth: u32,
    target_room: String,
    prompt: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    result: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    error: String,
    age_seconds: i64,
}

#[derive(Serialize)]
struct TeamActivity {
    bots: Vec<BotWorkloadSnapshot>,
    active_handoffs: Vec<HandoffLine>,
    recent_finished_handoffs: Vec<HandoffLine>,
    rooms: HashMap<RoomId, String>,
}

/// 最近结束的委派给这么多件。
const RECENT_FINISHED: usize = 8;

#[async_trait]
impl Tool for ReadTeamActivityTool {
    fn name(&self) -> &'static str {
        "read_team_activity"
    }

    fn description(&self) -> String {
        "看团队现在的忙闲：每个 Bot 正在哪些房间说话或排队、手上还有几件委派和任务，以及所有没结束的委派（谁派给谁、做到哪了）和最近结束的委派。\
         派活前先看一眼，避免把同一件事重复派出去，或者派给正忙的 Bot。"
            .into()
    }

    fn input_schema(&self) -> Value {
        json!({ "type": "object", "properties": {} })
    }

    fn title(&self, _input: &Value) -> String {
        "查看团队忙闲".into()
    }

    fn is_read_only(&self, _input: &Value) -> bool {
        true
    }

    fn is_concurrency_safe(&self, _input: &Value) -> bool {
        true
    }

    fn max_result_chars(&self) -> usize {
        16_000
    }

    async fn call(&self, _input: Value, _ctx: &ToolCtx) -> ToolResult {
        let activity = team_activity(&self.shared)
            .await
            .map_err(|e| ToolError(format!("查不到团队动态：{e}")))?;
        serde_json::to_string_pretty(&activity).map_err(|e| ToolError(e.to_string()))
    }
}

async fn team_activity(shared: &Arc<Shared>) -> Result<TeamActivity, EngineError> {
    let engine = shared.engine.clone();
    let (bots, rooms, handoffs, working) = db(move || {
        Ok((
            engine.list_bots()?,
            engine.list_rooms()?,
            engine.list_handoffs(&HandoffFilter {
                limit: Some(200),
                ..Default::default()
            })?,
            engine.tasks_in_state(TaskState::Working)?,
        ))
    })
    .await?;
    let mut speaking: HashMap<BotId, Vec<RoomId>> = HashMap::new();
    let mut queued: HashMap<BotId, Vec<RoomId>> = HashMap::new();
    for (room_id, handle) in shared.rooms.lock().unwrap().iter() {
        for bot_id in handle.link.running() {
            speaking.entry(bot_id).or_default().push(room_id.clone());
        }
        for bot_id in handle.link.episode().queued() {
            queued.entry(bot_id).or_default().push(room_id.clone());
        }
    }
    let open = |h: &&BotHandoff| !h.state.is_terminal();
    let snapshots = bots
        .iter()
        .map(|bot| BotWorkloadSnapshot {
            bot_id: bot.id.clone(),
            name: bot.name.clone(),
            role: bot.role.clone(),
            harness: bot.harness,
            enabled: bot.enabled,
            is_master: bot.is_master,
            speaking_rooms: speaking.remove(&bot.id).unwrap_or_default(),
            queued_rooms: queued.remove(&bot.id).unwrap_or_default(),
            handoffs_assigned: handoffs
                .iter()
                .filter(open)
                .filter(|h| h.to_bot_id == bot.id)
                .count() as u32,
            handoffs_delegated: handoffs
                .iter()
                .filter(open)
                .filter(|h| h.from_bot_id == bot.id)
                .count() as u32,
            working_tasks: working
                .iter()
                .filter(|task| task.owner_bot_id.as_ref() == Some(&bot.id))
                .count() as u32,
        })
        .collect();
    let names: HashMap<&BotId, &str> = bots.iter().map(|b| (&b.id, b.name.as_str())).collect();
    let room_names: HashMap<RoomId, String> =
        rooms.into_iter().map(|room| (room.id, room.name)).collect();
    let now = sa_engine::now_ms();
    let line = |h: &BotHandoff| HandoffLine {
        id: h.id.clone(),
        from: names
            .get(&h.from_bot_id)
            .copied()
            .unwrap_or("已删除的 Bot")
            .into(),
        to: names
            .get(&h.to_bot_id)
            .copied()
            .unwrap_or("已删除的 Bot")
            .into(),
        state: h.state,
        mode: h.mode,
        depth: h.depth,
        target_room: room_names
            .get(&h.target_room_id)
            .cloned()
            .unwrap_or_default(),
        prompt: h.prompt.chars().take(160).collect(),
        result: h.result_summary.chars().take(300).collect(),
        error: h.error.clone(),
        age_seconds: (now - h.created_at).max(0) / 1000,
    };
    let active_handoffs = handoffs.iter().filter(open).map(line).collect();
    let recent_finished_handoffs = handoffs
        .iter()
        .filter(|h| h.state.is_terminal())
        .take(RECENT_FINISHED)
        .map(line)
        .collect();
    Ok(TeamActivity {
        bots: snapshots,
        active_handoffs,
        recent_finished_handoffs,
        rooms: room_names,
    })
}

/// 叫醒汇报投进去的那些房间。
fn deliver(shared: &Arc<Shared>, change: &HandoffChange) {
    for report in &change.reports {
        shared.wake(&report.room_id);
    }
}

/// 取消一件委派和它下面的子委派，停下正在做它们的 Bot。`stop_self`：连这件本身的接手 Bot 也停下
/// （它的那一轮已经被停下时不用再停）。
pub(crate) async fn cancel(
    shared: &Arc<Shared>,
    id: &HandoffId,
    reason: &str,
    stop_self: bool,
) -> Result<HandoffChange, EngineError> {
    let engine = shared.engine.clone();
    let (id, reason) = (id.clone(), reason.to_string());
    let (before, change) = db(move || {
        let root = engine.get_handoff(&id)?.root_id;
        let before: HashMap<HandoffId, HandoffState> = engine
            .get_handoff_tree(&root)?
            .into_iter()
            .map(|h| (h.id, h.state))
            .collect();
        let change = engine.cancel_handoff_cascade(&id, &reason)?;
        Ok(((before, id), change))
    })
    .await?;
    let (before, id) = before;
    for handoff in &change.changed {
        // 在做的、在等子委派的（它那一轮可能还没说完）都停下；本来就结束了的不碰。
        let was_open = matches!(
            before.get(&handoff.id),
            Some(HandoffState::Running | HandoffState::Waiting)
        );
        if handoff.state == HandoffState::Cancelled && was_open && (stop_self || handoff.id != id) {
            shared.stop_bot(&handoff.target_room_id, &handoff.to_bot_id);
        }
    }
    deliver(shared, &change);
    Ok(change)
}

/// 人停下房间（或房间里的一个 Bot）：交给它们在这里做、还没做完的委派都取消。在后台做，不挡着停止。
pub(crate) fn cancel_open_in(shared: &Arc<Shared>, room_id: &RoomId, bot_id: Option<&BotId>) {
    let (shared, room_id, bot_id) = (shared.clone(), room_id.clone(), bot_id.cloned());
    tokio::spawn(async move {
        let engine = shared.engine.clone();
        let room = room_id.clone();
        let open = db(move || {
            engine.list_handoffs(&HandoffFilter {
                room_id: Some(room),
                active_only: true,
                limit: Some(1_000),
            })
        })
        .await;
        let open = match open {
            Ok(open) => open,
            Err(error) => {
                tracing::warn!(room = %room_id, "停下时查不到委派：{error}");
                return;
            }
        };
        for handoff in open.iter().filter(|h| {
            h.state == HandoffState::Running
                && h.target_room_id == room_id
                && bot_id.as_ref().is_none_or(|id| id == &h.to_bot_id)
        }) {
            if let Err(error) = cancel(&shared, &handoff.id, "接手的 Bot 被停下了", false).await
            {
                tracing::warn!(handoff = %handoff.id, "委派没取消成：{error}");
            }
        }
    });
}

/// 接手 Bot 在这个房间里的一轮结束了：`open` 是交给它、还没结束的委派，以及这一轮它有没有看到要看的那条。
///
/// - 被人停下：它在这里正在做（或排着）的委派都取消，子委派跟着取消。
/// - 看到了：还有子委派没做完就等；否则按这一轮的结果记成做完或失败，往上汇报。
/// - 没看到：还没轮到，不动。
pub(crate) async fn settle(
    shared: &Arc<Shared>,
    open: Vec<(BotHandoff, bool)>,
    reply: Option<MessageId>,
    result: &Result<(), String>,
) {
    if open.is_empty() {
        return;
    }
    let stopped = matches!(result, Err(error) if error.ends_with(STOPPED));
    if stopped {
        for (handoff, _) in open {
            // 在等子委派的：子委派是这一轮刚派的（人停下的正是这件事）才取消，更早那轮的接着等。
            let dispatched_now = handoff.state == HandoffState::Waiting
                && match &reply {
                    Some(reply) => {
                        let (engine, root) = (shared.engine.clone(), handoff.root_id.clone());
                        db(move || engine.get_handoff_tree(&root))
                            .await
                            .unwrap_or_default()
                            .iter()
                            .any(|child| {
                                child.parent_handoff_id.as_ref() == Some(&handoff.id)
                                    && child.origin_message_id.as_ref() == Some(reply)
                            })
                    }
                    None => false,
                };
            if handoff.state != HandoffState::Running && !dispatched_now {
                continue;
            }
            if let Err(error) = cancel(shared, &handoff.id, "接手的 Bot 被停下了", false).await
            {
                tracing::warn!(handoff = %handoff.id, "委派没取消成：{error}");
            }
        }
        return;
    }
    let engine = shared.engine.clone();
    let message = match reply {
        Some(id) => db(move || engine.get_message(&id)).await.ok().flatten(),
        None => None,
    };
    let summary = message
        .as_ref()
        .map(|m| m.content.trim().to_string())
        .unwrap_or_default();
    let error = match result {
        Ok(()) => String::new(),
        Err(error) => message
            .as_ref()
            .and_then(|m| m.error.clone())
            .unwrap_or_else(|| error.clone()),
    };
    for (handoff, seen) in open {
        if !seen || handoff.state != HandoffState::Running {
            continue;
        }
        let engine = shared.engine.clone();
        let (summary, error, failed) = (summary.clone(), error.clone(), result.is_err());
        let changed = db(move || {
            let state = if engine.has_open_waited_children(&handoff.id)? {
                HandoffState::Waiting
            } else if failed {
                HandoffState::Failed
            } else {
                HandoffState::Done
            };
            engine.update_handoff_state(&handoff.id, state, &summary, &error)
        })
        .await;
        match changed {
            Ok(change) => deliver(shared, &change),
            Err(error) => tracing::warn!("委派的结果没记上：{error}"),
        }
    }
}

/// 启动时：上次中断的委派记成失败往上汇报。返回要叫醒的房间。
pub(crate) fn recover(shared: &Arc<Shared>) -> Result<Vec<RoomId>, EngineError> {
    let change = shared.engine.recover_handoffs()?;
    Ok(change.reports.into_iter().map(|m| m.room_id).collect())
}
