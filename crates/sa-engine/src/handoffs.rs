//! 跨房间委派（`send_to_bot`）：一件委派是协作树上的一个节点。
//!
//! 派活时把委派单投进接手 Bot 的房间（默认它的 1v1 房间）；接手方做完（或失败、被取消），
//! 同一批要等结果的兄弟节点都结束了，就把一份汇报投回发起方的房间叫醒它。
//! 发起方本身也在处理上级委派时，它的这件委派先变成「等子任务」，结果交回来后再接着做，
//! 做完再往上汇报，一直冒泡到根。

use crate::messages::add_message;
use crate::{new_room, now_ms, to_json, Engine, EngineError, Result};
use sa_protocol::{
    Bot, BotHandoff, BotId, EventKind, HandoffId, HandoffMode, HandoffState, Message, MessageId,
    MessageKind, MessageState, Room, RoomId, Sender,
};
use sa_store::{bots, events, handoffs, messages, rooms, Transaction};
use std::collections::HashMap;

/// 协作树最多这么多层：主控 → 子 Bot → 孙 Bot → 曾孙 Bot。
pub const MAX_HANDOFF_DEPTH: u32 = 4;
/// 同一件委派（顶层时同一条回复）下面同时没结束的子委派最多这么多件。
pub const MAX_HANDOFF_FANOUT: usize = 6;
/// 委派内容最多这么多字。更长的应该写进文件让对方去读。
pub const MAX_HANDOFF_PROMPT_CHARS: usize = 8_000;
/// 结果摘要最多留这么多字。
pub const MAX_HANDOFF_SUMMARY_CHARS: usize = 2_000;
/// 汇报里每件委派的内容只引这么多字。
const QUOTE_CHARS: usize = 80;

/// 要派的一件活。
#[derive(Debug, Clone)]
pub struct NewHandoff {
    pub from: BotId,
    pub to: BotId,
    /// 在哪个房间里派的。
    pub origin_room: RoomId,
    /// 派活时所在的那条回复。
    pub origin_message: Option<MessageId>,
    /// 指定在哪个房间里干活。不给就用接手 Bot 的 1v1 房间（没有就建一个）。
    pub target_room: Option<RoomId>,
    pub prompt: String,
    pub mode: HandoffMode,
}

/// 派出去了：委派本身、投进去的委派单、它挂在哪件下面、是不是新建了房间。
#[derive(Debug, Clone)]
pub struct HandoffCreated {
    pub handoff: BotHandoff,
    pub message: Message,
    pub target_room: Room,
    pub parent: Option<BotHandoff>,
    pub room_created: bool,
}

/// 状态变了之后：哪些委派变了，投回发起方房间的汇报（要叫醒那些房间）。
#[derive(Debug, Clone, Default)]
pub struct HandoffChange {
    pub changed: Vec<BotHandoff>,
    pub reports: Vec<Message>,
    seq: i64,
}

impl HandoffChange {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.reports.is_empty()
    }

    fn merge(&mut self, other: HandoffChange) {
        self.changed.extend(other.changed);
        self.reports.extend(other.reports);
        self.seq = self.seq.max(other.seq);
    }
}

/// 列表的筛选。
#[derive(Debug, Clone, Default)]
pub struct HandoffFilter {
    /// 只看在这个房间里派的、或在这个房间里干的。
    pub room_id: Option<RoomId>,
    pub active_only: bool,
    pub limit: Option<u32>,
}

const DEFAULT_LIST_LIMIT: u32 = 200;
const MAX_LIST_LIMIT: u32 = 1_000;

