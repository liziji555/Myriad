//! 回放任务（`replay_tasks`）：仓库、起始提交、指令和验收命令，P6 的回放器拿它在独立目录里重跑。
//! 每重跑一次在 `replay_runs` 里记一行结果。

use crate::Result;
use rusqlite::{params, Connection, OptionalExtension, Row};
use sa_protocol::{Millis, TaskId};
use serde::{Deserialize, Serialize};

const COLUMNS: &str = "id, suite, repo, start_commit, prompt, checks, source_task, created_at";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

pub fn get(conn: &Connection, id: &str) -> Result<Option<ReplayTask>> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM replay_tasks WHERE id = ?1"),
            [id],
            read,
        )
        .optional()?)
}

/// 删掉一道考卷和它的回放结果（移进留出集时用）。
pub fn delete(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM replay_runs WHERE replay_id = ?1", [id])?;
    conn.execute("DELETE FROM replay_tasks WHERE id = ?1", [id])?;
    Ok(())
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

const RUN_COLUMNS: &str =
    "id, replay_id, task_id, version_id, verdict, passed_before, cost_micros, \
     duration_ms, cassette_hits, cassette_misses, checks, note, created_at";

/// 一条验收命令重跑的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayCheck {
    pub command: String,
    pub passed: bool,
    /// 输出的最后一行（失败时是报错的第一行），最多 160 字。
    pub detail: String,
}

/// 一道考卷重跑一次的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayRun {
    pub id: String,
    pub replay_id: String,
    /// 重跑时开的任务，轨迹按它查；没开成时为空。
    pub task_id: Option<TaskId>,
    /// 跑的时候的正式配置版本。
    pub version_id: Option<String>,
    /// `passed`、`failed` 或 `error`（没跑起来）。
    pub verdict: String,
    /// 起始提交上验收命令是不是已经全过了；没查成时为空。
    pub passed_before: Option<bool>,
    pub cost_micros: i64,
    pub duration_ms: i64,
    pub cassette_hits: u64,
    pub cassette_misses: u64,
    pub checks: Vec<ReplayCheck>,
    pub note: String,
    pub created_at: Millis,
}

pub fn insert_run(conn: &Connection, run: &ReplayRun) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT INTO replay_runs ({RUN_COLUMNS}) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)"
        ),
        params![
            run.id,
            run.replay_id,
            run.task_id.as_ref().map(TaskId::as_str),
            run.version_id,
            run.verdict,
            run.passed_before,
            run.cost_micros,
            run.duration_ms,
            run.cassette_hits as i64,
            run.cassette_misses as i64,
            serde_json::to_string(&run.checks).unwrap_or_else(|_| "[]".into()),
            run.note,
            run.created_at,
        ],
    )?;
    Ok(())
}

/// 按跑的先后列出回放结果；`replay_id` 为空时列出全部。
pub fn list_runs(conn: &Connection, replay_id: Option<&str>) -> Result<Vec<ReplayRun>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {RUN_COLUMNS} FROM replay_runs WHERE ?1 IS NULL OR replay_id = ?1 \
         ORDER BY created_at, id"
    ))?;
    let rows = stmt.query_map([replay_id], read_run)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn read_run(row: &Row<'_>) -> rusqlite::Result<ReplayRun> {
    Ok(ReplayRun {
        id: row.get(0)?,
        replay_id: row.get(1)?,
        task_id: row.get::<_, Option<String>>(2)?.map(TaskId::from),
        version_id: row.get(3)?,
        verdict: row.get(4)?,
        passed_before: row.get(5)?,
        cost_micros: row.get(6)?,
        duration_ms: row.get(7)?,
        cassette_hits: row.get::<_, i64>(8)?.max(0) as u64,
        cassette_misses: row.get::<_, i64>(9)?.max(0) as u64,
        checks: serde_json::from_str(&row.get::<_, String>(10)?).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(10, rusqlite::types::Type::Text, Box::new(e))
        })?,
        note: row.get(11)?,
        created_at: row.get(12)?,
    })
}
