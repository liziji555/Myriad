//! Bot 之间的跨房间委派（协作树）。

use crate::{Result, StoreError};
use rusqlite::{params, Connection, OptionalExtension, Row};
use sa_protocol::{BotHandoff, BotId, HandoffId, HandoffMode, HandoffState, MessageId, RoomId};

const COLUMNS: &str = "id, root_id, parent_handoff_id, origin_room_id, target_room_id, from_bot_id, to_bot_id, origin_message_id, target_message_id, prompt, mode, state, result_summary, error, depth, created_at, updated_at, completed_at";

/// 还没结束的状态，写在 SQL 里用。
const OPEN: &str = "('pending', 'running', 'waiting')";

/// 写入一件新委派。`await_seq` 是接手方要看到的那条委派单的 `seq`。
pub fn insert(conn: &Connection, handoff: &BotHandoff, await_seq: i64) -> Result<()> {
    conn.execute(
        "INSERT INTO bot_handoffs (id, root_id, parent_handoff_id, origin_room_id, target_room_id, from_bot_id, to_bot_id, origin_message_id, target_message_id, await_seq, prompt, mode, state, result_summary, error, depth, created_at, updated_at, completed_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)",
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
            await_seq,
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

/// 用 `handoff` 的可变部分（状态、结果、错误、时间）覆盖已有的那一行。
pub fn update(conn: &Connection, handoff: &BotHandoff) -> Result<()> {
    let changed = conn.execute(
        "UPDATE bot_handoffs SET state = ?2, result_summary = ?3, error = ?4, updated_at = ?5, completed_at = ?6 WHERE id = ?1",
        params![
            handoff.id.as_str(),
            handoff.state.as_str(),
            handoff.result_summary,
            handoff.error,
            handoff.updated_at,
            handoff.completed_at,
        ],
    )?;
    if changed == 0 {
        return Err(StoreError::Corrupt(format!("委派 {} 不存在", handoff.id)));
    }
    Ok(())
}

/// 接手方接下来要看到哪一条才算接着在处理它（子任务的结果交回来了）。
pub fn set_await_seq(conn: &Connection, id: &HandoffId, seq: i64) -> Result<()> {
    conn.execute(
        "UPDATE bot_handoffs SET await_seq = ?2 WHERE id = ?1",
        params![id.as_str(), seq],
    )?;
    Ok(())
}

/// 记下这几件的结果已经汇报给发起方了。
pub fn mark_reported(conn: &Connection, ids: &[HandoffId]) -> Result<()> {
    let mut stmt = conn.prepare("UPDATE bot_handoffs SET reported = 1 WHERE id = ?1")?;
    for id in ids {
        stmt.execute([id.as_str()])?;
    }
    Ok(())
}

pub fn get(conn: &Connection, id: &HandoffId) -> Result<Option<BotHandoff>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM bot_handoffs WHERE id = ?1"),
        [id.as_str()],
        read_row,
    )
    .optional()?
    .transpose()
}

/// 结果是不是已经汇报过了。
pub fn reported(conn: &Connection, id: &HandoffId) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT reported FROM bot_handoffs WHERE id = ?1",
            [id.as_str()],
            |row| row.get::<_, bool>(0),
        )
        .optional()?
        .unwrap_or(false))
}

/// 投进接手房间的委派单是哪件委派的。
pub fn by_target_message(conn: &Connection, message_id: &MessageId) -> Result<Option<BotHandoff>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM bot_handoffs WHERE target_message_id = ?1"),
        [message_id.as_str()],
        read_row,
    )
    .optional()?
    .transpose()
}

/// 一棵协作树上的全部节点，按创建先后。
pub fn list_tree(conn: &Connection, root_id: &HandoffId) -> Result<Vec<BotHandoff>> {
    query(
        conn,
        &format!("SELECT {COLUMNS} FROM bot_handoffs WHERE root_id = ?1 ORDER BY created_at, id"),
        params![root_id.as_str()],
    )
}

/// 直接挂在 `parent` 下面的子委派，按创建先后。
pub fn list_children(conn: &Connection, parent: &HandoffId) -> Result<Vec<BotHandoff>> {
    query(
        conn,
        &format!(
            "SELECT {COLUMNS} FROM bot_handoffs WHERE parent_handoff_id = ?1 ORDER BY created_at, id"
        ),
        params![parent.as_str()],
    )
}

/// 在同一条回复里派出的顶层委派（没有上级委派），按创建先后。
pub fn list_top_level_from(
    conn: &Connection,
    origin_message: &MessageId,
) -> Result<Vec<BotHandoff>> {
    query(
        conn,
        &format!(
            "SELECT {COLUMNS} FROM bot_handoffs WHERE origin_message_id = ?1 AND parent_handoff_id IS NULL ORDER BY created_at, id"
        ),
        params![origin_message.as_str()],
    )
}

