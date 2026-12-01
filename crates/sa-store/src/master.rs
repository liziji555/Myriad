//! 主控决策表（`master_decisions`）持久层。

use crate::{Result, StoreError};
use rusqlite::{params, Connection, OptionalExtension, Row};
use sa_protocol::{
    MasterActionKind, MasterDecision, ModelTier, NodeId, RetryChangeKind, RoomId, TaskId,
};

const COLUMNS: &str = "id, room_id, task_id, step_id, node_id, action, reason, approach_kind, \
                       approach_key, approach_note, model_tier, created_at";

pub fn insert(conn: &Connection, decision: &MasterDecision, situation_json: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO master_decisions (id, room_id, task_id, step_id, node_id, action, reason,
                                       approach_kind, approach_key, approach_note, model_tier,
                                       situation_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![
            decision.id,
            decision.room_id.as_str(),
            decision.task_id.as_ref().map(TaskId::as_str),
            decision.step_id,
            decision.node_id.as_ref().map(NodeId::as_str),
            decision.action.as_str(),
            decision.reason,
            decision.approach_kind.as_str(),
            decision.approach_key,
            decision.approach_note,
            decision.model_tier.map(ModelTier::as_str),
            situation_json,
            decision.created_at,
        ],
    )?;
    Ok(())
}

pub fn list_for_task(conn: &Connection, task_id: &TaskId) -> Result<Vec<MasterDecision>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM master_decisions WHERE task_id = ?1 ORDER BY created_at ASC, id ASC"
    ))?;
    let rows = stmt.query_map([task_id.as_str()], read)?;
    rows.map(|r| r?).collect()
}

pub fn latest_retry_for_task(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Option<MasterDecision>> {
    conn.query_row(
        &format!(
            "SELECT {COLUMNS} FROM master_decisions
             WHERE task_id = ?1 AND action = 'retry'
             ORDER BY created_at DESC, id DESC LIMIT 1"
        ),
        [task_id.as_str()],
        read,
    )
    .optional()?
    .transpose()
}

fn read(row: &Row<'_>) -> rusqlite::Result<Result<MasterDecision>> {
    let id: String = row.get(0)?;
    let room_id: String = row.get(1)?;
    let task_id: Option<String> = row.get(2)?;
    let step_id: Option<String> = row.get(3)?;
    let node_id: Option<String> = row.get(4)?;
    let action: String = row.get(5)?;
    let reason: String = row.get(6)?;
    let approach_kind: String = row.get(7)?;
    let approach_key: String = row.get(8)?;
    let approach_note: String = row.get(9)?;
    let model_tier: Option<String> = row.get(10)?;
    let created_at: i64 = row.get(11)?;

    Ok((|| {
        let action = MasterActionKind::parse(&action)
            .ok_or_else(|| StoreError::Corrupt(format!("未知主控动作：{action}")))?;
        let approach_kind = RetryChangeKind::parse(&approach_kind)
            .ok_or_else(|| StoreError::Corrupt(format!("未知重试维度：{approach_kind}")))?;
        let model_tier = match model_tier {
            Some(s) => Some(
                ModelTier::parse(&s)
                    .ok_or_else(|| StoreError::Corrupt(format!("未知模型档位：{s}")))?,
            ),
            None => None,
        };
        Ok(MasterDecision {
            id,
            room_id: RoomId::from(room_id),
            task_id: task_id.map(TaskId::from),
            step_id,
            node_id: node_id.map(NodeId::from),
            action,
            reason,
            approach_kind,
            approach_key,
            approach_note,
            model_tier,
            created_at,
        })
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{rooms, tasks, Store};
    use sa_protocol::{Room, Sender, Task, TaskState};

    #[test]
    fn master_decisions_round_trip_and_query_latest_retry() {
        let store = Store::open_in_memory().unwrap();
        let room_id = RoomId::new();
        let task_id = TaskId::new();
        store
            .write(|tx| {
                rooms::insert(
                    tx,
                    &Room {
                        id: room_id.clone(),
                        name: "开发".into(),
                        member_bot_ids: vec![],
                        host_bot_id: None,
                        discussion: Default::default(),
                        rounds: 1,
                        share: None,
                        permission: Default::default(),
                        created_at: 1,
                        updated_at: 1,
                    },
                )?;
                tasks::insert(
                    tx,
                    &Task {
                        id: task_id.clone(),
                        room_id: room_id.clone(),
                        title: "t".into(),
                        scope: "s".into(),
                        acceptance: String::new(),
                        state: TaskState::Open,
                        owner_bot_id: None,
                        created_by: Sender::User,
                        note: String::new(),
                        workdir: None,
                        branch: None,
                        artifacts: vec![],
                        rev: 1,
                        created_at: 1,
                        updated_at: 1,
                    },
                )?;
                insert(
                    tx,
                    &MasterDecision {
                        id: "md_1".into(),
                        room_id: room_id.clone(),
                        task_id: Some(task_id.clone()),
                        step_id: Some("s1".into()),
                        node_id: None,
                        action: MasterActionKind::Retry,
                        reason: "换策略重试".into(),
                        approach_kind: RetryChangeKind::SwitchStrategy,
                        approach_key: "bot=b1|tier=strong|strategy=abc".into(),
                        approach_note: "换策略".into(),
                        model_tier: Some(ModelTier::Strong),
                        created_at: 100,
                    },
                    "{}",
                )?;
                insert(
                    tx,
                    &MasterDecision {
                        id: "md_2".into(),
                        room_id: room_id.clone(),
                        task_id: Some(task_id.clone()),
                        step_id: Some("s1".into()),
                        node_id: None,
                        action: MasterActionKind::GiveUp,
                        reason: "已达上限".into(),
                        approach_kind: RetryChangeKind::Initial,
                        approach_key: String::new(),
                        approach_note: String::new(),
                        model_tier: None,
                        created_at: 200,
                    },
                    "{}",
                )
            })
            .unwrap();

        let all = store.read(|conn| list_for_task(conn, &task_id)).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].action, MasterActionKind::Retry);
        assert_eq!(all[1].action, MasterActionKind::GiveUp);
        let latest = store
            .read(|conn| latest_retry_for_task(conn, &task_id))
            .unwrap()
            .unwrap();
        assert_eq!(latest.id, "md_1");
        assert_eq!(latest.model_tier, Some(ModelTier::Strong));
    }
}
