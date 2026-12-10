//! 节点索引表（`nodes`）与失败签名表（`failure_signatures`）持久层。

use crate::{Result, StoreError};
use rusqlite::{params, Connection, OptionalExtension, Row};
use sa_protocol::{
    BotId, FailureCode, FailureSignature, FailureSignatureRecord, ModelTier, Node, NodeId,
    NodeSourceKind, NodeState, NodeVerdict, RoomId, TaskId,
};

const COLUMNS: &str = "id, source_kind, source_id, room_id, task_id, step_id, bot_id, version_id, \
                       state, verdict, verdict_note, signatures_json, retry_of, cost, started_at, \
                       ended_at, trajectory_path, model_tier";

pub fn insert(conn: &Connection, node: &Node) -> Result<()> {
    let signatures_json = serde_json::to_string(&node.signatures)
        .map_err(|e| StoreError::Corrupt(format!("节点失败签名无法序列化：{e}")))?;
    conn.execute(
        "INSERT INTO nodes (id, source_kind, source_id, room_id, task_id, step_id, bot_id,
                            version_id, state, verdict, verdict_note, signatures_json, retry_of,
                            cost, started_at, ended_at, trajectory_path, model_tier)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)",
        params![
            node.id.as_str(),
            node.source_kind.as_str(),
            node.source_id,
            node.room_id.as_str(),
            node.task_id.as_ref().map(TaskId::as_str),
            node.step_id,
            node.bot_id.as_str(),
            node.version_id,
            node.state.as_str(),
            node.verdict.map(NodeVerdict::as_str),
            node.verdict_note,
            signatures_json,
            node.retry_of.as_ref().map(NodeId::as_str),
            node.cost,
            node.started_at,
            node.ended_at,
            node.trajectory_path,
            node.model_tier.map(ModelTier::as_str),
        ],
    )?;
    Ok(())
}

pub fn update(conn: &Connection, node: &Node) -> Result<bool> {
    let signatures_json = serde_json::to_string(&node.signatures)
        .map_err(|e| StoreError::Corrupt(format!("节点失败签名无法序列化：{e}")))?;
    let changed = conn.execute(
        "UPDATE nodes
         SET state = ?2, verdict = ?3, verdict_note = ?4, signatures_json = ?5,
             cost = ?6, ended_at = ?7, trajectory_path = ?8
         WHERE id = ?1",
        params![
            node.id.as_str(),
            node.state.as_str(),
            node.verdict.map(NodeVerdict::as_str),
            node.verdict_note,
            signatures_json,
            node.cost,
            node.ended_at,
            node.trajectory_path,
        ],
    )?;
    Ok(changed > 0)
}

pub fn get(conn: &Connection, id: &NodeId) -> Result<Option<Node>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM nodes WHERE id = ?1"),
        [id.as_str()],
        read,
    )
    .optional()?
    .transpose()
}

pub fn by_source(conn: &Connection, kind: NodeSourceKind, source_id: &str) -> Result<Option<Node>> {
    conn.query_row(
        &format!(
            "SELECT {COLUMNS} FROM nodes WHERE source_kind = ?1 AND source_id = ?2
             ORDER BY started_at DESC, id DESC LIMIT 1"
        ),
        params![kind.as_str(), source_id],
        read,
    )
    .optional()?
    .transpose()
}

pub fn list_for_task(conn: &Connection, task_id: &TaskId) -> Result<Vec<Node>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM nodes WHERE task_id = ?1 ORDER BY started_at ASC, id ASC"
    ))?;
    let rows = stmt.query_map([task_id.as_str()], read)?;
    rows.map(|row| row?).collect()
}

/// 有轨迹文件的节点，新开始的在前；可按任务和开始时间过滤。
pub fn list_traced(
    conn: &Connection,
    task_id: Option<&TaskId>,
    since: Option<i64>,
    limit: u32,
) -> Result<Vec<Node>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM nodes
         WHERE trajectory_path != ''
           AND (?1 IS NULL OR task_id = ?1)
           AND (?2 IS NULL OR started_at >= ?2)
         ORDER BY started_at DESC, id DESC
         LIMIT ?3"
    ))?;
    let rows = stmt.query_map(
        params![task_id.map(TaskId::as_str), since, i64::from(limit)],
        read,
    )?;
    rows.map(|row| row?).collect()
}

