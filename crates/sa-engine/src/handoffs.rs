//! 跨房间派活：一个 Bot 把一件事交给另一个 Bot，在对方的房间里做，做完回报。
//!
//! 这里只管记录和规矩（不能派给自己、不能绕圈、最多几级、一次最多几个）；
//! 把话送进干活的房间、做完把结果送回来，是编排层的事。

use crate::{now_ms, to_json, Engine, EngineError, Result, MAX_MESSAGE_CHARS};
use sa_protocol::{
    BotId, EventKind, Handoff, HandoffId, HandoffMode, HandoffState, Message, MessageId,
    MessageKind, MessageState, Room, RoomId, Sender,
};
use sa_store::{bots, events, handoffs, rooms, Connection};

pub use sa_store::handoffs::Filter as HandoffFilter;

/// 派活最多往下几级。
pub const MAX_HANDOFF_DEPTH: u32 = 4;
/// 同一级最多同时有几个没做完的活。
pub const MAX_HANDOFF_FANOUT: usize = 6;
/// 结果摘要最多留多少字。
pub const MAX_HANDOFF_SUMMARY_CHARS: usize = 4000;

/// 要派的一件活。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewHandoff {
    /// 派活的 Bot 自己是在哪一件派来的活里。`None` 是从人的一句话直接派的。
    pub parent: Option<HandoffId>,
    pub origin_room_id: RoomId,
    pub target_room_id: RoomId,
    pub from_bot_id: BotId,
    pub to_bot_id: BotId,
    pub origin_message_id: Option<MessageId>,
    pub prompt: String,
    pub mode: HandoffMode,
}

/// 对一条派活记录的修改：只改给出的字段。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HandoffPatch {
    pub state: Option<HandoffState>,
    pub target_message_id: Option<MessageId>,
    pub result_summary: Option<String>,
    pub error: Option<String>,
}

impl Engine {
    /// 记下一件派出去的活，状态是「在做」。要等结果的话，上一级改成「在等」。
    pub fn create_handoff(&self, new: NewHandoff) -> Result<Handoff> {
        let now = now_ms();
        let (handoff, seq) = self.store.write(|tx| {
            let handoff = match check_new(tx, &new, now)? {
                Ok(handoff) => handoff,
                Err(e) => return Ok(Err(e)),
            };
            handoffs::insert(tx, &handoff)?;
            let mut seq = append(tx, EventKind::HandoffCreated, &handoff, now)?;
            if handoff.mode == HandoffMode::Wait {
                if let Some(parent) = &handoff.parent_handoff_id {
                    if let Some(next) = set_state(tx, parent, HandoffState::Waiting, now)? {
                        seq = next;
                    }
                }
            }
            Ok(Ok((handoff, seq)))
        })??;
        self.publish(seq);
        Ok(handoff)
    }

    /// 已经有结果的不能再改。有了结果之后，上一级要是没有别的活在等，就从「在等」回到「在做」。
    pub fn update_handoff(&self, id: &HandoffId, patch: HandoffPatch) -> Result<Handoff> {
        let now = now_ms();
        let (handoff, seq) = self.store.write(|tx| {
            let Some(mut handoff) = handoffs::get(tx, id)? else {
                return Ok(Err(EngineError::NotFound("没有这条派活记录".into())));
            };
            if handoff.state.is_terminal() {
                return Ok(Err(EngineError::Invalid(
                    "这件活已经有结果了，不能再改".into(),
                )));
            }
            if let Some(state) = patch.state {
                handoff.state = state;
            }
            if let Some(message) = patch.target_message_id {
                handoff.target_message_id = Some(message);
            }
            if let Some(summary) = patch.result_summary {
                handoff.result_summary = clip(&summary, MAX_HANDOFF_SUMMARY_CHARS);
            }
            if let Some(error) = patch.error {
                handoff.error = clip(&error, MAX_HANDOFF_SUMMARY_CHARS);
            }
            handoff.updated_at = now;
            if handoff.state.is_terminal() {
                handoff.completed_at = Some(now);
            }
            handoffs::update(tx, &handoff)?;
            let mut seq = append(tx, EventKind::HandoffUpdated, &handoff, now)?;
            if handoff.state.is_terminal() {
                if let Some(next) = resume_parent(tx, &handoff, now)? {
                    seq = next;
                }
            }
            Ok(Ok((handoff, seq)))
        })??;
        self.publish(seq);
        Ok(handoff)
    }

    pub fn get_handoff(&self, id: &HandoffId) -> Result<Handoff> {
        self.store
            .read(|c| handoffs::get(c, id))?
            .ok_or_else(|| EngineError::NotFound("没有这条派活记录".into()))
    }

