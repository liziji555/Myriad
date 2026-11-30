//! 跨房间派活：`send_to_bot` 把一件事交给另一个 Bot，在它自己的房间里做；做完，结果自动送回派活的房间，
//! 派活的 Bot 被叫起来接着处理。派出去的活还能再往下派，结果一级一级送回来。
//!
//! 规矩（不派给自己、不绕圈、最多几级、同时最多几个）在 `sa_engine::handoffs`，这里管送话、收结果和叫醒房间。

use crate::room::db;
use crate::{Orchestrator, OrchestratorError, Shared};
use async_trait::async_trait;
use sa_engine::{Engine, EngineError, HandoffFilter, HandoffPatch, NewHandoff};
use sa_protocol::{
    Bot, BotId, Handoff, HandoffId, HandoffMode, HandoffState, Message, MessageId, MessageKind,
    MessageState, RoomId, Sender,
};
use sa_tools::{Tool, ToolCtx, ToolError, ToolResult};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

/// 派来的活那句话的标题结尾。
const TASK_TITLE: &str = "派来的活";
/// 回报那句话的标题结尾。
const REPORT_TITLE: &str = "的回报";

/// 收结果时要串着做的事共用这一把锁：「下级有了结果、给上级送回报」和「上级这一轮说完、看自己的活算不算做完」
/// 不能交错，否则上级可能在回报送到之前就被当成做完了。
/// 里面记着已经回报过的批次（按派活的那条回复），同一批不回报两次。
static SETTLING: Mutex<Option<HashSet<MessageId>>> = Mutex::new(None);

