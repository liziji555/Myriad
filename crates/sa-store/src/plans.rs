//! 任务计划的持久存储：`plans` 表每次修改一行，按 `revision` 递增。

use crate::{Result, StoreError};
use rusqlite::{params, Connection, OptionalExtension, Row};
use sa_protocol::{PlanRevision, PlanStep, PlanStepDiff, TaskId};

const COLUMNS: &str = "task_id, revision, steps_json, reason, diff_json, created_at, estimate_json";

pub fn insert(conn: &Connection, plan: &PlanRevision) -> Result<()> {
    let steps_json = serde_json::to_string(&plan.steps)
        .map_err(|e| StoreError::Corrupt(format!("计划步骤无法序列化为 JSON：{e}")))?;
    let diff_json = serde_json::to_string(&plan.diff)
        .map_err(|e| StoreError::Corrupt(format!("计划差异无法序列化为 JSON：{e}")))?;
    let estimate_json = match &plan.estimate {
        Some(estimate) => serde_json::to_string(estimate)
            .map_err(|e| StoreError::Corrupt(format!("计划预估无法序列化为 JSON：{e}")))?,
        None => String::new(),
    };
    conn.execute(
        "INSERT INTO plans (task_id, revision, steps_json, reason, diff_json, created_at, estimate_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            plan.task_id.as_str(),
            i64::from(plan.revision),
            steps_json,
            plan.reason,
            diff_json,
            plan.created_at,
            estimate_json,
        ],
    )?;
    Ok(())
}

/// 任务的最新一版计划；还没有建过计划时返回 `None`。
pub fn latest(conn: &Connection, task_id: &TaskId) -> Result<Option<PlanRevision>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM plans WHERE task_id = ?1 ORDER BY revision DESC LIMIT 1"),
        [task_id.as_str()],
        read,
    )
    .optional()?
    .transpose()
}

/// 任务的全部计划修订，按 `revision` 升序。
pub fn list(conn: &Connection, task_id: &TaskId) -> Result<Vec<PlanRevision>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM plans WHERE task_id = ?1 ORDER BY revision ASC"
    ))?;
    let rows = stmt.query_map([task_id.as_str()], read)?;
    rows.map(|row| row?).collect()
}

/// 房间里所有已建计划任务的最新一版计划（含已完成任务），一次查出避免 N+1。
pub fn latest_in_room(
    conn: &Connection,
    room_id: &sa_protocol::RoomId,
) -> Result<Vec<PlanRevision>> {
    let mut stmt = conn.prepare(
        "SELECT p.task_id, p.revision, p.steps_json, p.reason, p.diff_json, p.created_at,
                p.estimate_json
         FROM plans p
         INNER JOIN tasks t ON t.id = p.task_id
         WHERE t.room_id = ?1
           AND p.revision = (
               SELECT MAX(p2.revision) FROM plans p2 WHERE p2.task_id = p.task_id
           )
         ORDER BY t.created_at ASC, t.id ASC",
    )?;
    let rows = stmt.query_map([room_id.as_str()], read)?;
    rows.map(|row| row?).collect()
}

fn read(row: &Row<'_>) -> rusqlite::Result<Result<PlanRevision>> {
    let task_id: String = row.get(0)?;
    let revision: i64 = row.get(1)?;
    let steps_json: String = row.get(2)?;
    let reason: String = row.get(3)?;
    let diff_json: String = row.get(4)?;
    let created_at: i64 = row.get(5)?;
    let estimate_json: String = row.get(6)?;
    Ok((|| {
        let revision = u32::try_from(revision)
            .map_err(|_| StoreError::Corrupt(format!("计划版本号无效：{revision}")))?;
        let steps: Vec<PlanStep> = serde_json::from_str(&steps_json)
            .map_err(|e| StoreError::Corrupt(format!("plans.steps_json 损坏：{e}")))?;
        let diff: Vec<PlanStepDiff> = serde_json::from_str(&diff_json)
            .map_err(|e| StoreError::Corrupt(format!("plans.diff_json 损坏：{e}")))?;
        // 预估只是参考，旧格式读不出来时当作没有，不让整份计划读不出来。
        let estimate = if estimate_json.is_empty() {
            None
        } else {
            serde_json::from_str(&estimate_json).ok()
        };
        Ok(PlanRevision {
            task_id: TaskId::from(task_id),
            revision,
            steps,
            reason,
            diff,
            created_at,
            estimate,
        })
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{rooms, tasks, Store};
    use sa_protocol::{
        PlanStepChangeKind, Room, RoomId, Sender, StepBudget, StepEffect, StepStatus, Task,
        TaskState,
    };

    #[test]
    fn plans_round_trip_and_order_by_revision() {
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
                        host_bot_id: None,
                        member_bot_ids: vec![],
                        permission: Default::default(),
                        discussion: Default::default(),
                        rounds: 2,
                        share: None,
                        created_at: 1,
                        updated_at: 1,
                    },
                )?;
                tasks::insert(
                    tx,
                    &Task {
                        id: task_id.clone(),
                        room_id: room_id.clone(),
                        title: "计划测试".into(),
                        scope: "测计划表".into(),
                        acceptance: String::new(),
                        owner_bot_id: None,
                        state: TaskState::Draft,
                        note: String::new(),
                        created_by: Sender::User,
                        workdir: None,
                        branch: None,
                        artifacts: vec![],
                        rev: 0,
                        created_at: 1,
                        updated_at: 1,
                    },
                )?;
                Ok(())
            })
            .unwrap();

        let rev1 = PlanRevision {
            task_id: task_id.clone(),
            revision: 1,
            steps: vec![PlanStep {
                id: "s1".into(),
                goal: "查代码".into(),
                role: "读代码".into(),
                needs: vec![],
                effect: StepEffect::Read,
                touches: vec!["crates/sa-store".into()],
                check: "给出文件和行号".into(),
                budget: Some(StepBudget {
                    cny: Some(0.5),
                    minutes: Some(5),
                }),
                fallback: "换更强模型".into(),
                status: StepStatus::Pending,
                outcome: String::new(),
            }],
            reason: "初始计划".into(),
            diff: vec![PlanStepDiff {
                step_id: "s1".into(),
                kind: PlanStepChangeKind::Added,
                summary: "新增步骤：查代码".into(),
            }],
            created_at: 100,
            estimate: None,
        };
        let mut rev2 = rev1.clone();
        rev2.revision = 2;
        rev2.steps[0].status = StepStatus::Done;
        rev2.steps[0].outcome = "已定位到 src/plans.rs".into();
        rev2.reason = "完成第一步".into();
        rev2.created_at = 200;

        store
            .write(|tx| {
                insert(tx, &rev1)?;
                insert(tx, &rev2)?;
                Ok(())
            })
            .unwrap();

        store
            .read(|conn| {
                assert_eq!(latest(conn, &task_id)?, Some(rev2.clone()));
                assert_eq!(list(conn, &task_id)?, vec![rev1.clone(), rev2.clone()]);
                Ok(())
            })
            .unwrap();
    }
}