/// `parent` 下面还没结束、要等结果的子委派有几件。
pub fn count_open_waited_children(conn: &Connection, parent: &HandoffId) -> Result<i64> {
    Ok(conn.query_row(
        &format!(
            "SELECT COUNT(*) FROM bot_handoffs WHERE parent_handoff_id = ?1 AND mode = 'wait' AND state IN {OPEN}"
        ),
        [parent.as_str()],
        |row| row.get(0),
    )?)
}

/// `parent` 下面（顶层时按同一条回复）还没结束的子委派有几件，不分等不等结果。
pub fn count_open_siblings(
    conn: &Connection,
    parent: Option<&HandoffId>,
    origin_message: Option<&MessageId>,
) -> Result<i64> {
    let count = match (parent, origin_message) {
        (Some(parent), _) => conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM bot_handoffs WHERE parent_handoff_id = ?1 AND state IN {OPEN}"
            ),
            [parent.as_str()],
            |row| row.get(0),
        )?,
        (None, Some(message)) => conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM bot_handoffs WHERE origin_message_id = ?1 AND parent_handoff_id IS NULL AND state IN {OPEN}"
            ),
            [message.as_str()],
            |row| row.get(0),
        )?,
        (None, None) => 0,
    };
    Ok(count)
}

/// 交给 `bot_id`、在 `room_id` 里做、还没结束的委派，以及接手方要看到的那条消息的 `seq`。按创建先后。
pub fn list_open_for(
    conn: &Connection,
    room_id: &RoomId,
    bot_id: &BotId,
) -> Result<Vec<(BotHandoff, i64)>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS}, await_seq FROM bot_handoffs WHERE target_room_id = ?1 AND to_bot_id = ?2 AND state IN {OPEN} ORDER BY created_at, id"
    ))?;
    let rows = stmt.query_map(params![room_id.as_str(), bot_id.as_str()], |row| {
        Ok((read_row(row)?, row.get::<_, i64>(18)?))
    })?;
    rows.map(|row| {
        let (handoff, seq) = row?;
        Ok((handoff?, seq))
    })
    .collect()
}

/// `bot_id` 在 `room_id` 里现在正在处理的那件委派（最近的一件没结束的）。用来认出新派的活挂在哪件下面。
pub fn current_for(
    conn: &Connection,
    room_id: &RoomId,
    bot_id: &BotId,
) -> Result<Option<BotHandoff>> {
    conn.query_row(
        &format!(
            "SELECT {COLUMNS} FROM bot_handoffs WHERE target_room_id = ?1 AND to_bot_id = ?2 AND state IN ('running', 'waiting') ORDER BY created_at DESC, id DESC LIMIT 1"
        ),
        params![room_id.as_str(), bot_id.as_str()],
        read_row,
    )
    .optional()?
    .transpose()
}

/// 某个状态的全部委派，最早变成这个状态的在前。
pub fn list_in_state(conn: &Connection, state: HandoffState) -> Result<Vec<BotHandoff>> {
    query(
        conn,
        &format!("SELECT {COLUMNS} FROM bot_handoffs WHERE state = ?1 ORDER BY updated_at, id"),
        params![state.as_str()],
    )
}

/// 列表：可按房间（派活或干活的房间）筛，可只看没结束的。最新的在前，最多 `limit` 条。
pub fn list(
    conn: &Connection,
    room_id: Option<&RoomId>,
    active_only: bool,
    limit: u32,
) -> Result<Vec<BotHandoff>> {
    let active = if active_only {
        format!(" AND state IN {OPEN}")
    } else {
        String::new()
    };
    let sql = format!(
        "SELECT {COLUMNS} FROM bot_handoffs WHERE (?1 IS NULL OR origin_room_id = ?1 OR target_room_id = ?1){active} ORDER BY created_at DESC, id DESC LIMIT ?2"
    );
    query(conn, &sql, params![room_id.map(RoomId::as_str), limit])
}

fn query(conn: &Connection, sql: &str, params: impl rusqlite::Params) -> Result<Vec<BotHandoff>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params, read_row)?;
    rows.map(|row| row?).collect()
}