    pub fn list_handoffs(&self, filter: &HandoffFilter) -> Result<Vec<Handoff>> {
        Ok(self.store.read(|c| handoffs::list(c, filter))?)
    }

    /// 一整棵派活树，先派的在前。
    pub fn get_handoff_tree(&self, root: &HandoffId) -> Result<Vec<Handoff>> {
        Ok(self.store.read(|c| handoffs::tree(c, root))?)
    }

    /// 和它一起派出去、要等结果的那一批（包括它自己）。全都有结果了，就该回报了。
    pub fn handoff_wait_siblings(&self, handoff: &Handoff) -> Result<Vec<Handoff>> {
        Ok(self.store.read(|c| handoffs::wait_siblings(c, handoff))?)
    }

    /// 取消这件活和它下面所有还没结果的活。返回这次被取消的那些，上一级在前。
    pub fn cancel_handoff_cascade(&self, id: &HandoffId) -> Result<Vec<Handoff>> {
        let now = now_ms();
        let (cancelled, seq) = self.store.write(|tx| {
            let Some(top) = handoffs::get(tx, id)? else {
                return Ok(Err(EngineError::NotFound("没有这条派活记录".into())));
            };
            let mut cancelled = Vec::new();
            let mut seq = None;
            let mut pending = vec![top.clone()];
            while let Some(mut handoff) = pending.pop() {
                pending.extend(handoffs::children(tx, &handoff.id)?);
                if handoff.state.is_terminal() {
                    continue;
                }
                handoff.state = HandoffState::Cancelled;
                handoff.updated_at = now;
                handoff.completed_at = Some(now);
                handoffs::update(tx, &handoff)?;
                seq = Some(append(tx, EventKind::HandoffUpdated, &handoff, now)?);
                cancelled.push(handoff);
            }
            if cancelled.first().is_some_and(|first| first.id == top.id) {
                if let Some(next) = resume_parent(tx, &top, now)? {
                    seq = Some(next);
                }
            }
            Ok(Ok((cancelled, seq)))
        })??;
        if let Some(seq) = seq {
            self.publish(seq);
        }
        Ok(cancelled)
    }
}

fn check_new(conn: &Connection, new: &NewHandoff, now: i64) -> sa_store::Result<Result<Handoff>> {
    let invalid = |text: String| Ok(Err(EngineError::Invalid(text)));
    let prompt = new.prompt.trim();
    if prompt.is_empty() {
        return invalid("派活要写清楚做什么".into());
    }
    if prompt.chars().count() > MAX_MESSAGE_CHARS {
        return invalid(format!("派活的内容不能超过 {MAX_MESSAGE_CHARS} 个字"));
    }
    if new.from_bot_id == new.to_bot_id {
        return invalid("不能把活派给自己".into());
    }
    for room in [&new.origin_room_id, &new.target_room_id] {
        if rooms::get(conn, room)?.is_none() {
            return Ok(Err(EngineError::NotFound("没有这个房间".into())));
        }
    }
    if bots::get(conn, &new.from_bot_id)?.is_none() {
        return Ok(Err(EngineError::NotFound("没有派活的这个 Bot".into())));
    }
    let Some(target) = bots::get(conn, &new.to_bot_id)? else {
        return Ok(Err(EngineError::NotFound("没有要派给的这个 Bot".into())));
    };
    if !target.enabled {
        return invalid(format!("{} 已经停用，不能派活给它", target.name));
    }

    let id = HandoffId::new();
    let (root_id, depth) = match &new.parent {
        None => (id.clone(), 1),
        Some(parent_id) => {
            let Some(parent) = handoffs::get(conn, parent_id)? else {
                return Ok(Err(EngineError::NotFound("没有上一级的派活记录".into())));
            };
            if parent.state.is_terminal() {
                return invalid("上一级的活已经有结果了，不能再往下派".into());
            }
            if parent.to_bot_id != new.from_bot_id {
                return invalid("上一级的活不是派给这个 Bot 的".into());
            }
            if parent.depth >= MAX_HANDOFF_DEPTH {
                return invalid(format!("派活最多 {MAX_HANDOFF_DEPTH} 级，不能再往下派"));
            }
            // 往上数：要派给的 Bot 已经在这条线上派过活，就是绕圈了。
            let mut up = Some(parent.clone());
            while let Some(link) = up {
                if link.from_bot_id == new.to_bot_id {
                    return invalid(format!("{} 就在这条派活线上，再派回去会绕圈", target.name));
                }
                up = match &link.parent_handoff_id {
                    Some(above) => handoffs::get(conn, above)?,
                    None => None,
                };
            }
            (parent.root_id, parent.depth + 1)
        }
    };

    let draft = Handoff {
        id,
        root_id,
        parent_handoff_id: new.parent.clone(),
        origin_room_id: new.origin_room_id.clone(),
        target_room_id: new.target_room_id.clone(),
        from_bot_id: new.from_bot_id.clone(),
        to_bot_id: new.to_bot_id.clone(),
        origin_message_id: new.origin_message_id.clone(),
        target_message_id: None,
        prompt: prompt.to_string(),
        mode: new.mode,
        state: HandoffState::Running,
        result_summary: String::new(),
        error: String::new(),
        depth,
        created_at: now,
        updated_at: now,
        completed_at: None,
    };
    let open = match &draft.parent_handoff_id {
        Some(parent) => handoffs::children(conn, parent)?,
        None => handoffs::list(
            conn,
            &HandoffFilter {
                room_id: Some(draft.origin_room_id.clone()),
                active_only: true,
                limit: None,
            },
        )?
        .into_iter()
        .filter(|h| h.parent_handoff_id.is_none() && h.from_bot_id == draft.from_bot_id)
        .collect(),
    };
    if open.iter().filter(|h| !h.state.is_terminal()).count() >= MAX_HANDOFF_FANOUT {
        return invalid(format!(
            "同时派出去的活最多 {MAX_HANDOFF_FANOUT} 个，等前面的做完再派"
        ));
    }
    Ok(Ok(draft))
}

