//! 跨房间派活的记录：谁派给谁、在哪个房间做、现在怎么样了。

use crate::{Result, StoreError};
use rusqlite::{params, Connection, OptionalExtension, Row};
use sa_protocol::{BotId, Handoff, HandoffId, HandoffMode, HandoffState, MessageId, RoomId};

const COLUMNS: &str = "id, root_id, parent_handoff_id, origin_room_id, target_room_id, \
                       from_bot_id, to_bot_id, origin_message_id, target_message_id, prompt, \
                       mode, state, result_summary, error, depth, created_at, updated_at, \
                       completed_at";

const OPEN: &str = "state NOT IN ('done', 'failed', 'cancelled')";

/// 列表的筛选条件。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    /// 只要派活房间或干活房间是它的。
    pub room_id: Option<RoomId>,
    /// 只要还没有结果的。
    pub active_only: bool,
    /// 最多几条，取最新的。`None` 不限。
    pub limit: Option<u32>,
}

pub fn insert(conn: &Connection, handoff: &Handoff) -> Result<()> {
    conn.execute(
        "INSERT INTO bot_handoffs (id, root_id, parent_handoff_id, origin_room_id, target_room_id,
                                   from_bot_id, to_bot_id, origin_message_id, target_message_id, prompt,
                                   mode, state, result_summary, error, depth, created_at, updated_at,
                                   completed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            handoff.id.as_str(),
            handoff.root_id.as_str(),
            handoff.parent_handoff_id.as_ref().map(HandoffId::as_str),
            handoff.origin_room_id.as_str(),
            handoff.target_room_id.as_str(),
            handoff.from_bot_id.as_str(),
            handoff.to_bot_id.as_str(),
            handoff.origin_message_id.as_ref().map(MessageId::as_str),
            handoff.target_message_id.as_ref().map(MessageId::as_str),
            handoff.prompt,
            handoff.mode.as_str(),
            handoff.state.as_str(),
            handoff.result_summary,
            handoff.error,
            handoff.depth,
            handoff.created_at,
            handoff.updated_at,
            handoff.completed_at,
        ],
    )?;
    Ok(())
}

/// 覆盖会变的那几列。没有这一条时返回 `false`。
pub fn update(conn: &Connection, handoff: &Handoff) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE bot_handoffs SET target_message_id = ?2, state = ?3, result_summary = ?4, error = ?5,
                updated_at = ?6, completed_at = ?7
         WHERE id = ?1",
        params![
            handoff.id.as_str(),
            handoff.target_message_id.as_ref().map(MessageId::as_str),
            handoff.state.as_str(),
            handoff.result_summary,
            handoff.error,
            handoff.updated_at,
            handoff.completed_at,
        ],
    )?;
    Ok(changed > 0)
}

pub fn get(conn: &Connection, id: &HandoffId) -> Result<Option<Handoff>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM bot_handoffs WHERE id = ?1"),
        [id.as_str()],
        read,
    )
    .optional()?
    .transpose()
}

/// 先派的在前。给了 `limit` 时取最新的那几条。
pub fn list(conn: &Connection, filter: &Filter) -> Result<Vec<Handoff>> {
    let room = filter.room_id.as_ref().map(RoomId::as_str);
    let active = if filter.active_only { OPEN } else { "1" };
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM bot_handoffs
         WHERE (?1 IS NULL OR origin_room_id = ?1 OR target_room_id = ?1) AND {active}
         ORDER BY created_at DESC, id DESC LIMIT ?2"
    ))?;
    let limit = filter.limit.map_or(-1, i64::from);
    let rows = stmt.query_map(params![room, limit], read)?;
    let mut out = rows.map(|row| row?).collect::<Result<Vec<_>>>()?;
    out.reverse();
    Ok(out)
}

/// 一整棵派活树，先派的在前。
pub fn tree(conn: &Connection, root: &HandoffId) -> Result<Vec<Handoff>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM bot_handoffs WHERE root_id = ?1 ORDER BY created_at, id"
    ))?;
    let rows = stmt.query_map([root.as_str()], read)?;
    rows.map(|row| row?).collect()
}

/// 直接的下一级，先派的在前。
pub fn children(conn: &Connection, parent: &HandoffId) -> Result<Vec<Handoff>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM bot_handoffs WHERE parent_handoff_id = ?1 ORDER BY created_at, id"
    ))?;
    let rows = stmt.query_map([parent.as_str()], read)?;
    rows.map(|row| row?).collect()
}

/// 这一级下面还有几个要等的活没有结果。
pub fn open_wait_children(conn: &Connection, parent: &HandoffId) -> Result<u32> {
    Ok(conn.query_row(
        &format!(
            "SELECT COUNT(*) FROM bot_handoffs
             WHERE parent_handoff_id = ?1 AND mode = 'wait' AND {OPEN}"
        ),
        [parent.as_str()],
        |row| row.get(0),
    )?)
}

/// 和它一起派出去、要等结果的那一批（包括它自己），先派的在前。
/// 有上一级的按上一级算；从人的一句话直接派出来的，按那条消息和派活的 Bot 算。
pub fn wait_siblings(conn: &Connection, handoff: &Handoff) -> Result<Vec<Handoff>> {
    let (clause, key) = match (&handoff.parent_handoff_id, &handoff.origin_message_id) {
        (Some(parent), _) => ("parent_handoff_id = ?1", parent.as_str()),
        (None, Some(message)) => (
            "parent_handoff_id IS NULL AND origin_message_id = ?1",
            message.as_str(),
        ),
        (None, None) => ("id = ?1", handoff.id.as_str()),
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM bot_handoffs
         WHERE {clause} AND from_bot_id = ?2 AND mode = 'wait' ORDER BY created_at, id"
    ))?;
    let rows = stmt.query_map(params![key, handoff.from_bot_id.as_str()], read)?;
    rows.map(|row| row?).collect()
}

fn read(row: &Row<'_>) -> rusqlite::Result<Result<Handoff>> {
    let id: String = row.get(0)?;
    let mode: String = row.get(10)?;
    let state: String = row.get(11)?;
    let (Some(mode), Some(state)) = (HandoffMode::parse(&mode), HandoffState::parse(&state)) else {
        return Ok(Err(StoreError::Corrupt(format!(
            "派活记录 {id} 的方式或状态未知：{mode} / {state}"
        ))));
    };
    let opt = |i| row.get::<_, Option<String>>(i);
    Ok(Ok(Handoff {
        id: HandoffId::from(id),
        root_id: HandoffId::from(row.get::<_, String>(1)?),
        parent_handoff_id: opt(2)?.map(HandoffId::from),
        origin_room_id: RoomId::from(row.get::<_, String>(3)?),
        target_room_id: RoomId::from(row.get::<_, String>(4)?),
        from_bot_id: BotId::from(row.get::<_, String>(5)?),
        to_bot_id: BotId::from(row.get::<_, String>(6)?),
        origin_message_id: opt(7)?.map(MessageId::from),
        target_message_id: opt(8)?.map(MessageId::from),
        prompt: row.get(9)?,
        mode,
        state,
        result_summary: row.get(12)?,
        error: row.get(13)?,
        depth: row.get(14)?,
        created_at: row.get(15)?,
        updated_at: row.get(16)?,
        completed_at: row.get(17)?,
    }))
}