impl Engine {
    /// 派一件活：查过护栏，把委派单投进接手 Bot 的房间，记下委派。发起方正在处理上级委派时挂在它下面。
    pub fn create_handoff(&self, new: NewHandoff) -> Result<HandoffCreated> {
        let prompt = new.prompt.trim().to_string();
        if prompt.is_empty() {
            return Err(EngineError::Invalid(
                "委派内容是空的，要请它做什么，写清楚。".into(),
            ));
        }
        if prompt.chars().count() > MAX_HANDOFF_PROMPT_CHARS {
            return Err(EngineError::Invalid(format!(
                "委派内容超过 {MAX_HANDOFF_PROMPT_CHARS} 个字。长的内容请写进文件，在委派里告诉它去读哪个文件。"
            )));
        }
        let now = now_ms();
        let (created, seq) = self.store.write(|tx| {
            let Some(from) = bots::get(tx, &new.from)? else {
                return Ok(Err(EngineError::NotFound("派活的 Bot 不存在".into())));
            };
            let Some(to) = bots::get(tx, &new.to)? else {
                return Ok(Err(EngineError::NotFound("没有这个 Bot".into())));
            };
            if from.id == to.id {
                return Ok(Err(EngineError::Invalid("不能把活派给自己。".into())));
            }
            if !to.enabled {
                return Ok(Err(EngineError::Invalid(format!(
                    "「{}」已经停用了，不能派活给它。",
                    to.name
                ))));
            }
            let parent = handoffs::current_for(tx, &new.origin_room, &from.id)?;
            let depth = parent.as_ref().map_or(1, |p| p.depth + 1);
            if depth > MAX_HANDOFF_DEPTH {
                return Ok(Err(EngineError::Invalid(format!(
                    "协作链已经有 {MAX_HANDOFF_DEPTH} 层了，不能再往下派。请自己完成，或者把情况交回给上级。"
                ))));
            }
            // 沿着上级委派往上找：接手的 Bot 已经在这条链上（A → B → A）就会绕成圈。
            let mut chain = parent.clone();
            while let Some(link) = chain {
                if link.from_bot_id == to.id || link.to_bot_id == to.id {
                    return Ok(Err(EngineError::Invalid(format!(
                        "「{}」已经在这条协作链上了，再派给它会绕成圈。请自己完成，或者把结果交回给上级。",
                        to.name
                    ))));
                }
                chain = match &link.parent_handoff_id {
                    Some(id) => handoffs::get(tx, id)?,
                    None => None,
                };
            }
            let open = handoffs::count_open_siblings(
                tx,
                parent.as_ref().map(|p| &p.id),
                new.origin_message.as_ref(),
            )?;
            if open as usize >= MAX_HANDOFF_FANOUT {
                return Ok(Err(EngineError::Invalid(format!(
                    "同一件事已经同时派出了 {MAX_HANDOFF_FANOUT} 件委派，先等它们做完再派。"
                ))));
            }

            let (target_room, room_created) = match &new.target_room {
                Some(id) => {
                    let Some(room) = rooms::get(tx, id)? else {
                        return Ok(Err(EngineError::NotFound("没有这个房间".into())));
                    };
                    if !room.member_bot_ids.contains(&to.id) {
                        return Ok(Err(EngineError::Invalid(format!(
                            "「{}」不在房间「{}」里。不指定房间时会派到它的 1v1 房间。",
                            to.name, room.name
                        ))));
                    }
                    (room, false)
                }
                None => match direct_room_of(tx, &to)? {
                    Some(room) => (room, false),
                    None => {
                        let mut room = new_room(to.name.clone(), Some(to.id.clone()), now);
                        room.member_bot_ids = vec![to.id.clone()];
                        rooms::insert(tx, &room)?;
                        events::append(
                            tx,
                            Some(&room.id),
                            EventKind::RoomCreated,
                            &to_json(&room),
                            now,
                        )?;
                        (room, true)
                    }
                },
            };

            let message = Message {
                id: MessageId::new(),
                seq: 0,
                room_id: target_room.id.clone(),
                sender: Sender::Bot {
                    bot_id: from.id.clone(),
                },
                content: prompt.clone(),
                mentions: vec![to.id.clone()],
                hop: 0,
                reply_to: vec![],
                kind: MessageKind::Handoff,
                task_id: None,
                run_id: None,
                origin: None,
                steps: vec![],
                state: MessageState::Complete,
                error: None,
                rev: 0,
                created_at: now,
                updated_at: now,
            };
            let (message, _) = add_message(tx, message)?;

            let id = HandoffId::new();
            let handoff = BotHandoff {
                root_id: parent.as_ref().map_or_else(|| id.clone(), |p| p.root_id.clone()),
                id,
                parent_handoff_id: parent.as_ref().map(|p| p.id.clone()),
                origin_room_id: new.origin_room.clone(),
                target_room_id: target_room.id.clone(),
                from_bot_id: from.id.clone(),
                to_bot_id: to.id.clone(),
                origin_message_id: new.origin_message.clone(),
                target_message_id: Some(message.id.clone()),
                prompt,
                mode: new.mode,
                state: HandoffState::Running,
                result_summary: String::new(),
                error: String::new(),
                depth,
                created_at: now,
                updated_at: now,
                completed_at: None,
            };
            handoffs::insert(tx, &handoff, message.seq)?;
            let mut seq = events::append(
                tx,
                Some(&handoff.origin_room_id),
                EventKind::HandoffCreated,
                &to_json(&handoff),
                now,
            )?;

            // 要等结果：上级委派先进入「等子任务」。
            let parent = match parent {
                Some(mut parent)
                    if new.mode == HandoffMode::Wait && parent.state == HandoffState::Running =>
                {
                    parent.state = HandoffState::Waiting;
                    parent.updated_at = now;
                    handoffs::update(tx, &parent)?;
                    seq = events::append(
                        tx,
                        Some(&parent.origin_room_id),
                        EventKind::HandoffUpdated,
                        &to_json(&parent),
                        now,
                    )?;
                    Some(parent)
                }
                other => other,
            };
            Ok(Ok((
                HandoffCreated {
                    handoff,
                    message,
                    target_room,
                    parent,
                    room_created,
                },
                seq,
            )))
        })??;
        self.publish(seq);
        Ok(created)
    }

