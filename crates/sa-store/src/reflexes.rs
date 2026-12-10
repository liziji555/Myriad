//! 反射规则和它们在各个会话里的状态、待送的提醒、命中记录。

use crate::{Result, StoreError};
use rusqlite::{params, Connection, OptionalExtension, Row};
use sa_protocol::{
    BotId, Millis, Reflex, ReflexEvent, ReflexId, ReflexKind, ReflexLifespan, ReflexMode, ReflexOp,
    RoomId,
};
use std::collections::HashMap;

const COLUMNS: &str = "id, name, kind, bot_id, room_id, event, tool, pattern, op, inputs_json, \
                       inhibitors_json, message, lifespan, enabled, created_at, updated_at, judge, mode";

/// 永久保持的规则的状态放在这个范围里，所有会话共用。
pub const PERMANENT_SCOPE: &str = "*";

/// 一条规则在一个范围里的状态。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReflexState {
    pub active: bool,
    pub seq: i64,
    pub chain_pos: u32,
    pub chain_seq: i64,
}

pub fn insert(conn: &Connection, reflex: &Reflex) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT INTO reflexes ({COLUMNS})
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)"
        ),
        params![
            reflex.id.as_str(),
            reflex.name,
            reflex.kind.as_str(),
            reflex.bot_id.as_ref().map(BotId::as_str),
            reflex.room_id.as_ref().map(RoomId::as_str),
            reflex.event.map(ReflexEvent::as_str),
            reflex.tool,
            reflex.pattern,
            reflex.op.as_str(),
            ids_json(&reflex.inputs),
            ids_json(&reflex.inhibitors),
            reflex.message,
            reflex.lifespan.as_str(),
            reflex.enabled,
            reflex.created_at,
            reflex.updated_at,
            reflex.judge,
            reflex.mode.as_str(),
        ],
    )?;
    Ok(())
}

/// 整条覆盖（`id` 和 `created_at` 不变）。没有这一条时返回 `false`。
pub fn update(conn: &Connection, reflex: &Reflex) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE reflexes SET name = ?2, kind = ?3, bot_id = ?4, room_id = ?5, event = ?6, tool = ?7,
                pattern = ?8, op = ?9, inputs_json = ?10, inhibitors_json = ?11, message = ?12,
                lifespan = ?13, enabled = ?14, updated_at = ?15, judge = ?16, mode = ?17
         WHERE id = ?1",
        params![
            reflex.id.as_str(),
            reflex.name,
            reflex.kind.as_str(),
            reflex.bot_id.as_ref().map(BotId::as_str),
            reflex.room_id.as_ref().map(RoomId::as_str),
            reflex.event.map(ReflexEvent::as_str),
            reflex.tool,
            reflex.pattern,
            reflex.op.as_str(),
            ids_json(&reflex.inputs),
            ids_json(&reflex.inhibitors),
            reflex.message,
            reflex.lifespan.as_str(),
            reflex.enabled,
            reflex.updated_at,
            reflex.judge,
            reflex.mode.as_str(),
        ],
    )?;
    Ok(changed > 0)
}

pub fn get(conn: &Connection, id: &ReflexId) -> Result<Option<Reflex>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM reflexes WHERE id = ?1"),
        [id.as_str()],
        read,
    )
    .optional()?
    .transpose()
}

/// 全部规则，先建的在前。
pub fn list(conn: &Connection) -> Result<Vec<Reflex>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM reflexes ORDER BY created_at, id"
    ))?;
    let rows = stmt.query_map([], read)?;
    rows.map(|row| row?).collect()
}

/// 删除一条。返回是否真的删掉了。别的规则里引用它的地方由调用方清掉。
pub fn delete(conn: &Connection, id: &ReflexId) -> Result<bool> {
    Ok(conn.execute("DELETE FROM reflexes WHERE id = ?1", [id.as_str()])? > 0)
}

/// 这几个范围里所有规则的状态。
pub fn states(
    conn: &Connection,
    scopes: &[&str],
) -> Result<HashMap<(String, ReflexId), ReflexState>> {
    let mut out = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT scope, reflex_id, active, seq, chain_pos, chain_seq FROM reflex_state WHERE scope = ?1",
    )?;
    for scope in scopes {
        let rows = stmt.query_map([scope], |row| {
            Ok((
                (
                    row.get::<_, String>(0)?,
                    ReflexId::from(row.get::<_, String>(1)?),
                ),
                ReflexState {
                    active: row.get(2)?,
                    seq: row.get(3)?,
                    chain_pos: row.get(4)?,
                    chain_seq: row.get(5)?,
                },
            ))
        })?;
        for row in rows {
            let (key, state) = row?;
            out.insert(key, state);
        }
    }
    Ok(out)
}