struct Settling(std::sync::MutexGuard<'static, Option<HashSet<MessageId>>>);

fn settling() -> Settling {
    let mut guard = SETTLING.lock().unwrap_or_else(|e| e.into_inner());
    guard.get_or_insert_with(HashSet::new);
    Settling(guard)
}

impl Settling {
    /// 这一批是不是第一次回报。
    fn first_report(&mut self, batch: &MessageId) -> bool {
        self.0
            .as_mut()
            .is_some_and(|seen| seen.insert(batch.clone()))
    }
}

/// 一轮是怎么结束的。
pub(crate) enum End {
    /// 说完了，这是它说的话。
    Done(String),
    Failed(String),
    /// 人点了停止。
    Stopped,
}

/// 收完结果之后还要做的事。
#[derive(Default)]
pub(crate) struct Followup {
    /// 有新话要接的房间。
    pub wake: Vec<RoomId>,
    /// 活被取消了，要停下的 Bot。
    pub stop: Vec<(RoomId, BotId)>,
}

impl Followup {
    pub(crate) fn run(self, shared: &Arc<Shared>) {
        for (room, bot) in &self.stop {
            crate::stop_bot_in(shared, room, bot);
        }
        for room in &self.wake {
            crate::wake_room(shared, room);
        }
    }
}

fn open_in(engine: &Engine, room: &RoomId) -> Result<Vec<Handoff>, EngineError> {
    engine.list_handoffs(&HandoffFilter {
        room_id: Some(room.clone()),
        active_only: true,
        limit: None,
    })
}

/// 这条回复是在做哪件派来的活：它开口之前已经送到的里面最新的一件。
/// 开口之后才送到的它还没看，不能算。
fn current(
    engine: &Engine,
    room: &RoomId,
    bot: &BotId,
    said_in: &MessageId,
) -> Result<Option<Handoff>, EngineError> {
    let Some(reply) = engine.find_message(said_in)? else {
        return Ok(None);
    };
    for handoff in open_in(engine, room)?.into_iter().rev() {
        if &handoff.target_room_id != room || &handoff.to_bot_id != bot {
            continue;
        }
        let delivered = match &handoff.target_message_id {
            Some(id) => engine.find_message(id)?,
            None => None,
        };
        if delivered.is_some_and(|delivered| delivered.seq < reply.seq) {
            return Ok(Some(handoff));
        }
    }
    Ok(None)
}

fn name_of(engine: &Engine, bot: &BotId) -> String {
    engine
        .get_bot(bot)
        .map_or_else(|_| "一个已经删掉的 Bot".into(), |bot| bot.name)
}

/// 一件要等结果的活有了结果：和它一起派出去的都有结果了，就把回报送回派活的房间。
/// 派活的那条回复还没写完时不回报（它可能还要再派）：等它写完，见 [`report_batches_of`]。
fn report(
    lock: &mut Settling,
    engine: &Engine,
    handoff: &Handoff,
    next: &mut Followup,
) -> Result<(), EngineError> {
    if handoff.mode != HandoffMode::Wait {
        return Ok(());
    }
    if let Some(parent) = &handoff.parent_handoff_id {
        // 上一级自己已经结束（多半是被取消了）：没有人等这份回报。
        if engine.get_handoff(parent)?.state.is_terminal() {
            return Ok(());
        }
    }
    let batch = engine.handoff_wait_siblings(handoff)?;
    if batch.iter().any(|one| !one.state.is_terminal()) {
        return Ok(());
    }
    if let Some(said_in) = &handoff.origin_message_id {
        let writing = engine
            .find_message(said_in)?
            .is_some_and(|reply| reply.state == MessageState::Streaming);
        if writing || !lock.first_report(said_in) {
            return Ok(());
        }
    }
    let mut names: Vec<String> = vec![];
    let mut body = String::new();
    for one in &batch {
        let name = name_of(engine, &one.to_bot_id);
        let (verdict, text) = match one.state {
            HandoffState::Done => ("做完了", one.result_summary.as_str()),
            HandoffState::Failed => ("没做成", one.error.as_str()),
            _ => ("被取消了", one.error.as_str()),
        };
        // 人在协作图里取消的没有另外的原因：说清楚是人取消的，不是出了错。
        let text = if text.trim().is_empty() && one.state == HandoffState::Cancelled {
            "用户取消了这件活，不是出错。要不要重派，先问用户。"
        } else {
            text
        };
        if !body.is_empty() {
            body.push_str("\n\n");
        }
        body.push_str(&format!("{name}（{verdict}）：\n{}", text.trim()));
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let title = format!("{}{REPORT_TITLE}", names.join("、"));
    engine.post_handoff_message(
        &handoff.origin_room_id,
        &handoff.from_bot_id,
        &title,
        body.trim_end(),
    )?;
    next.wake.push(handoff.origin_room_id.clone());
    Ok(())
}

/// 一条回复写完了：它派出去的活要是在它写的时候就都有了结果，现在回报。
fn report_batches_of(
    lock: &mut Settling,
    engine: &Engine,
    room: &RoomId,
    said_in: &MessageId,
    next: &mut Followup,
) -> Result<(), EngineError> {
    let sent = engine.list_handoffs(&HandoffFilter {
        room_id: Some(room.clone()),
        active_only: false,
        limit: Some(200),
    })?;
    let first = sent.iter().find(|h| {
        h.origin_message_id.as_ref() == Some(said_in)
            && h.mode == HandoffMode::Wait
            && h.state.is_terminal()
    });
    match first {
        Some(first) => report(lock, engine, first, next),
        None => Ok(()),
    }
}

/// 这件活不做了（取消，或者重启时收掉）：送去的那句话撤掉，对方还没看的话就不会再看到。
fn retract(engine: &Engine, handoff: &Handoff) {
    if let Some(id) = &handoff.target_message_id {
        if let Err(error) = engine.retract_handoff_message(id) {
            tracing::warn!(handoff = %handoff.id, "派活的话没撤掉：{error}");
        }
    }
}

/// 取消一件活连同它下面还没结果的。只有正在做的 Bot 要停下；在等下级的那些没有在说话，
/// 停它们会误伤它们手上别的事。
fn cancel_tree(
    engine: &Engine,
    id: &HandoffId,
    next: &mut Followup,
) -> Result<Vec<Handoff>, EngineError> {
    let top = engine.get_handoff(id)?;
    let before: HashMap<HandoffId, HandoffState> = engine
        .get_handoff_tree(&top.root_id)?
        .into_iter()
        .map(|h| (h.id, h.state))
        .collect();
    let cancelled = engine.cancel_handoff_cascade(id)?;
    for gone in &cancelled {
        retract(engine, gone);
        if before.get(&gone.id) == Some(&HandoffState::Running) {
            next.stop
                .push((gone.target_room_id.clone(), gone.to_bot_id.clone()));
        }
    }
    Ok(cancelled)
}

/// 取消这件活下面还没结果的活（它自己不动）。
fn cancel_below(
    engine: &Engine,
    handoff: &Handoff,
    next: &mut Followup,
) -> Result<(), EngineError> {
    for child in engine.get_handoff_tree(&handoff.root_id)? {
        if child.parent_handoff_id.as_ref() == Some(&handoff.id) && !child.state.is_terminal() {
            cancel_tree(engine, &child.id, next)?;
        }
    }
    Ok(())
}

/// 一个 Bot 在房间里说完了一轮：它手上派来的活算有了结果，回报往上送。
///
/// `cursor` 是它看到了房间里的哪一条；`None` 表示这一轮根本没开始成。
/// 它还在等自己派出去的活（`waiting`）时不算做完：回报送到后它会再说一轮。
/// 被人停下时不一样：在等的也一起取消，下级不再回来把它叫醒。
fn settle(
    lock: &mut Settling,
    engine: &Engine,
    room: &RoomId,
    bot: &BotId,
    cursor: Option<i64>,
    end: End,
    next: &mut Followup,
) -> Result<(), EngineError> {
    let stopped = matches!(end, End::Stopped);
    let open: Vec<Handoff> = open_in(engine, room)?
        .into_iter()
        .filter(|h| {
            &h.target_room_id == room
                && &h.to_bot_id == bot
                && (h.state == HandoffState::Running
                    || (stopped && h.state == HandoffState::Waiting))
        })
        .collect();
    if open.is_empty() {
        return Ok(());
    }
    if let (Some(cursor), false) = (cursor, stopped) {
        // 还有派活的话（新的活、下级的回报）没看：它会再说一轮，到那时再算。
        let unread = engine.user_messages_after(room, cursor)?.iter().any(|m| {
            m.kind == MessageKind::Handoff
                && m.state == MessageState::Complete
                && m.mentions.first() == Some(bot)
        });
        if unread {
            return Ok(());
        }
    }
    for handoff in open {
        let patch = match &end {
            End::Done(text) => HandoffPatch {
                state: Some(HandoffState::Done),
                result_summary: Some(if text.trim().is_empty() {
                    "（它做完了，没有留话）".into()
                } else {
                    text.clone()
                }),
                ..HandoffPatch::default()
            },
            End::Failed(reason) => HandoffPatch {
                state: Some(HandoffState::Failed),
                error: Some(reason.clone()),
                ..HandoffPatch::default()
            },
            End::Stopped => HandoffPatch {
                state: Some(HandoffState::Cancelled),
                error: Some("有人在它的房间里点了停止".into()),
                ..HandoffPatch::default()
            },
        };
        if !matches!(end, End::Done(_)) {
            cancel_below(engine, &handoff, next)?;
        }
        let handoff = engine.update_handoff(&handoff.id, patch)?;
        if stopped {
            retract(engine, &handoff);
        }
        report(lock, engine, &handoff, next)?;
    }
    Ok(())
}

/// 房间里一条道结束之后调用：这一轮派出去的活该回报的回报，它手上派来的活收结果。
pub(crate) async fn turn_ended(
    shared: &Arc<Shared>,
    room: &RoomId,
    bot: &BotId,
    cursor: i64,
    reply: Option<&MessageId>,
    result: &Result<(), String>,
) {
    let engine = shared.engine.clone();
    let (room_id, bot_id, reply) = (room.clone(), bot.clone(), reply.cloned());
    let failure = result.as_ref().err().cloned();
    let stopping = shared.shutdown.is_cancelled();
    let done = db(move || {
        let mut lock = settling();
        let mut next = Followup::default();
        let (cursor, end) = match reply {
            // 没写出回复：没有要答的就不算；出了错（模型没配好之类）算没做成。
            None => match failure {
                Some(reason) if !stopping => (None, End::Failed(reason)),
                _ => return Ok(next),
            },
            Some(reply) => {
                let message = engine.find_message(&reply)?;
                if message
                    .as_ref()
                    .is_none_or(|m| m.state != MessageState::Streaming)
                {
                    report_batches_of(&mut lock, &engine, &room_id, &reply, &mut next)?;
                }
                let end = match message {
                    // 它决定不说话，回复撤掉了。
                    None => End::Done(String::new()),
                    Some(message) => match message.state {
                        MessageState::Complete => End::Done(message.content),
                        MessageState::Cancelled => End::Stopped,
                        MessageState::Failed => End::Failed(
                            message
                                .error
                                .unwrap_or_else(|| "它的回复没有正常结束".into()),
                        ),
                        // 服务在关：重启时再收（见 resume_handoffs）。
                        MessageState::Interrupted | MessageState::Streaming => return Ok(next),
                    },
                };
                (Some(cursor), end)
            }
        };
        settle(
            &mut lock, &engine, &room_id, &bot_id, cursor, end, &mut next,
        )?;
        Ok(next)
    })
    .await;
    match done {
        Ok(next) => next.run(shared),
        Err(error) => tracing::warn!(room = %room, "派来的活没收上结果：{error}"),
    }
}

/// 派活的话交给 Bot 时的样子。`content` 是「标题、空行、正文」。
pub(crate) fn input(content: &str) -> String {
    let (title, body) = content.split_once("\n\n").unwrap_or(("", content));
    let hint = if title.ends_with(REPORT_TITLE) {
        "这是你派出去的活的结果，不是用户刚说的话。据此决定下一步：还要做的接着做或再派，都齐了就汇总作答。"
    } else {
        "这是团队里别的 Bot 派给你的活，不是用户刚说的话。做完后把结果直接写在回复里：这条回复会自动送回给派活的 Bot，不用另外通知它。"
    };
    format!("【{title}】\n{body}\n\n（{hint}）")
}

pub(crate) struct SendToBotTool {
    pub shared: Arc<Shared>,
    pub room_id: RoomId,
    /// 谁在派。
    pub from: Bot,
    /// 它这一轮的回复：同一条回复里派出去的活算一批，都有结果了一起回报。
    pub said_in: MessageId,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct SendInput {
    bot: String,
    message: String,
    #[serde(default = "yes")]
    wait: bool,
}

#[async_trait]
impl Tool for SendToBotTool {
    fn name(&self) -> &'static str {
        "send_to_bot"
    }

    fn description(&self) -> String {
        "把一件事派给团队里的另一个 Bot（不用和你在同一个房间）。它在自己的房间里做，\
         做完后结果会自动送回这里，你会被叫起来接着处理，所以派完不要等、不要替它做、也不要再派一次去催。\
         一条回复里可以派给几个 Bot，它们同时做，都有结果了一起送回来。\
         message 要写清楚做什么、做到什么算完、需要的背景：对方看不到这个房间里的对话。\
         wait=false 表示只是通知它去做，不需要结果。同一个房间里的 Bot 请用 ask_bot。"
            .into()
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "bot": { "type": "string", "description": "对方的名字或 id" },
                "message": { "type": "string", "description": "要它做的事" },
                "wait": { "type": "boolean", "description": "要不要它的结果，默认 true" }
            },
            "required": ["bot", "message"]
        })
    }

    fn title(&self, input: &Value) -> String {
        let name = input["bot"].as_str().unwrap_or("").trim_start_matches('@');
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
        format!("派给 {name}：{short}")
    }

    /// 只是往对方的房间里放一句话；对方动手时照它自己房间的权限来。
    fn is_read_only(&self, _input: &Value) -> bool {
        true
    }

    async fn call(&self, input: Value, _ctx: &ToolCtx) -> ToolResult {
        let input: SendInput =
            serde_json::from_value(input).map_err(|e| ToolError(format!("参数不对：{e}")))?;
        let prompt = input.message.trim().to_string();
        if prompt.is_empty() {
            return Err(ToolError::new("message 是空的。要它做什么，写清楚。"));
        }
        let wanted = input.bot.trim().trim_start_matches('@').to_lowercase();
        let wait = input.wait;
        let engine = self.shared.engine.clone();
        let (room_id, from, said_in) = (
            self.room_id.clone(),
            self.from.clone(),
            self.said_in.clone(),
        );
        self.shared.handoffs_live.store(true, Ordering::SeqCst);
        let sent = db(move || send(&engine, &room_id, &from, &said_in, &wanted, prompt, wait))
            .await
            .map_err(|error| ToolError(error.to_string()))?;
        let (handoff, name) = sent.map_err(ToolError)?;
        crate::wake_room(&self.shared, &handoff.target_room_id);
        Ok(if wait {
            format!(
                "已经派给 {name}（{}），它在自己的房间里开始了。做完后结果会自动送回这里，你会被叫起来。\
                 现在不用等：没有别的要派、要做的，就告诉用户已经派给谁、在做什么，然后结束这一轮。",
                handoff.id
            )
        } else {
            format!("已经通知 {name}（{}）去做，不会有回报。", handoff.id)
        })
    }
}