/// 列出指定来源类型下尚未结束的节点（用于启动恢复时清理因异常退出残留的活跃节点）。
pub fn list_active_by_source_kind(conn: &Connection, kind: NodeSourceKind) -> Result<Vec<Node>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM nodes
         WHERE source_kind = ?1
           AND state NOT IN ('succeeded', 'failed', 'cancelled', 'timed_out', 'interrupted', 'reported')
         ORDER BY started_at ASC, id ASC"
    ))?;
    let rows = stmt.query_map([kind.as_str()], read)?;
    rows.map(|row| row?).collect()
}

/// 还没结束的节点里最早的开始时间。
pub fn oldest_active_start(conn: &Connection) -> Result<Option<i64>> {
    Ok(conn.query_row(
        "SELECT MIN(started_at) FROM nodes
         WHERE state NOT IN ('succeeded', 'failed', 'cancelled', 'timed_out', 'interrupted', 'reported')",
        [],
        |row| row.get(0),
    )?)
}

/// 同一房间同一 Bot 在 `node` 跑的这段时间里还有没有别的节点在跑。
pub fn overlaps_another(
    conn: &Connection,
    node: &Node,
    until: sa_protocol::Millis,
) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM nodes
             WHERE room_id = ?1 AND bot_id = ?2 AND id != ?3
               AND started_at <= ?4 AND (ended_at IS NULL OR ended_at >= ?5)
             LIMIT 1",
            params![
                node.room_id.as_str(),
                node.bot_id.as_str(),
                node.id.as_str(),
                until,
                node.started_at
            ],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// 按 `(code, detail_hash)` 累计失败签名出现次数与最近出现时间。
pub fn record_signature(
    conn: &Connection,
    sig: &FailureSignature,
    now: i64,
) -> Result<FailureSignatureRecord> {
    conn.execute(
        "INSERT INTO failure_signatures (code, detail_hash, detail, first_seen, last_seen, count)
         VALUES (?1, ?2, ?3, ?4, ?4, 1)
         ON CONFLICT(code, detail_hash) DO UPDATE SET
             detail = excluded.detail,
             last_seen = excluded.last_seen,
             count = failure_signatures.count + 1",
        params![sig.code.as_str(), sig.detail_hash, sig.detail, now],
    )?;
    crate::antigens::record_occurrence(conn, sig.code, &sig.detail_hash, now)?;
    conn.query_row(
        "SELECT code, detail_hash, detail, first_seen, last_seen, count
         FROM failure_signatures WHERE code = ?1 AND detail_hash = ?2",
        params![sig.code.as_str(), sig.detail_hash],
        read_signature,
    )?
}

pub fn list_signatures(
    conn: &Connection,
    code: Option<FailureCode>,
    limit: u32,
) -> Result<Vec<FailureSignatureRecord>> {
    let code_str = code.map(FailureCode::as_str);
    let mut stmt = conn.prepare(
        "SELECT code, detail_hash, detail, first_seen, last_seen, count
         FROM failure_signatures
         WHERE (?1 IS NULL OR code = ?1)
         ORDER BY count DESC, last_seen DESC
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![code_str, i64::from(limit)], read_signature)?;
    rows.map(|row| row?).collect()
}

/// 单个计划步骤持久化的客观验收检查结果（含实测通过/失败数与摘要；旧记录计数为 `None`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepCheckRecord {
    pub step_id: String,
    pub status: String,
    pub command: String,
    pub passed: Option<u32>,
    pub failed: Option<u32>,
    pub detail: String,
}

/// 批量记录任务各计划步骤的客观验收命令执行状态（`step_id`, `status`, `command`）。
pub fn upsert_step_checks(
    conn: &Connection,
    task_id: &TaskId,
    checks: &[(String, String, String)],
    now: i64,
) -> Result<()> {
    let records: Vec<StepCheckRecord> = checks
        .iter()
        .map(|(step_id, status, command)| StepCheckRecord {
            step_id: step_id.clone(),
            status: status.clone(),
            command: command.clone(),
            passed: None,
            failed: None,
            detail: String::new(),
        })
        .collect();
    upsert_step_check_records(conn, task_id, &records, now)
}