pub fn put_state(conn: &Connection, scope: &str, id: &ReflexId, state: ReflexState) -> Result<()> {
    conn.execute(
        "INSERT INTO reflex_state (scope, reflex_id, active, seq, chain_pos, chain_seq)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (scope, reflex_id) DO UPDATE SET
             active = excluded.active, seq = excluded.seq,
             chain_pos = excluded.chain_pos, chain_seq = excluded.chain_seq",
        params![
            scope,
            id.as_str(),
            state.active,
            state.seq,
            state.chain_pos,
            state.chain_seq
        ],
    )?;
    Ok(())
}

pub fn clear_state(conn: &Connection, scope: &str, id: &ReflexId) -> Result<()> {
    conn.execute(
        "DELETE FROM reflex_state WHERE scope = ?1 AND reflex_id = ?2",
        params![scope, id.as_str()],
    )?;
    Ok(())
}

/// 一条规则在所有范围里的状态都清掉（改写规则后从头算）。
pub fn reset_state(conn: &Connection, id: &ReflexId) -> Result<()> {
    conn.execute(
        "DELETE FROM reflex_state WHERE reflex_id = ?1",
        [id.as_str()],
    )?;
    Ok(())
}

/// 一轮结束：这个会话里只保持一轮的规则都灭掉。
pub fn end_turn(conn: &Connection, scope: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM reflex_state WHERE scope = ?1
           AND reflex_id IN (SELECT id FROM reflexes WHERE lifespan = 'turn')",
        [scope],
    )?;
    Ok(())
}

/// 下一个亮起顺序号。
pub fn next_seq(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(MAX(seq), MAX(chain_seq)), 0) + 1 FROM reflex_state",
        [],
        |row| row.get(0),
    )?)
}

pub fn push_pending(conn: &Connection, scope: &str, note: &str, now: Millis) -> Result<()> {
    conn.execute(
        "INSERT INTO reflex_pending (scope, note, created_at) VALUES (?1, ?2, ?3)",
        params![scope, note, now],
    )?;
    Ok(())
}

/// 有没有开着的规则。一条都没有时，每次事件都不用开写事务。
pub fn any_enabled(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM reflexes WHERE enabled = 1)",
        [],
        |row| row.get(0),
    )?)
}

/// 切换版本前的规则全集存一份，切换时间记为 `at`。
pub fn push_snapshot(conn: &Connection, at: Millis, reflexes: &[Reflex]) -> Result<()> {
    let json = serde_json::to_string(reflexes)
        .map_err(|e| StoreError::Corrupt(format!("规则快照无法序列化：{e}")))?;
    conn.execute(
        "INSERT INTO reflex_snapshots (activated_at, reflexes_json) VALUES (?1, ?2)",
        params![at, json],
    )?;
    Ok(())
}

/// `since` 之后第一次切换版本前的规则全集；之后没切换过时为 `None`。
pub fn snapshot_after(conn: &Connection, since: Millis) -> Result<Option<Vec<Reflex>>> {
    let json: Option<String> = conn
        .query_row(
            "SELECT reflexes_json FROM reflex_snapshots WHERE activated_at > ?1
             ORDER BY activated_at, rowid LIMIT 1",
            params![since],
            |row| row.get(0),
        )
        .optional()?;
    json.map(|j| {
        serde_json::from_str(&j)
            .map_err(|e| StoreError::Corrupt(format!("reflex_snapshots 损坏：{e}")))
    })
    .transpose()
}

pub fn has_snapshot_after(conn: &Connection, since: Millis) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM reflex_snapshots WHERE activated_at > ?1)",
        params![since],
        |row| row.get(0),
    )?)
}

/// 去掉在 `until` 及以前切换时存的快照（之后才开始的节点用不到它们）。
pub fn prune_snapshots(conn: &Connection, until: Millis) -> Result<()> {
    conn.execute(
        "DELETE FROM reflex_snapshots WHERE activated_at <= ?1",
        params![until],
    )?;
    Ok(())
}

/// 这个会话里有没有等着送的提醒。
pub fn has_pending(conn: &Connection, scope: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM reflex_pending WHERE scope = ?1)",
        [scope],
        |row| row.get(0),
    )?)
}