/// 记下这件活，把话送进对方的房间。里层的 `Err` 是说给派活的 Bot 听的原因。
fn send(
    engine: &Engine,
    room: &RoomId,
    from: &Bot,
    said_in: &MessageId,
    wanted: &str,
    prompt: String,
    wait: bool,
) -> Result<Result<(Handoff, String), String>, EngineError> {
    let bots = engine.list_bots()?;
    let found = bots.iter().find(|bot| {
        bot.id.as_str().eq_ignore_ascii_case(wanted) || bot.name.to_lowercase() == wanted
    });
    let Some(target) = found else {
        let names: Vec<&str> = bots
            .iter()
            .filter(|bot| bot.enabled && bot.id != from.id)
            .map(|bot| bot.name.as_str())
            .collect();
        return Ok(Err(if names.is_empty() {
            "团队里没有别的 Bot 可以派。".into()
        } else {
            format!(
                "没有叫「{wanted}」的 Bot。可以派的有：{}。",
                names.join("、")
            )
        }));
    };
    if target.id == from.id {
        return Ok(Err("不能派给自己。".into()));
    }
    let parent = current(engine, room, &from.id, said_in)?;
    let target_room = match engine.solo_room(&target.id) {
        Ok(target_room) => target_room,
        Err(error) => return Ok(Err(format!("{} 的房间没建成：{error}", target.name))),
    };
    let created = engine.create_handoff(NewHandoff {
        parent: parent.map(|parent| parent.id),
        origin_room_id: room.clone(),
        target_room_id: target_room.id.clone(),
        from_bot_id: from.id.clone(),
        to_bot_id: target.id.clone(),
        origin_message_id: Some(said_in.clone()),
        prompt: prompt.clone(),
        mode: if wait {
            HandoffMode::Wait
        } else {
            HandoffMode::FireAndForget
        },
    });
    let handoff = match created {
        Ok(handoff) => handoff,
        // 规矩不让派（绕圈、太深、太多）：原因直接说给它听。
        Err(EngineError::Invalid(reason) | EngineError::NotFound(reason)) => {
            return Ok(Err(reason))
        }
        Err(error) => return Err(error),
    };
    let title = format!("{} {TASK_TITLE}", from.name);
    let posted = match engine.post_handoff_message(&target_room.id, &target.id, &title, &prompt) {
        Ok(posted) => posted,
        Err(error) => {
            // 话没送到：这件活不能一直挂着。
            let _lock = settling();
            engine.update_handoff(
                &handoff.id,
                HandoffPatch {
                    state: Some(HandoffState::Failed),
                    error: Some(format!("话没送到：{error}")),
                    ..HandoffPatch::default()
                },
            )?;
            return Ok(Err(format!("话没送到 {} 的房间：{error}", target.name)));
        }
    };
    let handoff = engine.update_handoff(
        &handoff.id,
        HandoffPatch {
            target_message_id: Some(posted.id),
            ..HandoffPatch::default()
        },
    )?;
    Ok(Ok((handoff, target.name.clone())))
}

