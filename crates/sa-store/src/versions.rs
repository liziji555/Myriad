//! 配置版本：内容寻址的对象、版本索引和当前正式版本（`HEAD`）。

use crate::{Result, StoreError};
use rusqlite::{params, Connection, OptionalExtension, Row};
use sa_protocol::ConfigVersion;

const COLUMNS: &str =
    "id, hash, parents_json, core, state, created_by, change, method, items_json, created_at";

/// 存一个对象。同样的哈希已经有了就什么都不做：写过的对象不会被改。
pub fn put_object(conn: &Connection, hash: &str, body: &str) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO version_objects (hash, body) VALUES (?1, ?2)",
        params![hash, body],
    )?;
    Ok(())
}

pub fn get_object(conn: &Connection, hash: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT body FROM version_objects WHERE hash = ?1",
            [hash],
            |row| row.get(0),
        )
        .optional()?)
}

/// 下一个版本的编号（`v<编号>` 里的数字）。
pub fn next_number(conn: &Connection) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM versions",
        [],
        |row| row.get(0),
    )?)
}

pub fn insert(conn: &Connection, seq: i64, version: &ConfigVersion) -> Result<()> {
    conn.execute(
        &format!(
            "INSERT INTO versions (seq, {COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)"
        ),
        params![
            seq,
            version.id,
            version.hash,
            to_json(&version.parents)?,
            version.core,
            version.state,
            version.created_by,
            version.change,
            version.method,
            to_json(&version.items)?,
            version.created_at,
        ],
    )?;
    Ok(())
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<ConfigVersion>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM versions WHERE id = ?1"),
        [id],
        read,
    )
    .optional()?
    .transpose()
}

/// 全部版本，新的在前。
pub fn list(conn: &Connection) -> Result<Vec<ConfigVersion>> {
    let mut stmt = conn.prepare(&format!("SELECT {COLUMNS} FROM versions ORDER BY seq DESC"))?;
    let rows = stmt.query_map([], read)?;
    rows.map(|row| row?).collect()
}

pub fn head(conn: &Connection) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT version_id FROM version_head WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn set_head(conn: &Connection, id: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO version_head (singleton, version_id) VALUES (1, ?1)
         ON CONFLICT(singleton) DO UPDATE SET version_id = excluded.version_id",
        [id],
    )?;
    Ok(())
}

pub fn set_state(conn: &Connection, id: &str, state: &str) -> Result<()> {
    conn.execute("UPDATE versions SET state = ?2 WHERE id = ?1", [id, state])?;
    Ok(())
}

fn read(row: &Row<'_>) -> rusqlite::Result<Result<ConfigVersion>> {
    let parents: String = row.get(2)?;
    let items: String = row.get(8)?;
    let parse = || -> Result<ConfigVersion> {
        Ok(ConfigVersion {
            id: row.get(0)?,
            hash: row.get(1)?,
            parents: serde_json::from_str(&parents)
                .map_err(|e| StoreError::Corrupt(format!("版本的 parents 坏了：{e}")))?,
            core: row.get(3)?,
            state: row.get(4)?,
            created_by: row.get(5)?,
            change: row.get(6)?,
            method: row.get(7)?,
            items: serde_json::from_str(&items)
                .map_err(|e| StoreError::Corrupt(format!("版本的 items 坏了：{e}")))?,
            created_at: row.get(9)?,
            active: false,
        })
    };
    Ok(parse())
}

fn to_json<T: serde::Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|e| StoreError::Corrupt(e.to_string()))
}