/// 这件活有结果了：上一级要是在等、又没有别的活要等，就回到「在做」。
fn resume_parent(conn: &Connection, done: &Handoff, now: i64) -> sa_store::Result<Option<i64>> {
    let Some(parent) = &done.parent_handoff_id else {
        return Ok(None);
    };
    if done.mode != HandoffMode::Wait || handoffs::open_wait_children(conn, parent)? > 0 {
        return Ok(None);
    }
    let waiting = handoffs::get(conn, parent)?.is_some_and(|p| p.state == HandoffState::Waiting);
    if !waiting {
        return Ok(None);
    }
    set_state(conn, parent, HandoffState::Running, now)
}

/// 把一条还没结果的记录改成 `state`。没有这一条、已经有结果、或者本来就是这个状态时什么都不做。
fn set_state(
    conn: &Connection,
    id: &HandoffId,
    state: HandoffState,
    now: i64,
) -> sa_store::Result<Option<i64>> {
    let Some(mut handoff) = handoffs::get(conn, id)? else {
        return Ok(None);
    };
    if handoff.state.is_terminal() || handoff.state == state {
        return Ok(None);
    }
    handoff.state = state;
    handoff.updated_at = now;
    handoffs::update(conn, &handoff)?;
    Ok(Some(append(
        conn,
        EventKind::HandoffUpdated,
        &handoff,
        now,
    )?))
}

fn append(
    conn: &Connection,
    kind: EventKind,
    handoff: &Handoff,
    now: i64,
) -> sa_store::Result<i64> {
    events::append(
        conn,
        Some(&handoff.origin_room_id),
        kind,
        &to_json(handoff),
        now,
    )
}