    /// 改一件委派的状态。已经结束的不再动。变成结束状态时记下结果或原因，并检查要不要往上汇报。
    pub fn update_handoff_state(
        &self,
        id: &HandoffId,
        state: HandoffState,
        summary: &str,
        error: &str,
    ) -> Result<HandoffChange> {
        let now = now_ms();
        let change = self.store.write(|tx| {
            let Some(handoff) = handoffs::get(tx, id)? else {
                return Ok(Err(EngineError::NotFound("没有这件委派".into())));
            };
            let mut change = HandoffChange::default();
            transition(tx, handoff, state, summary, error, now, &mut change)?;
            Ok(Ok(change))
        })??;
        self.publish(change.seq);
        Ok(change)
    }

    /// 取消一件委派和它下面所有还没结束的子委派。返回变了的那些（被取消的在前）和投出去的汇报。
    pub fn cancel_handoff_cascade(&self, id: &HandoffId, reason: &str) -> Result<HandoffChange> {
        let now = now_ms();
        let reason = if reason.trim().is_empty() {
            "被取消了"
        } else {
            reason.trim()
        };
        let change = self.store.write(|tx| {
            let Some(handoff) = handoffs::get(tx, id)? else {
                return Ok(Err(EngineError::NotFound("没有这件委派".into())));
            };
            let tree = handoffs::list_tree(tx, &handoff.root_id)?;
            let mut change = HandoffChange::default();
            transition(
                tx,
                handoff.clone(),
                HandoffState::Cancelled,
                "",
                reason,
                now,
                &mut change,
            )?;
            // 一层一层往下取消：上级已经取消了，下面的结果不再汇报给谁。
            let mut frontier = vec![handoff.id.clone()];
            while let Some(parent) = frontier.pop() {
                for child in tree
                    .iter()
                    .filter(|h| h.parent_handoff_id.as_ref() == Some(&parent))
                {
                    frontier.push(child.id.clone());
                    if let Some(fresh) = handoffs::get(tx, &child.id)? {
                        transition(
                            tx,
                            fresh,
                            HandoffState::Cancelled,
                            "",
                            "上级委派被取消了",
                            now,
                            &mut change,
                        )?;
                    }
                }
            }
            Ok(Ok(change))
        })??;
        self.publish(change.seq);
        Ok(change)
    }

    pub fn get_handoff(&self, id: &HandoffId) -> Result<BotHandoff> {
        self.store
            .read(|c| handoffs::get(c, id))?
            .ok_or_else(|| EngineError::NotFound("没有这件委派".into()))
    }

    /// 委派列表，最新的在前。
    pub fn list_handoffs(&self, filter: &HandoffFilter) -> Result<Vec<BotHandoff>> {
        let limit = filter
            .limit
            .unwrap_or(DEFAULT_LIST_LIMIT)
            .clamp(1, MAX_LIST_LIMIT);
        Ok(self
            .store
            .read(|c| handoffs::list(c, filter.room_id.as_ref(), filter.active_only, limit))?)
    }

