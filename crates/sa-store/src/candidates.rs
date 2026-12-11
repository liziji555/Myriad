//! 进化候选（`candidates`）：父版本、候选版本、改法、改了哪一处、变更说明、状态与试用进度。

use crate::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};
use sa_protocol::Millis;
use serde::{Deserialize, Serialize};

const COLUMNS: &str = "id, version_id, parent_version, method, item, entry, note, state, reason, \
                       created_by, created_at, updated_at, rollback_version, trial_target, \
                       trial_completed, trial_failures, trial_consecutive_failures";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Candidate {
    pub id: String,
    /// 候选版本的编号，例如 `v12`。
    pub version_id: String,
    pub parent_version: String,
    /// 改法，例如 `text_gradient`、`routing`。
    pub method: String,
    /// 改的那一项，例如 `prompts`、`skills`、`plugins`。
    pub item: String,
    /// 那一项里改的条目（Bot ID、规则 ID、技能名、插件名）。
    pub entry: String,
    /// 变更说明：改了什么、为什么。
    pub note: String,
    /// `候选` / `试用` / `正式` / `淘汰`。
    pub state: String,
    pub reason: String,
    pub created_by: String,
    pub created_at: Millis,
    pub updated_at: Millis,
    /// 开启试用前的正式版本号，用于一键秒退或连续失败自动回滚。
    #[serde(default)]
    pub rollback_version: String,
    /// 试用目标单数（默认 5 单）。
    #[serde(default = "default_trial_target")]
    pub trial_target: u32,
    /// 试用已完成单数。
    #[serde(default)]
    pub trial_completed: u32,
    /// 试用累计失败单数。
    #[serde(default)]
    pub trial_failures: u32,
    /// 试用连续失败单数（达到 2 触发自动回滚）。
    #[serde(default)]
    pub trial_consecutive_failures: u32,
}

fn default_trial_target() -> u32 {
    5
}

pub fn insert(conn: &Connection, c: &Candidate) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT INTO candidates ({COLUMNS}) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)"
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
            c.rollback_version,
            c.trial_target,
            c.trial_completed,
            c.trial_failures,
            c.trial_consecutive_failures,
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

/// 查找当前处于指定状态（如「试用」）的候选。
pub fn find_by_state(conn: &Connection, state: &str) -> Result<Option<Candidate>> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {COLUMNS} FROM candidates WHERE state = ?1 ORDER BY updated_at DESC LIMIT 1"
            ),
            [state],
            read,
        )
        .optional()?)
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

pub fn start_trial(
    conn: &Connection,
    id: &str,
    state: &str,
    rollback_version: &str,
    trial_target: u32,
    now: Millis,
) -> Result<()> {
    conn.execute(
        "UPDATE candidates \
         SET state = ?2, rollback_version = ?3, trial_target = ?4, \
             trial_completed = 0, trial_failures = 0, trial_consecutive_failures = 0, \
             reason = '', updated_at = ?5 \
         WHERE id = ?1",
        params![id, state, rollback_version, trial_target, now],
    )?;
    Ok(())
}

pub fn update_trial_progress(
    conn: &Connection,
    id: &str,
    completed: u32,
    failures: u32,
    consecutive_failures: u32,
    now: Millis,
) -> Result<()> {
    conn.execute(
        "UPDATE candidates \
         SET trial_completed = ?2, trial_failures = ?3, trial_consecutive_failures = ?4, updated_at = ?5 \
         WHERE id = ?1",
        params![id, completed, failures, consecutive_failures, now],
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
        rollback_version: row.get(12)?,
        trial_target: row.get(13)?,
        trial_completed: row.get(14)?,
        trial_failures: row.get(15)?,
        trial_consecutive_failures: row.get(16)?,
    })
}