fn clip(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

impl Engine {
    /// 往房间里放一句跨房间派活的话（派来的活，或者回报），交给 `to`。
    /// 不是人说的，界面上不当成人的发言显示。
    pub fn post_handoff_message(
        &self,
        room_id: &RoomId,
        to: &BotId,
        title: &str,
        body: &str,
    ) -> Result<Message> {
        let now = now_ms();
        let (message, seq) = self.store.write(|tx| {
            if rooms::get(tx, room_id)?.is_none() {
                return Ok(Err(EngineError::NotFound("没有这个房间".into())));
            }
            let message = Message {
                id: MessageId::new(),
                seq: 0,
                room_id: room_id.clone(),
                sender: Sender::User,
                content: format!("{title}\n\n{body}"),
                mentions: vec![to.clone()],
                hop: 0,
                reply_to: vec![],
                kind: MessageKind::Handoff,
                task_id: None,
                run_id: None,
                origin: None,
                result_card: None,
                steps: vec![],
                state: MessageState::Complete,
                error: None,
                rev: 0,
                created_at: now,
                updated_at: now,
            };
            Ok(Ok(crate::messages::add_message(tx, message)?))
        })??;
        self.publish(seq);
        Ok(message)
    }

    /// 撤掉一句派活的话（那件活取消了）：还没看到它的 Bot 不会再看到，界面上标成已取消。
    /// 不是派活的话、已经撤掉的，什么也不动。
    pub fn retract_handoff_message(&self, id: &MessageId) -> Result<()> {
        let now = now_ms();
        let seq = self.store.write(|tx| {
            let Some(mut message) = sa_store::messages::get(tx, id)? else {
                return Ok(None);
            };
            if message.kind != MessageKind::Handoff || message.state != MessageState::Complete {
                return Ok(None);
            }
            message.state = MessageState::Cancelled;
            message.rev += 1;
            message.updated_at = now;
            sa_store::messages::update(tx, &message)?;
            Ok(Some(events::append(
                tx,
                Some(&message.room_id),
                EventKind::MessageUpdated,
                &to_json(&message),
                now,
            )?))
        })?;
        if let Some(seq) = seq {
            self.publish(seq);
        }
        Ok(())
    }

    /// 一条消息。没有就是 `None`。
    pub fn find_message(&self, id: &MessageId) -> Result<Option<Message>> {
        Ok(self.store.read(|c| sa_store::messages::get(c, id))?)
    }

    /// 这个 Bot 自己的房间（只有它一个成员）。没有就建一个，名字用 Bot 的名字。
    pub fn solo_room(&self, bot_id: &BotId) -> Result<Room> {
        let bot = self.get_bot(bot_id)?;
        let solo = self
            .list_rooms()?
            .into_iter()
            .find(|room| room.member_bot_ids.as_slice() == std::slice::from_ref(bot_id));
        match solo {
            Some(room) => Ok(room),
            None => self.create_room_with(&sa_protocol::CreateRoomRequest {
                name: bot.name,
                member_bot_ids: Some(vec![bot_id.clone()]),
                host_bot_id: Some(bot_id.clone()),
                discussion: None,
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_protocol::ModelTier;
    use sa_store::Store;

    /// 主控和三个 Bot，各有一个自己的房间。
    fn team() -> (Engine, Vec<(BotId, RoomId)>) {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        engine.ensure_defaults().unwrap();
        let home = engine.list_rooms().unwrap().remove(0);
        let mut team = vec![(home.host_bot_id.clone().unwrap(), home.id)];
        for name in ["甲", "乙", "丙", "丁", "戊"] {
            let bot = engine.create_bot(name, ModelTier::Mid, "").unwrap();
            let room = engine.create_room(name).unwrap();
            team.push((bot.id, room.id));
        }
        (engine, team)
    }

    fn send(
        engine: &Engine,
        team: &[(BotId, RoomId)],
        from: usize,
        to: usize,
        parent: Option<&Handoff>,
    ) -> Result<Handoff> {
        engine.create_handoff(NewHandoff {
            parent: parent.map(|p| p.id.clone()),
            origin_room_id: team[from].1.clone(),
            target_room_id: team[to].1.clone(),
            from_bot_id: team[from].0.clone(),
            to_bot_id: team[to].0.clone(),
            origin_message_id: None,
            prompt: " 查一下 ".into(),
            mode: HandoffMode::Wait,
        })
    }

    fn finish(engine: &Engine, handoff: &Handoff, state: HandoffState) -> Handoff {
        let patch = HandoffPatch {
            state: Some(state),
            result_summary: Some("好了".into()),
            ..Default::default()
        };
        engine.update_handoff(&handoff.id, patch).unwrap()
    }

    fn state(engine: &Engine, handoff: &Handoff) -> HandoffState {
        engine.get_handoff(&handoff.id).unwrap().state
    }

    #[test]
    fn create_records_the_tree_and_emits_events() {
        let (engine, team) = team();
        let before = engine.event_head();
        let top = send(&engine, &team, 0, 1, None).unwrap();
        assert_eq!(
            (top.depth, &top.root_id, top.state),
            (1, &top.id, HandoffState::Running)
        );
        assert_eq!(top.prompt, "查一下");

        let child = send(&engine, &team, 1, 2, Some(&top)).unwrap();
        assert_eq!((child.depth, &child.root_id), (2, &top.id));
        assert_eq!(state(&engine, &top), HandoffState::Waiting);

        let kinds: Vec<_> = engine
            .events_after(before, 10)
            .unwrap()
            .into_iter()
            .map(|e| (e.kind, e.room_id.unwrap()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (EventKind::HandoffCreated, team[0].1.clone()),
                (EventKind::HandoffCreated, team[1].1.clone()),
                (EventKind::HandoffUpdated, team[0].1.clone()),
            ]
        );
        let tree = engine.get_handoff_tree(&top.id).unwrap();
        assert_eq!(
            tree.iter().map(|h| &h.id).collect::<Vec<_>>(),
            vec![&top.id, &child.id]
        );
    }

    #[test]
    fn refuses_self_disabled_loops_depth_and_fanout() {
        let (engine, team) = team();
        let err = |r: Result<Handoff>| r.unwrap_err().to_string();
        assert!(err(send(&engine, &team, 1, 1, None)).contains("自己"));

        let a = send(&engine, &team, 0, 1, None).unwrap();
        let b = send(&engine, &team, 1, 2, Some(&a)).unwrap();
        // 乙 → 主控、乙 → 甲 都是绕圈。
        assert!(err(send(&engine, &team, 2, 0, Some(&b))).contains("绕圈"));
        assert!(err(send(&engine, &team, 2, 1, Some(&b))).contains("绕圈"));
        // 上一级不是派给它的。
        assert!(err(send(&engine, &team, 3, 4, Some(&b))).contains("不是派给"));

        let c = send(&engine, &team, 2, 3, Some(&b)).unwrap();
        let d = send(&engine, &team, 3, 4, Some(&c)).unwrap();
        assert_eq!(d.depth, MAX_HANDOFF_DEPTH);
        assert!(err(send(&engine, &team, 4, 5, Some(&d))).contains("最多"));

        for _ in 1..MAX_HANDOFF_FANOUT {
            send(&engine, &team, 0, 2, None).unwrap();
        }
        assert!(err(send(&engine, &team, 0, 2, None)).contains("最多"));

        let (engine, team) = super::tests::team();
        let mut off = engine.list_bots().unwrap().remove(1);
        off.enabled = false;
        engine.store.write(|tx| bots::update(tx, &off)).unwrap();
        assert!(err(send(&engine, &team, 0, 1, None)).contains("停用"));
    }

    #[test]
    fn parent_waits_until_every_waited_child_has_a_result() {
        let (engine, team) = team();
        let top = send(&engine, &team, 0, 1, None).unwrap();
        let b = send(&engine, &team, 1, 2, Some(&top)).unwrap();
        let c = send(&engine, &team, 1, 3, Some(&top)).unwrap();
        assert_eq!(engine.handoff_wait_siblings(&b).unwrap().len(), 2);

        let done = finish(&engine, &b, HandoffState::Done);
        assert_eq!(done.result_summary, "好了");
        assert!(done.completed_at.is_some());
        assert_eq!(state(&engine, &top), HandoffState::Waiting);
        finish(&engine, &c, HandoffState::Failed);
        assert_eq!(state(&engine, &top), HandoffState::Running);

        // 有结果的不能再改。
        let again = HandoffPatch {
            state: Some(HandoffState::Running),
            ..Default::default()
        };
        assert!(engine.update_handoff(&b.id, again).is_err());
        let siblings = engine.handoff_wait_siblings(&c).unwrap();
        assert!(siblings.iter().all(|h| h.state.is_terminal()));
    }

    #[test]
    fn cancel_takes_the_whole_subtree_and_lists_filter() {
        let (engine, team) = team();
        let top = send(&engine, &team, 0, 1, None).unwrap();
        let mid = send(&engine, &team, 1, 2, Some(&top)).unwrap();
        let leaf = send(&engine, &team, 2, 3, Some(&mid)).unwrap();
        let other = send(&engine, &team, 1, 4, Some(&top)).unwrap();
        finish(&engine, &other, HandoffState::Done);

        let cancelled = engine.cancel_handoff_cascade(&mid.id).unwrap();
        let ids: Vec<_> = cancelled.iter().map(|h| &h.id).collect();
        assert_eq!(ids, vec![&mid.id, &leaf.id]);
        assert_eq!(state(&engine, &leaf), HandoffState::Cancelled);
        // 上一级没有别的活在等了。
        assert_eq!(state(&engine, &top), HandoffState::Running);
        assert!(engine.cancel_handoff_cascade(&mid.id).unwrap().is_empty());

        let all = engine.list_handoffs(&HandoffFilter::default()).unwrap();
        assert_eq!(all.len(), 4);
        let active = HandoffFilter {
            active_only: true,
            ..Default::default()
        };
        assert_eq!(engine.list_handoffs(&active).unwrap().len(), 1);
        let in_room = HandoffFilter {
            room_id: Some(team[4].1.clone()),
            limit: Some(5),
            ..Default::default()
        };
        assert_eq!(engine.list_handoffs(&in_room).unwrap()[0].id, other.id);
    }
}