fn read_row(row: &Row<'_>) -> rusqlite::Result<Result<BotHandoff>> {
    let id: String = row.get(0)?;
    let mode: String = row.get(10)?;
    let state: String = row.get(11)?;
    let (Some(mode), Some(state)) = (HandoffMode::parse(&mode), HandoffState::parse(&state)) else {
        return Ok(Err(StoreError::Corrupt(format!(
            "委派 {id} 的方式或状态未知：{mode} / {state}"
        ))));
    };
    Ok(Ok(BotHandoff {
        id: HandoffId::from(id),
        root_id: HandoffId::from(row.get::<_, String>(1)?),
        parent_handoff_id: row.get::<_, Option<String>>(2)?.map(HandoffId::from),
        origin_room_id: RoomId::from(row.get::<_, String>(3)?),
        target_room_id: RoomId::from(row.get::<_, String>(4)?),
        from_bot_id: BotId::from(row.get::<_, String>(5)?),
        to_bot_id: BotId::from(row.get::<_, String>(6)?),
        origin_message_id: row.get::<_, Option<String>>(7)?.map(MessageId::from),
        target_message_id: row.get::<_, Option<String>>(8)?.map(MessageId::from),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;

    fn handoff(
        id: &str,
        parent: Option<&str>,
        root: &str,
        state: HandoffState,
        at: i64,
    ) -> BotHandoff {
        BotHandoff {
            id: HandoffId::from(id.to_string()),
            root_id: HandoffId::from(root.to_string()),
            parent_handoff_id: parent.map(|p| HandoffId::from(p.to_string())),
            origin_room_id: RoomId::from("room_a".to_string()),
            target_room_id: RoomId::from("room_b".to_string()),
            from_bot_id: BotId::from("bot_a".to_string()),
            to_bot_id: BotId::from("bot_b".to_string()),
            origin_message_id: Some(MessageId::from("msg_o".to_string())),
            target_message_id: Some(MessageId::from(format!("msg_{id}"))),
            prompt: "做点事".into(),
            mode: HandoffMode::Wait,
            state,
            result_summary: String::new(),
            error: String::new(),
            depth: if parent.is_some() { 2 } else { 1 },
            created_at: at,
            updated_at: at,
            completed_at: None,
        }
    }

    #[test]
    fn insert_get_update_and_query_a_tree() {
        let store = Store::open_in_memory().unwrap();
        store
            .write(|tx| {
                insert(
                    tx,
                    &handoff("hnd_1", None, "hnd_1", HandoffState::Waiting, 1),
                    5,
                )?;
                insert(
                    tx,
                    &handoff("hnd_2", Some("hnd_1"), "hnd_1", HandoffState::Running, 2),
                    7,
                )?;
                insert(
                    tx,
                    &handoff("hnd_3", Some("hnd_1"), "hnd_1", HandoffState::Done, 3),
                    9,
                )?;
                insert(
                    tx,
                    &handoff("hnd_9", None, "hnd_9", HandoffState::Running, 4),
                    11,
                )
            })
            .unwrap();

        store
            .read(|c| {
                let root = HandoffId::from("hnd_1".to_string());
                let tree = list_tree(c, &root)?;
                assert_eq!(
                    tree.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
                    ["hnd_1", "hnd_2", "hnd_3"]
                );
                assert_eq!(list_children(c, &root)?.len(), 2);
                assert_eq!(count_open_waited_children(c, &root)?, 1);
                assert_eq!(count_open_siblings(c, Some(&root), None)?, 1);
                let top = list_top_level_from(c, &MessageId::from("msg_o".to_string()))?;
                assert_eq!(top.len(), 2);

                let open = list_open_for(
                    c,
                    &RoomId::from("room_b".to_string()),
                    &BotId::from("bot_b".to_string()),
                )?;
                assert_eq!(
                    open.iter()
                        .map(|(h, seq)| (h.id.as_str(), *seq))
                        .collect::<Vec<_>>(),
                    [("hnd_1", 5), ("hnd_2", 7), ("hnd_9", 11)]
                );
                let current = current_for(
                    c,
                    &RoomId::from("room_b".to_string()),
                    &BotId::from("bot_b".to_string()),
                )?;
                assert_eq!(current.unwrap().id.as_str(), "hnd_9");
                let by_msg = by_target_message(c, &MessageId::from("msg_hnd_2".to_string()))?;
                assert_eq!(by_msg.unwrap().id.as_str(), "hnd_2");

                assert_eq!(list(c, None, true, 10)?.len(), 3);
                assert_eq!(list(c, None, false, 2)?.len(), 2);
                assert_eq!(
                    list(c, Some(&RoomId::from("room_x".to_string())), false, 10)?.len(),
                    0
                );
                Ok(())
            })
            .unwrap();

        store
            .write(|tx| {
                let mut done = get(tx, &HandoffId::from("hnd_2".to_string()))?.unwrap();
                done.state = HandoffState::Done;
                done.result_summary = "好了".into();
                done.completed_at = Some(10);
                update(tx, &done)?;
                set_await_seq(tx, &done.id, 42)?;
                mark_reported(tx, std::slice::from_ref(&done.id))
            })
            .unwrap();
        store
            .read(|c| {
                let id = HandoffId::from("hnd_2".to_string());
                let done = get(c, &id)?.unwrap();
                assert_eq!(done.state, HandoffState::Done);
                assert_eq!(done.result_summary, "好了");
                assert!(reported(c, &id)?);
                assert_eq!(count_open_waited_children(c, &done.root_id)?, 0);
                assert_eq!(list_in_state(c, HandoffState::Running)?.len(), 1);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn updating_a_missing_handoff_is_an_error() {
        let store = Store::open_in_memory().unwrap();
        let result =
            store.write(|tx| update(tx, &handoff("hnd_x", None, "hnd_x", HandoffState::Done, 1)));
        assert!(result.is_err());
    }
}