    /// 一整棵协作树，按创建先后。
    pub fn get_handoff_tree(&self, root_id: &HandoffId) -> Result<Vec<BotHandoff>> {
        Ok(self.store.read(|c| handoffs::list_tree(c, root_id))?)
    }

    /// 交给 `bot_id`、在 `room_id` 里做、还没结束的委派，以及它要看到的那条消息的 `seq`。
    pub fn open_handoffs_for(
        &self,
        room_id: &RoomId,
        bot_id: &BotId,
    ) -> Result<Vec<(BotHandoff, i64)>> {
        Ok(self
            .store
            .read(|c| handoffs::list_open_for(c, room_id, bot_id))?)
    }

    /// 这件委派下面还有没结束、要等结果的子委派。
    pub fn has_open_waited_children(&self, id: &HandoffId) -> Result<bool> {
        Ok(self
            .store
            .read(|c| handoffs::count_open_waited_children(c, id))?
            > 0)
    }

    /// 这条委派单是哪件委派的。结果汇报不是委派单，返回 `None`。
    pub fn handoff_by_target_message(&self, message_id: &MessageId) -> Result<Option<BotHandoff>> {
        Ok(self
            .store
            .read(|c| handoffs::by_target_message(c, message_id))?)
    }

    /// 启动时调用：上次退出时正在做的委派，接手方那一轮已经中断了（它不会重做），就记成失败往上汇报，
    /// 免得上级一直等。还没开始做的留着：房间醒来会接着做。
    pub fn recover_handoffs(&self) -> Result<HandoffChange> {
        let now = now_ms();
        let change = self.store.write(|tx| {
            let mut change = HandoffChange::default();
            for (handoff, await_seq) in running_with_seq(tx)? {
                let interrupted = messages::list_after(tx, &handoff.target_room_id, await_seq - 1)?
                    .into_iter()
                    .any(|message| {
                        message.state == MessageState::Interrupted
                            && matches!(&message.sender, Sender::Bot { bot_id } if bot_id == &handoff.to_bot_id)
                    });
                if interrupted {
                    transition(
                        tx,
                        handoff,
                        HandoffState::Failed,
                        "",
                        "服务重启时这件委派正在执行，被中断了",
                        now,
                        &mut change,
                    )?;
                }
            }
            Ok(change)
        })?;
        self.publish(change.seq);
        Ok(change)
    }
}

/// 所有正在做的委派和接手方要看到的那条消息的 `seq`。
fn running_with_seq(tx: &Transaction<'_>) -> sa_store::Result<Vec<(BotHandoff, i64)>> {
    let mut out = vec![];
    for handoff in handoffs::list_in_state(tx, HandoffState::Running)? {
        let open = handoffs::list_open_for(tx, &handoff.target_room_id, &handoff.to_bot_id)?;
        if let Some((_, seq)) = open.into_iter().find(|(h, _)| h.id == handoff.id) {
            out.push((handoff, seq));
        }
    }
    Ok(out)
}

/// Bot 的 1v1 房间：只有它一个成员的房间，最早建的；有和它同名的优先（和界面的认法一样）。
fn direct_room_of(tx: &Transaction<'_>, bot: &Bot) -> sa_store::Result<Option<Room>> {
    let mut singles: Vec<Room> = rooms::list(tx)?
        .into_iter()
        .filter(|room| room.member_bot_ids.len() == 1 && room.member_bot_ids[0] == bot.id)
        .collect();
    singles.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then(a.id.as_str().cmp(b.id.as_str()))
    });
    let exact = singles.iter().position(|room| room.name == bot.name);
    Ok(match exact {
        Some(index) => Some(singles.swap_remove(index)),
        None => singles.into_iter().next(),
    })
}

fn clip(text: &str, most: usize) -> String {
    let text = text.trim();
    let mut chars = text.chars();
    let mut kept: String = chars.by_ref().take(most).collect();
    if chars.next().is_some() {
        kept.push('…');
    }
    kept
}