/// 取走这个会话里等着送的提醒，先存的在前。
pub fn take_pending(conn: &Connection, scope: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare("SELECT note FROM reflex_pending WHERE scope = ?1 ORDER BY id")?;
    let notes = stmt
        .query_map([scope], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    conn.execute("DELETE FROM reflex_pending WHERE scope = ?1", [scope])?;
    Ok(notes)
}

pub fn record_hit(
    conn: &Connection,
    id: &ReflexId,
    outcome: &str,
    room_id: Option<&RoomId>,
    bot_id: Option<&BotId>,
    now: Millis,
) -> Result<()> {
    conn.execute(
        "INSERT INTO reflex_hits (reflex_id, outcome, room_id, bot_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            id.as_str(),
            outcome,
            room_id.map(RoomId::as_str),
            bot_id.map(BotId::as_str),
            now
        ],
    )?;
    Ok(())
}

/// 每条规则最近一次命中的时间。
pub fn last_hits(conn: &Connection) -> Result<HashMap<ReflexId, Millis>> {
    let mut stmt =
        conn.prepare("SELECT reflex_id, MAX(created_at) FROM reflex_hits GROUP BY reflex_id")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            ReflexId::from(row.get::<_, String>(0)?),
            row.get::<_, Millis>(1)?,
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 这个 Bot 在这个房间里 `[from, to]` 之间被哪些规则拦下过。
pub fn blocked_between(
    conn: &Connection,
    room_id: &RoomId,
    bot_id: &BotId,
    from: Millis,
    to: Millis,
) -> Result<Vec<ReflexId>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT reflex_id FROM reflex_hits
         WHERE outcome = 'block' AND room_id = ?1 AND bot_id = ?2
           AND created_at >= ?3 AND created_at <= ?4
         ORDER BY reflex_id",
    )?;
    let rows = stmt.query_map(
        params![room_id.as_str(), bot_id.as_str(), from, to],
        |row| Ok(ReflexId::from(row.get::<_, String>(0)?)),
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 每条规则各种结果各命中了几次：`(规则, 结果) → 次数`。
pub fn hit_counts(conn: &Connection) -> Result<HashMap<(ReflexId, String), u32>> {
    let mut stmt = conn.prepare(
        "SELECT reflex_id, outcome, COUNT(*) FROM reflex_hits GROUP BY reflex_id, outcome",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            (
                ReflexId::from(row.get::<_, String>(0)?),
                row.get::<_, String>(1)?,
            ),
            row.get::<_, u32>(2)?,
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// 一条规则从 `since` 起各种结果各几次。
pub fn hits_since(conn: &Connection, id: &ReflexId, since: Millis) -> Result<HashMap<String, u32>> {
    let mut stmt = conn.prepare(
        "SELECT outcome, COUNT(*) FROM reflex_hits
         WHERE reflex_id = ?1 AND created_at >= ?2 GROUP BY outcome",
    )?;
    let rows = stmt.query_map(params![id.as_str(), since], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn ids_json(ids: &[ReflexId]) -> String {
    serde_json::to_string(ids).expect("ID 列表总能序列化")
}

fn read(row: &Row<'_>) -> rusqlite::Result<Result<Reflex>> {
    let id: String = row.get(0)?;
    let kind: String = row.get(2)?;
    let event: Option<String> = row.get(5)?;
    let op: String = row.get(8)?;
    let lifespan: String = row.get(12)?;
    let mode: String = row.get(17)?;
    let corrupt = |what: &str| {
        Ok(Err(StoreError::Corrupt(format!(
            "反射规则 {id} 的{what}未知"
        ))))
    };
    let Some(kind) = ReflexKind::parse(&kind) else {
        return corrupt("种类");
    };
    let event = match event.as_deref().map(ReflexEvent::parse) {
        None => None,
        Some(Some(event)) => Some(event),
        Some(None) => return corrupt("事件"),
    };
    let (Some(op), Some(lifespan)) = (ReflexOp::parse(&op), ReflexLifespan::parse(&lifespan))
    else {
        return corrupt("组合方式或保持时长");
    };
    let Some(mode) = ReflexMode::parse(&mode) else {
        return corrupt("拦截方式");
    };
    let ids = |i| -> rusqlite::Result<Result<Vec<ReflexId>>> {
        let text: String = row.get(i)?;
        Ok(serde_json::from_str(&text)
            .map_err(|e| StoreError::Corrupt(format!("反射规则 {id} 的引用列表坏了：{e}"))))
    };
    let inputs = match ids(9)? {
        Ok(v) => v,
        Err(e) => return Ok(Err(e)),
    };
    let inhibitors = match ids(10)? {
        Ok(v) => v,
        Err(e) => return Ok(Err(e)),
    };
    Ok(Ok(Reflex {
        judge: row.get(16)?,
        id: ReflexId::from(id.clone()),
        name: row.get(1)?,
        kind,
        bot_id: row.get::<_, Option<String>>(3)?.map(BotId::from),
        room_id: row.get::<_, Option<String>>(4)?.map(RoomId::from),
        event,
        tool: row.get(6)?,
        pattern: row.get(7)?,
        op,
        inputs,
        inhibitors,
        message: row.get(11)?,
        lifespan,
        enabled: row.get(13)?,
        mode,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;

    fn reflex(name: &str, lifespan: ReflexLifespan) -> Reflex {
        Reflex {
            judge: None,
            id: ReflexId::new(),
            name: name.into(),
            kind: ReflexKind::Sensor,
            bot_id: None,
            room_id: None,
            event: Some(ReflexEvent::ToolResult),
            tool: Some("git_*".into()),
            pattern: Some("conflict".into()),
            op: ReflexOp::Or,
            inputs: vec![ReflexId::new()],
            inhibitors: vec![],
            message: "先解决冲突".into(),
            lifespan,
            enabled: true,
            mode: ReflexMode::Observe,
            created_at: 1,
            updated_at: 2,
        }
    }

    #[test]
    fn reflexes_round_trip_and_bad_rows_are_reported() {
        let store = Store::open_in_memory().unwrap();
        let mut one = reflex("冲突", ReflexLifespan::Session);
        store.write(|tx| insert(tx, &one)).unwrap();
        assert_eq!(store.read(|c| get(c, &one.id)).unwrap(), Some(one.clone()));
        assert!(store.read(any_enabled).unwrap());

        one.enabled = false;
        one.inputs.clear();
        assert!(store.write(|tx| update(tx, &one)).unwrap());
        assert_eq!(store.read(list).unwrap(), vec![one.clone()]);
        assert!(!store.read(any_enabled).unwrap());

        store
            .write(|tx| {
                tx.execute("UPDATE reflexes SET kind = 'nope'", [])?;
                Ok(())
            })
            .unwrap();
        assert!(matches!(
            store.read(|c| get(c, &one.id)),
            Err(StoreError::Corrupt(_))
        ));
        assert!(store.write(|tx| delete(tx, &one.id)).unwrap());
        assert!(!store.write(|tx| delete(tx, &one.id)).unwrap());
    }

    #[test]
    fn turn_state_ends_with_the_turn_and_pending_notes_are_taken_once() {
        let store = Store::open_in_memory().unwrap();
        let turn = reflex("一轮", ReflexLifespan::Turn);
        let session = reflex("会话", ReflexLifespan::Session);
        let on = ReflexState {
            active: true,
            seq: 3,
            ..Default::default()
        };
        store
            .write(|tx| {
                insert(tx, &turn)?;
                insert(tx, &session)?;
                put_state(tx, "s1", &turn.id, on)?;
                put_state(tx, "s1", &session.id, on)?;
                put_state(tx, "s2", &turn.id, on)?;
                end_turn(tx, "s1")
            })
            .unwrap();
        let states = store.read(|c| states(c, &["s1", "s2"])).unwrap();
        assert_eq!(states.len(), 2);
        assert!(states.contains_key(&("s1".into(), session.id.clone())));
        assert!(states.contains_key(&("s2".into(), turn.id.clone())));
        assert_eq!(store.read(next_seq).unwrap(), 4);

        store
            .write(|tx| {
                push_pending(tx, "s1", "一", 1)?;
                push_pending(tx, "s1", "二", 2)?;
                push_pending(tx, "s2", "别处", 3)
            })
            .unwrap();
        assert!(store.read(|c| has_pending(c, "s1")).unwrap());
        assert_eq!(
            store.write(|tx| take_pending(tx, "s1")).unwrap(),
            vec!["一", "二"]
        );
        assert!(!store.read(|c| has_pending(c, "s1")).unwrap());
        assert!(store.read(|c| has_pending(c, "s2")).unwrap());
    }

    #[test]
    fn hits_are_counted_per_outcome_and_go_with_their_rule() {
        let store = Store::open_in_memory().unwrap();
        let one = reflex("冲突", ReflexLifespan::Session);
        store
            .write(|tx| {
                insert(tx, &one)?;
                record_hit(tx, &one.id, "block", None, None, 1)?;
                record_hit(tx, &one.id, "block", None, None, 2)?;
                record_hit(tx, &one.id, "pass", None, None, 3)
            })
            .unwrap();
        let counts = store.read(hit_counts).unwrap();
        assert_eq!(counts[&(one.id.clone(), "block".into())], 2);
        assert_eq!(counts[&(one.id.clone(), "pass".into())], 1);
        store.write(|tx| delete(tx, &one.id)).unwrap();
        assert!(store.read(hit_counts).unwrap().is_empty());
    }
}