/// `read_team_activity`：团队里每个 Bot 手上有什么活，最近做完了什么。
pub(crate) struct TeamActivityTool {
    pub shared: Arc<Shared>,
}

fn short(text: &str, most: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = flat.chars();
    let mut out: String = chars.by_ref().take(most).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

#[async_trait]
impl Tool for TeamActivityTool {
    fn name(&self) -> &'static str {
        "read_team_activity"
    }

    fn description(&self) -> String {
        "看团队里每个 Bot 现在手上有什么派来的活、谁在等谁，以及最近几件有了结果的活。\
         派活之前想知道谁有空、派出去的活到哪一步了，用它。"
            .into()
    }

    fn input_schema(&self) -> Value {
        json!({ "type": "object", "properties": {} })
    }

    fn title(&self, _input: &Value) -> String {
        "看团队在忙什么".into()
    }

    fn is_read_only(&self, _input: &Value) -> bool {
        true
    }

    async fn call(&self, _input: Value, _ctx: &ToolCtx) -> ToolResult {
        let engine = self.shared.engine.clone();
        db(move || {
            let bots = engine.list_bots()?;
            let name = |id: &BotId| {
                bots.iter()
                    .find(|bot| &bot.id == id)
                    .map_or("已删掉的 Bot", |bot| bot.name.as_str())
            };
            let all = engine.list_handoffs(&HandoffFilter {
                room_id: None,
                active_only: false,
                limit: Some(200),
            })?;
            let mut out = String::from("团队成员：\n");
            for bot in &bots {
                let mine: Vec<&Handoff> = all
                    .iter()
                    .filter(|h| h.to_bot_id == bot.id && !h.state.is_terminal())
                    .collect();
                let role = if bot.role.is_empty() { "" } else { &bot.role };
                let status = if !bot.enabled {
                    "停用".to_string()
                } else if mine.is_empty() {
                    "手上没有派来的活".to_string()
                } else {
                    format!("手上 {} 件", mine.len())
                };
                out.push_str(&format!(
                    "- {}{}{}：{status}\n",
                    bot.name,
                    if bot.is_master { "（主控）" } else { "" },
                    if role.is_empty() {
                        String::new()
                    } else {
                        format!("，{role}")
                    },
                ));
                for h in mine {
                    let state = match h.state {
                        HandoffState::Waiting => "在等它派出去的活",
                        _ => "在做",
                    };
                    out.push_str(&format!(
                        "  · {}（{} 派的，{state}）：{}\n",
                        h.id,
                        name(&h.from_bot_id),
                        short(&h.prompt, 60)
                    ));
                }
            }
            let finished: Vec<&Handoff> = all
                .iter()
                .rev()
                .filter(|h| h.state.is_terminal())
                .take(8)
                .collect();
            if !finished.is_empty() {
                out.push_str("\n最近有结果的活：\n");
                for h in finished {
                    let (state, text) = match h.state {
                        HandoffState::Done => ("做完了", &h.result_summary),
                        HandoffState::Failed => ("没做成", &h.error),
                        _ => ("取消了", &h.error),
                    };
                    out.push_str(&format!(
                        "- {} → {}（{state}）：{}；结果：{}\n",
                        name(&h.from_bot_id),
                        name(&h.to_bot_id),
                        short(&h.prompt, 40),
                        short(text, 80)
                    ));
                }
            }
            Ok(out)
        })
        .await
        .map_err(|error| ToolError(format!("查不到团队的情况：{error}")))
    }
}

