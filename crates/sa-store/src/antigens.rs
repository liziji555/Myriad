//! 失败免疫（E5）：失败签名每次出现的时间，和据此给主 Bot 起草的规则。

use crate::Result;
use rusqlite::{params, Connection, OptionalExtension};
use sa_protocol::{FailureCode, Millis, ReflexId};

/// 起草了、还没告诉主 Bot 的规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftNotice {
    pub reflex_id: ReflexId,
    pub code: String,
    pub detail: String,
    pub occurrences: u32,
}

pub fn record_occurrence(
    conn: &Connection,
    code: FailureCode,
    detail_hash: &str,
    at: Millis,
) -> Result<()> {
    conn.execute(
        "INSERT INTO failure_occurrences (code, detail_hash, seen_at) VALUES (?1, ?2, ?3)",
        params![code.as_str(), detail_hash, at],
    )?;
    Ok(())
}

/// 从 `since`（含）起这个签名出现了几次。
pub fn occurrences_since(
    conn: &Connection,
    code: FailureCode,
    detail_hash: &str,
    since: Millis,
) -> Result<u32> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM failure_occurrences
         WHERE code = ?1 AND detail_hash = ?2 AND seen_at >= ?3",
        params![code.as_str(), detail_hash, since],
        |row| row.get(0),
    )?)
}

/// 这个签名最近一份草稿：还在就是 `Open`，被删了就是删的时间。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastDraft {
    Open,
    Closed(Millis),
}

pub fn last_draft(
    conn: &Connection,
    code: FailureCode,
    detail_hash: &str,
) -> Result<Option<LastDraft>> {
    Ok(conn
        .query_row(
            "SELECT reflex_id IS NOT NULL, COALESCE(closed_at, created_at) FROM reflex_drafts
             WHERE code = ?1 AND detail_hash = ?2
             ORDER BY created_at DESC, id DESC LIMIT 1",
            params![code.as_str(), detail_hash],
            |row| {
                Ok(if row.get::<_, bool>(0)? {
                    LastDraft::Open
                } else {
                    LastDraft::Closed(row.get(1)?)
                })
            },
        )
        .optional()?)
}

/// 规则要被删了：它要是哪份草稿，记下删的时间。要在删规则之前调。
pub fn close_draft(conn: &Connection, reflex_id: &ReflexId, now: Millis) -> Result<()> {
    conn.execute(
        "UPDATE reflex_drafts SET closed_at = ?2 WHERE reflex_id = ?1",
        params![reflex_id.as_str(), now],
    )?;
    Ok(())
}

pub fn insert_draft(
    conn: &Connection,
    code: FailureCode,
    detail_hash: &str,
    detail: &str,
    reflex_id: &ReflexId,
    occurrences: u32,
    now: Millis,
) -> Result<()> {
    conn.execute(
        "INSERT INTO reflex_drafts (code, detail_hash, detail, reflex_id, occurrences, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            code.as_str(),
            detail_hash,
            detail,
            reflex_id.as_str(),
            occurrences,
            now
        ],
    )?;
    Ok(())
}

/// 取走还没告诉主 Bot 的草稿，先起草的在前。规则已经被删了的不再提。
pub fn take_unannounced(conn: &Connection, now: Millis) -> Result<Vec<DraftNotice>> {
    let mut stmt = conn.prepare(
        "SELECT reflex_id, code, detail, occurrences FROM reflex_drafts
         WHERE announced_at IS NULL AND reflex_id IS NOT NULL
         ORDER BY created_at, id",
    )?;
    let notices = stmt
        .query_map([], |row| {
            Ok(DraftNotice {
                reflex_id: ReflexId::from(row.get::<_, String>(0)?),
                code: row.get(1)?,
                detail: row.get(2)?,
                occurrences: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    conn.execute(
        "UPDATE reflex_drafts SET announced_at = ?1 WHERE announced_at IS NULL",
        [now],
    )?;
    Ok(notices)
}