/// 在事务里改状态并记事件；变成结束状态时检查要不要往上汇报。已经结束的、状态没变的不动。
fn transition(
    tx: &Transaction<'_>,
    mut handoff: BotHandoff,
    state: HandoffState,
    summary: &str,
    error: &str,
    now: i64,
    change: &mut HandoffChange,
) -> sa_store::Result<()> {
    if handoff.state.is_terminal() || handoff.state == state {
        return Ok(());
    }
    handoff.state = state;
    handoff.updated_at = now;
    if state.is_terminal() {
        handoff.result_summary = clip(summary, MAX_HANDOFF_SUMMARY_CHARS);
        handoff.error = clip(error, MAX_HANDOFF_SUMMARY_CHARS);
        handoff.completed_at = Some(now);
    }
    handoffs::update(tx, &handoff)?;
    change.seq = events::append(
        tx,
        Some(&handoff.origin_room_id),
        EventKind::HandoffUpdated,
        &to_json(&handoff),
        now,
    )?;
    change.changed.push(handoff.clone());
    let mut reported = HandoffChange::default();
    bubble(tx, &handoff, now, &mut reported)?;
    change.merge(reported);
    Ok(())
}

/// 一件要等结果的委派结束了：同一批兄弟节点（同一件上级委派下，顶层时同一条回复里派的）都结束了，
/// 就把还没汇报过的结果汇总成一条消息投回发起方的房间，叫它起来接着做；上级委派回到「在做」。
fn bubble(
    tx: &Transaction<'_>,
    handoff: &BotHandoff,
    now: i64,
    change: &mut HandoffChange,
) -> sa_store::Result<()> {
    if handoff.mode != HandoffMode::Wait || !handoff.state.is_terminal() {
        return Ok(());
    }
    let siblings = match (&handoff.parent_handoff_id, &handoff.origin_message_id) {
        (Some(parent), _) => handoffs::list_children(tx, parent)?,
        (None, Some(message)) => handoffs::list_top_level_from(tx, message)?,
        (None, None) => vec![handoff.clone()],
    };
    let waited: Vec<BotHandoff> = siblings
        .into_iter()
        .filter(|h| h.mode == HandoffMode::Wait)
        .collect();
    if waited.iter().any(|h| !h.state.is_terminal()) {
        return Ok(());
    }
    let mut fresh = vec![];
    for sibling in waited {
        if !handoffs::reported(tx, &sibling.id)? {
            fresh.push(sibling);
        }
    }
    if fresh.is_empty() {
        return Ok(());
    }
    let ids: Vec<HandoffId> = fresh.iter().map(|h| h.id.clone()).collect();
    handoffs::mark_reported(tx, &ids)?;

    let parent = match &handoff.parent_handoff_id {
        Some(id) => handoffs::get(tx, id)?,
        None => None,
    };
    let parent = parent.filter(|p| !p.state.is_terminal());
    // 上级已经结束了：没有人在等这些结果。
    if handoff.parent_handoff_id.is_some() && parent.is_none() {
        return Ok(());
    }
    // 顶层的都被人取消了：不用为此叫醒发起方。
    if parent.is_none() && fresh.iter().all(|h| h.state == HandoffState::Cancelled) {
        return Ok(());
    }
    if rooms::get(tx, &handoff.origin_room_id)?.is_none() {
        return Ok(());
    }
    let names: HashMap<BotId, String> = bots::list(tx)?
        .into_iter()
        .map(|bot| (bot.id, bot.name))
        .collect();
    let message = Message {
        id: MessageId::new(),
        seq: 0,
        room_id: handoff.origin_room_id.clone(),
        sender: Sender::Bot {
            bot_id: handoff.to_bot_id.clone(),
        },
        content: report_text(&fresh, &names),
        mentions: vec![handoff.from_bot_id.clone()],
        hop: 0,
        reply_to: handoff.origin_message_id.iter().cloned().collect(),
        kind: MessageKind::Handoff,
        task_id: None,
        run_id: None,
        origin: None,
        steps: vec![],
        state: MessageState::Complete,
        error: None,
        rev: 0,
        created_at: now,
        updated_at: now,
    };
    let (message, seq) = add_message(tx, message)?;
    change.seq = change.seq.max(seq);
    if let Some(mut parent) = parent {
        handoffs::set_await_seq(tx, &parent.id, message.seq)?;
        if parent.state != HandoffState::Running {
            parent.state = HandoffState::Running;
            parent.updated_at = now;
            handoffs::update(tx, &parent)?;
            change.seq = events::append(
                tx,
                Some(&parent.origin_room_id),
                EventKind::HandoffUpdated,
                &to_json(&parent),
                now,
            )?;
            change.changed.push(parent);
        }
    }
    change.reports.push(message);
    Ok(())
}

