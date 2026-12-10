//! 回放任务（`replay_tasks`）：仓库、起始提交、指令和验收命令，P6 的回放器拿它在独立目录里重跑。

use crate::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};
use sa_protocol::{Millis, TaskId};
use serde::Serialize;

const COLUMNS: &str = "id, suite, repo, start_commit, prompt, checks, source_task, created_at";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplayTask {
    pub id: String,
    /// `baseline`（基础集）或 `history`（历史集）。
    pub suite: String,
    /// 从哪个工作目录开 worktree。
    pub repo: String,
    pub start_commit: String,
    pub prompt: String,
    /// 改之后要通过的验收命令，按计划顺序，每条单独跑（不拼成一行，免得 `||`、`set -e`、`#` 互相影响）。
    pub checks: Vec<String>,
    pub source_task: Option<TaskId>,
    pub created_at: Millis,
}

pub fn insert(conn: &Connection, task: &ReplayTask) -> Result<()> {
    conn.execute(
        &format!("INSERT INTO replay_tasks ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)"),
        params![
            task.id,
            task.suite,
            task.repo,
            task.start_commit,
            task.prompt,
            serde_json::to_string(&task.checks).unwrap_or_else(|_| "[]".into()),
            task.source_task.as_ref().map(TaskId::as_str),
            task.created_at,
        ],
    )?;
    Ok(())
}

pub fn by_source(conn: &Connection, source: &TaskId) -> Result<Option<ReplayTask>> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM replay_tasks WHERE source_task = ?1"),
            [source.as_str()],
            read,
        )
        .optional()?)
}

pub fn count(conn: &Connection, suite: &str) -> Result<u32> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM replay_tasks WHERE suite = ?1",
        [suite],
        |row| row.get(0),
    )?)
}

/// 按存进来的先后列出；`suite` 为空时列出全部。
pub fn list(conn: &Connection, suite: Option<&str>) -> Result<Vec<ReplayTask>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM replay_tasks WHERE ?1 IS NULL OR suite = ?1 ORDER BY created_at, id"
    ))?;
    let rows = stmt.query_map([suite], read)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn read(row: &Row<'_>) -> rusqlite::Result<ReplayTask> {
    Ok(ReplayTask {
        id: row.get(0)?,
        suite: row.get(1)?,
        repo: row.get(2)?,
        start_commit: row.get(3)?,
        prompt: row.get(4)?,
        checks: serde_json::from_str(&row.get::<_, String>(5)?).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(e))
        })?,
        source_task: row.get::<_, Option<String>>(6)?.map(TaskId::from),
        created_at: row.get(7)?,
    })
}