impl Orchestrator {
    /// 派出去的活。`room_id` 只看和这个房间有关的，`active_only` 只看还没结果的。
    pub async fn list_handoffs(
        &self,
        filter: HandoffFilter,
    ) -> Result<Vec<Handoff>, OrchestratorError> {
        let engine = self.shared.engine.clone();
        Ok(db(move || engine.list_handoffs(&filter)).await?)
    }

    /// 取消一件派出去的活，连同它下面还没结果的：正在做的 Bot 停下，上一级收到「被取消了」的回报。
    /// 返回被取消的那几件。
    pub async fn cancel_handoff(&self, id: &HandoffId) -> Result<Vec<Handoff>, OrchestratorError> {
        self.shared.handoffs_live.store(true, Ordering::SeqCst);
        let engine = self.shared.engine.clone();
        let id = id.clone();
        let (cancelled, next) = db(move || {
            let mut lock = settling();
            let mut next = Followup::default();
            let cancelled = cancel_tree(&engine, &id, &mut next)?;
            if let Some(top) = cancelled.iter().find(|gone| gone.id == id) {
                report(&mut lock, &engine, top, &mut next)?;
            }
            Ok((cancelled, next))
        })
        .await?;
        next.run(&self.shared);
        Ok(cancelled)
    }

    /// 启动时调用：上次退出时做到一半的活不重做（那一轮可能已经动过手了），记成没做成并往上回报；
    /// 那一轮其实已经说完、只是没来得及收的，按它说的收；
    /// 话已经送到、对方还没开始的照常做（房间由 [`Orchestrator::resume_rooms`] 叫醒）。
    /// 返回收掉了几件。
    pub fn resume_handoffs(&self) -> Result<usize, EngineError> {
        let engine = &self.shared.engine;
        let mut lock = settling();
        let mut open = engine.list_handoffs(&HandoffFilter {
            room_id: None,
            active_only: true,
            limit: None,
        })?;
        if !open.is_empty() {
            self.shared.handoffs_live.store(true, Ordering::SeqCst);
        }
        // 从最下面一级开始：下级收掉后回报送给上一级，上一级的房间醒来接着处理。
        open.sort_by_key(|a| std::cmp::Reverse(a.depth));
        let mut next = Followup::default();
        let mut closed = 0;
        for handoff in open {
            let handoff = engine.get_handoff(&handoff.id)?;
            if handoff.state != HandoffState::Running {
                continue;
            }
            let patch = match left_off(engine, &handoff)? {
                LeftOff::NotStarted => continue,
                LeftOff::Said(text) => HandoffPatch {
                    state: Some(HandoffState::Done),
                    result_summary: Some(text),
                    ..HandoffPatch::default()
                },
                LeftOff::Broken(reason) => {
                    cancel_below(engine, &handoff, &mut next)?;
                    retract(engine, &handoff);
                    HandoffPatch {
                        state: Some(HandoffState::Failed),
                        error: Some(reason.into()),
                        ..HandoffPatch::default()
                    }
                }
            };
            let handoff = engine.update_handoff(&handoff.id, patch)?;
            report(&mut lock, engine, &handoff, &mut next)?;
            closed += 1;
        }
        drop(lock);
        next.run(&self.shared);
        Ok(closed)
    }
}

