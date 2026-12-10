//! 进化候选（`candidates`）：父版本、候选版本、改法、改了哪一处、变更说明和状态。

use crate::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};
use sa_protocol::Millis;
use serde::{Deserialize, Serialize};

const COLUMNS: &str = "id, version_id, parent_version, method, item, entry, note, state, reason, \
                       created_by, created_at, updated_at";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub id: String,
    /// 候选版本的编号，例如 `v12`。
    pub version_id: String,
    pub parent_version: String,
    /// 改法，例如「文本梯度」「路由调整」。
    pub method: String,
    /// 改的那一项，例如 `prompts`。
    pub item: String,
    /// 那一项里改的条目（Bot ID、规则 ID）。
    pub entry: String,
    /// 变更说明：改了什么、为什么。
    pub note: String,
    /// `候选` 或 `淘汰`；后面的门和分级上线会接着往下走。
    pub state: String,
    pub reason: String,
    pub created_by: String,
    pub created_at: Millis,
    pub updated_at: Millis,
}

pub fn insert(conn: &Connection, c: &Candidate) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT INTO candidates ({COLUMNS}) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)"
        ),
        params![
            c.id,
            c.version_id,
            c.parent_version,
            c.method,
            c.item,
            c.entry,
            c.note,
            c.state,
            c.reason,
            c.created_by,
            c.created_at,
            c.updated_at,
        ],
    )?;
    Ok(())
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<Candidate>> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM candidates WHERE id = ?1"),
            [id],
            read,
        )
        .optional()?)
}

/// 新的在前。
pub fn list(conn: &Connection) -> Result<Vec<Candidate>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM candidates ORDER BY created_at DESC, id DESC"
    ))?;
    let rows = stmt.query_map([], read)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn set_state(
    conn: &Connection,
    id: &str,
    state: &str,
    reason: &str,
    now: Millis,
) -> Result<()> {
    conn.execute(
        "UPDATE candidates SET state = ?2, reason = ?3, updated_at = ?4 WHERE id = ?1",
        params![id, state, reason, now],
    )?;
    Ok(())
}

fn read(row: &Row<'_>) -> rusqlite::Result<Candidate> {
    Ok(Candidate {
        id: row.get(0)?,
        version_id: row.get(1)?,
        parent_version: row.get(2)?,
        method: row.get(3)?,
        item: row.get(4)?,
        entry: row.get(5)?,
        note: row.get(6)?,
        state: row.get(7)?,
        reason: row.get(8)?,
        created_by: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}