/// 投回发起方的汇报：每件委派是谁做的、结果如何。
pub(crate) fn report_text(done: &[BotHandoff], names: &HashMap<BotId, String>) -> String {
    let name = |id: &BotId| {
        names
            .get(id)
            .map_or("已删除的 Bot", String::as_str)
            .to_string()
    };
    let mut text = format!(
        "【协作回报】你用 send_to_bot 派出的 {} 件委派都结束了：",
        done.len()
    );
    for (index, handoff) in done.iter().enumerate() {
        let state = match handoff.state {
            HandoffState::Done => "已完成",
            HandoffState::Failed => "失败",
            HandoffState::Cancelled => "被取消",
            _ => "未结束",
        };
        text.push_str(&format!(
            "\n\n{}. 「{}」{state}（委派单 {}）\n委派：{}",
            index + 1,
            name(&handoff.to_bot_id),
            handoff.id,
            clip(&handoff.prompt.replace('\n', " "), QUOTE_CHARS)
        ));
        match handoff.state {
            HandoffState::Done if handoff.result_summary.is_empty() => {
                text.push_str("\n结果：（它没有留下回复内容）")
            }
            HandoffState::Done => text.push_str(&format!("\n结果：{}", handoff.result_summary)),
            _ if !handoff.error.is_empty() => text.push_str(&format!("\n原因：{}", handoff.error)),
            _ => {}
        }
    }
    text.push_str("\n\n请根据这些结果接着完成原来的事，并把结论告诉需要知道的人。");
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_protocol::ModelTier;
    use sa_store::Store;

    struct Team {
        engine: Engine,
        master: Bot,
        coder: Bot,
        tester: Bot,
        room: RoomId,
    }

    fn team() -> Team {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        engine.ensure_defaults().unwrap();
        let master = engine.list_bots().unwrap().pop().unwrap();
        let room = engine.list_rooms().unwrap().pop().unwrap().id;
        let coder = engine
            .create_bot("Coder", ModelTier::Mid, "写代码")
            .unwrap();
        let tester = engine.create_bot("Tester", ModelTier::Mid, "测试").unwrap();
        Team {
            engine,
            master,
            coder,
            tester,
            room,
        }
    }

    fn send(
        engine: &Engine,
        from: &Bot,
        to: &Bot,
        room: &RoomId,
        origin_message: &str,
    ) -> Result<HandoffCreated> {
        engine.create_handoff(NewHandoff {
            from: from.id.clone(),
            to: to.id.clone(),
            origin_room: room.clone(),
            origin_message: Some(MessageId::from(origin_message.to_string())),
            target_room: None,
            prompt: format!("请 {} 做事", to.name),
            mode: HandoffMode::Wait,
        })
    }

    #[test]
    fn a_handoff_lands_in_the_direct_room_and_reports_back_when_done() {
        let t = team();
        let created = send(&t.engine, &t.master, &t.coder, &t.room, "msg_m1").unwrap();
        assert!(created.room_created);
        assert_eq!(created.target_room.member_bot_ids, vec![t.coder.id.clone()]);
        assert_eq!(created.target_room.name, "Coder");
        assert_eq!(created.message.kind, MessageKind::Handoff);
        assert_eq!(created.message.mentions, vec![t.coder.id.clone()]);
        assert_eq!(created.handoff.state, HandoffState::Running);
        assert_eq!(created.handoff.root_id, created.handoff.id);
        assert_eq!(created.handoff.depth, 1);
        assert!(created.parent.is_none());
        // 1v1 房间复用，不再新建。
        let again = send(&t.engine, &t.master, &t.coder, &t.room, "msg_m1").unwrap();
        assert!(!again.room_created);
        assert_eq!(again.target_room.id, created.target_room.id);

        let first = t
            .engine
            .update_handoff_state(&created.handoff.id, HandoffState::Done, "改好了", "")
            .unwrap();
        assert!(first.reports.is_empty(), "兄弟节点没做完，先不汇报");
        let second = t
            .engine
            .update_handoff_state(&again.handoff.id, HandoffState::Failed, "", "编译不过")
            .unwrap();
        assert_eq!(second.reports.len(), 1, "两件都结束了，只汇报一次");
        let report = &second.reports[0];
        assert_eq!(report.room_id, t.room);
        assert_eq!(report.kind, MessageKind::Handoff);
        assert_eq!(report.mentions, vec![t.master.id.clone()]);
        assert!(report.content.contains("已完成"), "{}", report.content);
        assert!(
            report.content.contains("结果：改好了"),
            "{}",
            report.content
        );
        assert!(
            report.content.contains("原因：编译不过"),
            "{}",
            report.content
        );
        // 结束的不再变，也不重复汇报。
        let noop = t
            .engine
            .update_handoff_state(&again.handoff.id, HandoffState::Done, "x", "")
            .unwrap();
        assert!(noop.is_empty());
        // 投回的汇报和委派单都会被房间当成要处理的消息。
        let pending = t.engine.user_messages_after(&t.room, 0).unwrap();
        assert!(pending.iter().any(|m| m.id == report.id));
    }

    #[test]
    fn nested_handoffs_wait_for_children_and_bubble_to_the_root() {
        let t = team();
        let top = send(&t.engine, &t.master, &t.coder, &t.room, "msg_m1").unwrap();
        let coder_room = top.target_room.id.clone();
        let child = send(&t.engine, &t.coder, &t.tester, &coder_room, "msg_c1").unwrap();
        assert_eq!(
            child.handoff.parent_handoff_id.as_ref(),
            Some(&top.handoff.id)
        );
        assert_eq!(child.handoff.root_id, top.handoff.id);
        assert_eq!(child.handoff.depth, 2);
        assert_eq!(child.parent.unwrap().state, HandoffState::Waiting);
        assert!(t.engine.has_open_waited_children(&top.handoff.id).unwrap());

        let done = t
            .engine
            .update_handoff_state(&child.handoff.id, HandoffState::Done, "测过了", "")
            .unwrap();
        assert_eq!(done.reports.len(), 1);
        assert_eq!(done.reports[0].room_id, coder_room);
        assert_eq!(done.reports[0].mentions, vec![t.coder.id.clone()]);
        let parent = t.engine.get_handoff(&top.handoff.id).unwrap();
        assert_eq!(parent.state, HandoffState::Running, "结果交回后上级接着做");
        let open = t
            .engine
            .open_handoffs_for(&coder_room, &t.coder.id)
            .unwrap();
        assert_eq!(open[0].1, done.reports[0].seq, "要看到汇报才算接着做完");

        let up = t
            .engine
            .update_handoff_state(&top.handoff.id, HandoffState::Done, "全部好了", "")
            .unwrap();
        assert_eq!(up.reports.len(), 1);
        assert_eq!(up.reports[0].room_id, t.room);
        let tree = t.engine.get_handoff_tree(&top.handoff.id).unwrap();
        assert_eq!(tree.len(), 2);
    }

    #[test]
    fn guards_reject_self_cycles_depth_fanout_and_disabled_bots() {
        let t = team();
        assert!(matches!(
            send(&t.engine, &t.master, &t.master, &t.room, "msg_1"),
            Err(EngineError::Invalid(_))
        ));
        // A → B → A 绕成圈。
        let top = send(&t.engine, &t.master, &t.coder, &t.room, "msg_1").unwrap();
        let error = send(&t.engine, &t.coder, &t.master, &top.target_room.id, "msg_2").unwrap_err();
        assert!(error.to_string().contains("绕成圈"), "{error}");

        // 停用的 Bot 不接活。
        t.engine
            .update_bot(
                &t.tester.id,
                crate::BotPatch {
                    enabled: Some(false),
                    ..Default::default()
                },
            )
            .unwrap();
        let error = send(&t.engine, &t.master, &t.tester, &t.room, "msg_3").unwrap_err();
        assert!(error.to_string().contains("停用"), "{error}");

        // 深度上限：一条链 4 层，第 5 层被拦下。
        let mut chain = vec![t.master.clone()];
        for n in 0..MAX_HANDOFF_DEPTH + 1 {
            chain.push(
                t.engine
                    .create_bot(&format!("Deep{n}"), ModelTier::Cheap, "")
                    .unwrap(),
            );
        }
        let mut room = t.room.clone();
        let mut error = None;
        for pair in chain.windows(2) {
            match send(&t.engine, &pair[0], &pair[1], &room, "msg_deep") {
                Ok(created) => room = created.target_room.id,
                Err(e) => {
                    error = Some(e);
                    break;
                }
            }
        }
        assert!(error.unwrap().to_string().contains("层"));

        // 扇出上限。
        let mut workers = vec![];
        for n in 0..=MAX_HANDOFF_FANOUT {
            workers.push(
                t.engine
                    .create_bot(&format!("W{n}"), ModelTier::Cheap, "")
                    .unwrap(),
            );
        }
        for worker in &workers[..MAX_HANDOFF_FANOUT] {
            send(&t.engine, &t.master, worker, &t.room, "msg_fan").unwrap();
        }
        let error = send(
            &t.engine,
            &t.master,
            &workers[MAX_HANDOFF_FANOUT],
            &t.room,
            "msg_fan",
        )
        .unwrap_err();
        assert!(error.to_string().contains("同时派出"), "{error}");
    }

    #[test]
    fn cancelling_cascades_down_and_reports_to_an_open_parent() {
        let t = team();
        let top = send(&t.engine, &t.master, &t.coder, &t.room, "msg_1").unwrap();
        let child = send(&t.engine, &t.coder, &t.tester, &top.target_room.id, "msg_2").unwrap();

        // 取消整棵：子委派跟着取消；顶层都被取消，不叫醒发起方。
        let change = t
            .engine
            .cancel_handoff_cascade(&top.handoff.id, "")
            .unwrap();
        let ids: Vec<&HandoffId> = change.changed.iter().map(|h| &h.id).collect();
        assert_eq!(ids, [&top.handoff.id, &child.handoff.id]);
        assert!(change
            .changed
            .iter()
            .all(|h| h.state == HandoffState::Cancelled));
        assert!(change.reports.is_empty());

        // 只取消一个子委派：上级还开着，要告诉它。
        let top = send(&t.engine, &t.master, &t.coder, &t.room, "msg_3").unwrap();
        let child = send(&t.engine, &t.coder, &t.tester, &top.target_room.id, "msg_4").unwrap();
        let change = t
            .engine
            .cancel_handoff_cascade(&child.handoff.id, "人取消")
            .unwrap();
        assert_eq!(change.reports.len(), 1);
        assert!(change.reports[0].content.contains("被取消"));
        assert_eq!(
            t.engine.get_handoff(&top.handoff.id).unwrap().state,
            HandoffState::Running
        );
    }

    #[test]
    fn restart_fails_handoffs_whose_turn_was_interrupted() {
        let t = team();
        let top = send(&t.engine, &t.master, &t.coder, &t.room, "msg_1").unwrap();
        let untouched = send(&t.engine, &t.master, &t.tester, &t.room, "msg_1").unwrap();
        // Coder 开始回了，写到一半服务退出。
        t.engine
            .begin_bot_message(&top.target_room.id, &t.coder.id, 0)
            .unwrap();
        t.engine.recover_interrupted().unwrap();

        let change = t.engine.recover_handoffs().unwrap();
        assert_eq!(change.changed.len(), 1);
        assert_eq!(change.changed[0].id, top.handoff.id);
        assert_eq!(change.changed[0].state, HandoffState::Failed);
        assert!(change.reports.is_empty(), "另一件还在做，先不汇报");
        assert_eq!(
            t.engine.get_handoff(&untouched.handoff.id).unwrap().state,
            HandoffState::Running
        );
    }

    #[test]
    fn listing_filters_by_room_and_activity() {
        let t = team();
        let a = send(&t.engine, &t.master, &t.coder, &t.room, "msg_1").unwrap();
        send(&t.engine, &t.master, &t.tester, &t.room, "msg_1").unwrap();
        t.engine
            .update_handoff_state(&a.handoff.id, HandoffState::Done, "ok", "")
            .unwrap();
        let all = t.engine.list_handoffs(&HandoffFilter::default()).unwrap();
        assert_eq!(all.len(), 2);
        let active = t
            .engine
            .list_handoffs(&HandoffFilter {
                active_only: true,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(active.len(), 1);
        let in_coder_room = t
            .engine
            .list_handoffs(&HandoffFilter {
                room_id: Some(a.target_room.id.clone()),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(in_coder_room.len(), 1);
        assert_eq!(
            t.engine
                .handoff_by_target_message(&a.message.id)
                .unwrap()
                .unwrap()
                .id,
            a.handoff.id
        );
    }
}