/// 上次退出时，一件还在做的活停在了哪里。
enum LeftOff {
    /// 对方还没开始：重启后照常做。
    NotStarted,
    /// 对方那一轮已经说完，只是没来得及收结果。
    Said(String),
    /// 断在半路。
    Broken(&'static str),
}

fn left_off(engine: &Engine, handoff: &Handoff) -> Result<LeftOff, EngineError> {
    let delivered = match &handoff.target_message_id {
        Some(id) => engine.find_message(id)?,
        None => None,
    };
    let Some(delivered) = delivered else {
        return Ok(LeftOff::Broken("服务重启之前，这件活还没送到对方的房间"));
    };
    let room = engine.messages_after(&handoff.target_room_id, 0)?;
    let for_it = |m: &&Message| {
        m.kind == MessageKind::Handoff
            && m.state == MessageState::Complete
            && m.mentions.first() == Some(&handoff.to_bot_id)
    };
    // 最后一句交给它的派活的话：这件活本身，或者下级的回报。
    let last = room
        .iter()
        .filter(|m| m.seq >= delivered.seq)
        .rfind(for_it)
        .unwrap_or(&delivered);
    let its =
        |m: &&Message| matches!(&m.sender, Sender::Bot { bot_id } if bot_id == &handoff.to_bot_id);
    if let Some(reply) = room.iter().filter(|m| m.seq > last.seq).rfind(its) {
        return Ok(match reply.state {
            MessageState::Complete => LeftOff::Said(reply.content.clone()),
            _ => LeftOff::Broken("做到一半时服务重启了，没有做完"),
        });
    }
    // 那句话送到时它正在说别的、说到一半断了：它可能已经在那一轮里看到这句话，重启后不会再看一遍。
    let overlapped = room.iter().filter(its).any(|reply| {
        reply.seq < last.seq
            && reply.state == MessageState::Interrupted
            && reply.updated_at >= last.created_at
    });
    Ok(if overlapped {
        LeftOff::Broken("做到一半时服务重启了，没有做完")
    } else {
        LeftOff::NotStarted
    })
}