/// 批量记录任务各计划步骤的客观验收结果（含实测通过/失败计数与摘要）。
pub fn upsert_step_check_records(
    conn: &Connection,
    task_id: &TaskId,
    records: &[StepCheckRecord],
    now: i64,
) -> Result<()> {
    for rec in records {
        conn.execute(
            "INSERT INTO step_checks (task_id, step_id, status, command, passed, failed, detail, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(task_id, step_id) DO UPDATE SET
                 status = excluded.status,
                 command = excluded.command,
                 passed = excluded.passed,
                 failed = excluded.failed,
                 detail = excluded.detail,
                 updated_at = excluded.updated_at",
            params![
                task_id.as_str(),
                rec.step_id,
                rec.status,
                rec.command,
                rec.passed.map(i64::from),
                rec.failed.map(i64::from),
                rec.detail,
                now
            ],
        )?;
    }
    Ok(())
}

/// 查询任务各计划步骤最近一次持久化的客观验收命令状态：`step_id -> (status, command)`。
pub fn list_step_checks(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<std::collections::HashMap<String, (String, String)>> {
    let records = list_step_check_records(conn, task_id)?;
    Ok(records
        .into_iter()
        .map(|(k, v)| (k, (v.status, v.command)))
        .collect())
}

/// 查询任务各计划步骤最近一次持久化的客观验收完整记录（含实测计数与摘要）。
pub fn list_step_check_records(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<std::collections::HashMap<String, StepCheckRecord>> {
    let mut stmt = conn.prepare(
        "SELECT step_id, status, command, passed, failed, detail
         FROM step_checks WHERE task_id = ?1",
    )?;
    let rows = stmt.query_map([task_id.as_str()], |row| {
        let step_id: String = row.get(0)?;
        let status: String = row.get(1)?;
        let command: String = row.get(2)?;
        let passed: Option<i64> = row.get(3)?;
        let failed: Option<i64> = row.get(4)?;
        let detail: String = row.get(5)?;
        Ok(StepCheckRecord {
            step_id,
            status,
            command,
            passed: passed.and_then(|v| u32::try_from(v).ok()),
            failed: failed.and_then(|v| u32::try_from(v).ok()),
            detail,
        })
    })?;
    let mut out = std::collections::HashMap::new();
    for row in rows {
        let rec = row?;
        out.insert(rec.step_id.clone(), rec);
    }
    Ok(out)
}

fn read(row: &Row<'_>) -> rusqlite::Result<Result<Node>> {
    let id: String = row.get(0)?;
    let source_kind: String = row.get(1)?;
    let source_id: String = row.get(2)?;
    let room_id: String = row.get(3)?;
    let task_id: Option<String> = row.get(4)?;
    let step_id: Option<String> = row.get(5)?;
    let bot_id: String = row.get(6)?;
    let version_id: String = row.get(7)?;
    let state: String = row.get(8)?;
    let verdict: Option<String> = row.get(9)?;
    let verdict_note: String = row.get(10)?;
    let signatures_json: String = row.get(11)?;
    let retry_of: Option<String> = row.get(12)?;
    let cost: f64 = row.get(13)?;
    let started_at: i64 = row.get(14)?;
    let ended_at: Option<i64> = row.get(15)?;
    let trajectory_path: String = row.get(16)?;
    let model_tier: Option<String> = row.get(17)?;

    Ok((|| {
        let source_kind = NodeSourceKind::parse(&source_kind)
            .ok_or_else(|| StoreError::Corrupt(format!("未知节点来源：{source_kind}")))?;
        let state = NodeState::parse(&state)
            .ok_or_else(|| StoreError::Corrupt(format!("未知节点状态：{state}")))?;
        let verdict = match verdict {
            Some(v) => Some(
                NodeVerdict::parse(&v)
                    .ok_or_else(|| StoreError::Corrupt(format!("未知节点结论：{v}")))?,
            ),
            None => None,
        };
        let model_tier = match model_tier {
            Some(t) => Some(
                ModelTier::parse(&t)
                    .ok_or_else(|| StoreError::Corrupt(format!("未知模型档位：{t}")))?,
            ),
            None => None,
        };
        let signatures: Vec<FailureSignature> = serde_json::from_str(&signatures_json)
            .map_err(|e| StoreError::Corrupt(format!("nodes.signatures_json 损坏：{e}")))?;
        Ok(Node {
            id: NodeId::from(id),
            source_kind,
            source_id,
            room_id: RoomId::from(room_id),
            task_id: task_id.map(TaskId::from),
            step_id,
            bot_id: BotId::from(bot_id),
            version_id,
            model_tier,
            state,
            verdict,
            verdict_note,
            signatures,
            retry_of: retry_of.map(NodeId::from),
            cost,
            started_at,
            ended_at,
            trajectory_path,
        })
    })())
}

fn read_signature(row: &Row<'_>) -> rusqlite::Result<Result<FailureSignatureRecord>> {
    let code: String = row.get(0)?;
    let detail_hash: String = row.get(1)?;
    let detail: String = row.get(2)?;
    let first_seen: i64 = row.get(3)?;
    let last_seen: i64 = row.get(4)?;
    let count: i64 = row.get(5)?;
    Ok((|| {
        let code = FailureCode::parse(&code)
            .ok_or_else(|| StoreError::Corrupt(format!("未知失败签名代码：{code}")))?;
        let count = u64::try_from(count)
            .map_err(|_| StoreError::Corrupt(format!("失败签名计数无效：{count}")))?;
        Ok(FailureSignatureRecord {
            code,
            detail_hash,
            detail,
            first_seen,
            last_seen,
            count,
        })
    })())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{rooms, tasks, Store};
    use sa_protocol::{Room, Sender, Task, TaskState};

    #[test]
    fn nodes_and_failure_signatures_round_trip_and_increment() {
        let store = Store::open_in_memory().unwrap();
        let room_id = RoomId::new();
        let task_id = TaskId::new();
        let node_id = NodeId::new();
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
                        title: "节点测试".into(),
                        scope: "测节点表".into(),
                        acceptance: String::new(),
                        owner_bot_id: None,
                        state: TaskState::Working,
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
                let node = Node {
                    id: node_id.clone(),
                    source_kind: NodeSourceKind::TaskRun,
                    source_id: "run_1".into(),
                    room_id: room_id.clone(),
                    task_id: Some(task_id.clone()),
                    step_id: Some("s1".into()),
                    bot_id: BotId::from("bot_1".to_string()),
                    version_id: String::new(),
                    model_tier: None,
                    state: NodeState::Running,
                    verdict: None,
                    verdict_note: String::new(),
                    signatures: vec![],
                    retry_of: None,
                    cost: 0.0,
                    started_at: 10,
                    ended_at: None,
                    trajectory_path: String::new(),
                };
                insert(tx, &node)?;
                let sig = FailureSignature {
                    code: FailureCode::Test,
                    detail_hash: "abcd1234".into(),
                    detail: "cargo test failed".into(),
                };
                let r1 = record_signature(tx, &sig, 100)?;
                assert_eq!(r1.count, 1);
                let r2 = record_signature(tx, &sig, 200)?;
                assert_eq!(r2.count, 2);
                assert_eq!(r2.first_seen, 100);
                assert_eq!(r2.last_seen, 200);
                Ok(())
            })
            .unwrap();

        store
            .read(|conn| {
                let got = get(conn, &node_id)?.unwrap();
                assert_eq!(got.step_id.as_deref(), Some("s1"));
                assert_eq!(list_for_task(conn, &task_id)?.len(), 1);
                assert_eq!(
                    by_source(conn, NodeSourceKind::TaskRun, "run_1")?,
                    Some(got)
                );
                assert_eq!(list_signatures(conn, Some(FailureCode::Test), 10)?.len(), 1);
                Ok(())
            })
            .unwrap();
    }
}
