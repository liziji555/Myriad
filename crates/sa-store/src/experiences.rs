//! 经验库：`experiences` 存策略、技能和抗体，`knowledge_pages` 存知识页；
//! 两张表都挂了三字切分的全文索引，中文也能按片段搜。

use crate::{Result, StoreError};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use sa_protocol::{
    Experience, ExperienceId, ExperienceKind, ExperienceOrigin, ExperienceState, FailureCode,
    KnowledgeId, KnowledgePage, TaskId,
};

const COLUMNS: &str = "id, kind, origin, state, body, code, detail_hash, source_task, evidence_json, uses, wins, created_at, updated_at, scope, cites";
const SCORE: &str = "((wins + 1.0) / (uses + 2.0))";
const PAGE_COLUMNS: &str = "id, title, body, evidence_json, source_task, created_at, updated_at";
/// 三字切分的全文索引搜不了两个字以下的词，这种词改用 LIKE。
const MIN_FTS_CHARS: usize = 3;

pub fn insert(conn: &Connection, e: &Experience, body_key: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO experiences (id, kind, origin, state, body, body_key, code, detail_hash, source_task, evidence_json, uses, wins, created_at, updated_at, scope)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            e.id.as_str(),
            e.kind.as_str(),
            e.origin.as_str(),
            e.state.as_str(),
            e.body,
            body_key,
            e.code.map(FailureCode::as_str),
            e.detail_hash,
            e.source_task.as_ref().map(TaskId::as_str),
            to_json(&e.evidence)?,
            e.uses,
            e.wins,
            e.created_at,
            e.updated_at,
            e.scope,
        ],
    )?;
    Ok(())
}

/// 删掉一条经验，全文索引跟着删。返回是不是真有这条。
pub fn delete(conn: &Connection, id: &ExperienceId) -> Result<bool> {
    Ok(conn.execute("DELETE FROM experiences WHERE id = ?1", [id.as_str()])? > 0)
}

pub fn get(conn: &Connection, id: &ExperienceId) -> Result<Option<Experience>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM experiences WHERE id = ?1"),
        [id.as_str()],
        read,
    )
    .optional()?
    .transpose()
}

/// 有没有哪条经验（不分种类、状态）的证据里有 `item`。
pub fn has_evidence(conn: &Connection, item: &str) -> Result<bool> {
    let quoted = serde_json::to_string(item).map_err(|e| StoreError::Corrupt(e.to_string()))?;
    Ok(conn
        .query_row(
            "SELECT 1 FROM experiences WHERE instr(evidence_json, ?1) > 0 LIMIT 1",
            [quoted],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// 同一种类里归一化后内容相同的那条。
pub fn find_by_key(
    conn: &Connection,
    kind: ExperienceKind,
    body_key: &str,
) -> Result<Option<Experience>> {
    conn.query_row(
        &format!("SELECT {COLUMNS} FROM experiences WHERE kind = ?1 AND body_key = ?2"),
        params![kind.as_str(), body_key],
        read,
    )
    .optional()?
    .transpose()
}

/// 同一种类、同一失败签名下的条目（不分状态），找语义上重复的用。新的在前，最多 `limit` 条。
pub fn list_scope(
    conn: &Connection,
    kind: ExperienceKind,
    code: Option<FailureCode>,
    detail_hash: Option<&str>,
    limit: u32,
) -> Result<Vec<Experience>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM experiences WHERE kind = ?1 AND code IS ?2 AND detail_hash IS ?3
         ORDER BY updated_at DESC LIMIT ?4"
    ))?;
    let rows = stmt.query_map(
        params![
            kind.as_str(),
            code.map(FailureCode::as_str),
            detail_hash,
            limit
        ],
        read,
    )?;
    rows.map(|row| row?).collect()
}

/// 你亲口定下、现在生效的规矩：全局的和这个项目的，取最新的 `limit` 条，先定的在前。
pub fn user_rules(conn: &Connection, scope: Option<&str>, limit: u32) -> Result<Vec<Experience>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM experiences
         WHERE kind = 'strategy' AND origin = 'user' AND state = 'active' AND code IS NULL
           AND (scope IS NULL OR scope = ?1)
         ORDER BY created_at DESC, id DESC LIMIT ?2"
    ))?;
    let rows = stmt.query_map(params![scope, limit], read)?;
    let mut rules = rows.map(|row| row?).collect::<Result<Vec<_>>>()?;
    rules.reverse();
    Ok(rules)
}

/// 按状态列出，成绩好的、新的在前。
pub fn list(
    conn: &Connection,
    state: Option<ExperienceState>,
    limit: u32,
) -> Result<Vec<Experience>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM experiences
         WHERE ?1 IS NULL OR state = ?1
         ORDER BY {SCORE} DESC, updated_at DESC LIMIT ?2"
    ))?;
    let rows = stmt.query_map(params![state.map(ExperienceState::as_str), limit], read)?;
    rows.map(|row| row?).collect()
}

/// 针对一个失败签名的生效经验：签名完全对上的在前，其次同一种失败，各自按成绩排。
pub fn for_signature(
    conn: &Connection,
    code: FailureCode,
    detail_hash: &str,
    limit: u32,
) -> Result<Vec<Experience>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM experiences
         WHERE state = 'active' AND code = ?1 AND (detail_hash IS NULL OR detail_hash = ?2)
         ORDER BY (detail_hash IS NOT NULL) DESC, {SCORE} DESC, updated_at DESC LIMIT ?3"
    ))?;
    let rows = stmt.query_map(params![code.as_str(), detail_hash, limit], read)?;
    rows.map(|row| row?).collect()
}

/// 按文字搜生效的经验：全文相关度乘上成绩，越相关、成绩越好越靠前。
pub fn search(conn: &Connection, terms: &[String], limit: u32) -> Result<Vec<Experience>> {
    if terms.is_empty() {
        return Ok(vec![]);
    }
    let (sql, args) = if uses_fts(terms) {
        (
            format!(
                "SELECT {} FROM experiences_fts JOIN experiences e ON e.rowid = experiences_fts.rowid
                 WHERE experiences_fts MATCH ?1 AND e.state = 'active'
                 ORDER BY bm25(experiences_fts) * ((e.wins + 1.0) / (e.uses + 2.0)), e.updated_at DESC LIMIT ?2",
                prefixed("e", COLUMNS)
            ),
            vec![fts_query(terms), limit.to_string()],
        )
    } else {
        let (clause, mut args) = like_clause(&["body"], terms, 1);
        let n = args.len() + 1;
        args.push(limit.to_string());
        (
            format!(
                "SELECT {COLUMNS} FROM experiences WHERE state = 'active' AND {clause}
                 ORDER BY {SCORE} DESC, updated_at DESC LIMIT ?{n}"
            ),
            args,
        )
    };
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args), read)?;
    rows.map(|row| row?).collect()
}

/// 每轮开始前提前带上的经验：生效的策略和抗体，你写的，或者用过至少 2 次、胜率不低于六成的；
/// 全局的和 `scope` 这个项目的，和 `terms` 里任一个词沾边，越相关、成绩越好越靠前。
/// 跳过已经整段写进提示词的那 `skip_rules` 条你定的规矩（和 [`user_rules`] 取的是同样最新的几条）。词都不到 3 个字就不查。
pub fn proactive(
    conn: &Connection,
    terms: &[String],
    scope: Option<&str>,
    skip_rules: u32,
    limit: u32,
) -> Result<Vec<Experience>> {
    let terms: Vec<String> = terms
        .iter()
        .filter(|t| t.chars().count() >= MIN_FTS_CHARS)
        .cloned()
        .collect();
    if terms.is_empty() {
        return Ok(vec![]);
    }
    let query = terms
        .iter()
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" OR ");
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM experiences_fts JOIN experiences e ON e.rowid = experiences_fts.rowid
         WHERE experiences_fts MATCH ?1 AND e.state = 'active' AND e.kind != 'skill'
           AND (e.scope IS NULL OR e.scope = ?2)
           AND (e.origin = 'user' OR (e.uses >= 2 AND e.wins * 10 >= e.uses * 6))
           AND e.id NOT IN (SELECT id FROM experiences
             WHERE kind = 'strategy' AND origin = 'user' AND state = 'active' AND code IS NULL
               AND (scope IS NULL OR scope = ?2)
             ORDER BY created_at DESC, id DESC LIMIT ?3)
         ORDER BY bm25(experiences_fts) * ((e.wins + 1.0) / (e.uses + 2.0)), e.updated_at DESC LIMIT ?4",
        prefixed("e", COLUMNS)
    ))?;
    let rows = stmt.query_map(params![query, scope, skip_rules, limit], read)?;
    rows.map(|row| row?).collect()
}

/// 提前带上的这些经验，这一轮没再犯对应的错：各记一次。不动成绩和更新时间。
pub fn record_cites(conn: &Connection, ids: &[ExperienceId]) -> Result<()> {
    for id in ids {
        conn.execute(
            "UPDATE experiences SET cites = cites + 1 WHERE id = ?1",
            [id.as_str()],
        )?;
    }
    Ok(())
}

pub fn set_state(
    conn: &Connection,
    id: &ExperienceId,
    state: ExperienceState,
    now: i64,
) -> Result<bool> {
    Ok(conn.execute(
        "UPDATE experiences SET state = ?2, updated_at = ?3 WHERE id = ?1",
        params![id.as_str(), state.as_str(), now],
    )? > 0)
}

/// 用过一次：`won` 表示用了之后这一步成了。
pub fn record_use(conn: &Connection, id: &ExperienceId, won: bool, now: i64) -> Result<bool> {
    Ok(conn.execute(
        "UPDATE experiences SET uses = uses + 1, wins = wins + ?2, updated_at = ?3 WHERE id = ?1",
        params![id.as_str(), i64::from(won), now],
    )? > 0)
}

/// 同一条经验又被提了一次：把新证据并进去。
pub fn set_evidence(
    conn: &Connection,
    id: &ExperienceId,
    evidence: &[String],
    now: i64,
) -> Result<()> {
    conn.execute(
        "UPDATE experiences SET evidence_json = ?2, updated_at = ?3 WHERE id = ?1",
        params![id.as_str(), to_json(evidence)?, now],
    )?;
    Ok(())
}

pub fn insert_page(conn: &Connection, page: &KnowledgePage) -> Result<()> {
    conn.execute(
        "INSERT INTO knowledge_pages (id, title, body, evidence_json, source_task, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            page.id.as_str(),
            page.title,
            page.body,
            to_json(&page.evidence)?,
            page.source_task.as_ref().map(TaskId::as_str),
            page.created_at,
            page.updated_at,
        ],
    )?;
    Ok(())
}

pub fn get_page(conn: &Connection, id: &KnowledgeId) -> Result<Option<KnowledgePage>> {
    conn.query_row(
        &format!("SELECT {PAGE_COLUMNS} FROM knowledge_pages WHERE id = ?1"),
        [id.as_str()],
        read_page,
    )
    .optional()?
    .transpose()
}

/// 知识页，新的在前；给了词就按标题和正文搜。
pub fn list_pages(conn: &Connection, terms: &[String], limit: u32) -> Result<Vec<KnowledgePage>> {
    let (sql, args) = if terms.is_empty() {
        (
            format!("SELECT {PAGE_COLUMNS} FROM knowledge_pages ORDER BY updated_at DESC LIMIT ?1"),
            vec![limit.to_string()],
        )
    } else if uses_fts(terms) {
        (
            format!(
                "SELECT {} FROM knowledge_fts JOIN knowledge_pages k ON k.rowid = knowledge_fts.rowid
                 WHERE knowledge_fts MATCH ?1 ORDER BY bm25(knowledge_fts), k.updated_at DESC LIMIT ?2",
                prefixed("k", PAGE_COLUMNS)
            ),
            vec![fts_query(terms), limit.to_string()],
        )
    } else {
        let (clause, mut args) = like_clause(&["title", "body"], terms, 1);
        let n = args.len() + 1;
        args.push(limit.to_string());
        (
            format!(
                "SELECT {PAGE_COLUMNS} FROM knowledge_pages WHERE {clause}
                 ORDER BY updated_at DESC LIMIT ?{n}"
            ),
            args,
        )
    };
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args), read_page)?;
    rows.map(|row| row?).collect()
}

fn uses_fts(terms: &[String]) -> bool {
    terms.iter().all(|t| t.chars().count() >= MIN_FTS_CHARS)
}

/// 每个词当成一个短语，全部都要出现。
fn fts_query(terms: &[String]) -> String {
    terms
        .iter()
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 每个词都要在某一列里出现。
fn like_clause(columns: &[&str], terms: &[String], first: usize) -> (String, Vec<String>) {
    let mut clauses = vec![];
    let mut args = vec![];
    for (i, term) in terms.iter().enumerate() {
        let n = first + i;
        let any = columns
            .iter()
            .map(|c| format!("{c} LIKE ?{n} ESCAPE '\\'"))
            .collect::<Vec<_>>()
            .join(" OR ");
        clauses.push(format!("({any})"));
        let escaped = term
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        args.push(format!("%{escaped}%"));
    }
    (clauses.join(" AND "), args)
}

fn prefixed(alias: &str, columns: &str) -> String {
    columns
        .split(", ")
        .map(|c| format!("{alias}.{c}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn to_json(evidence: &[String]) -> Result<String> {
    serde_json::to_string(evidence).map_err(|e| StoreError::Corrupt(format!("证据无法序列化：{e}")))
}

fn from_json(id: &str, raw: &str) -> Result<Vec<String>> {
    serde_json::from_str(raw).map_err(|e| StoreError::Corrupt(format!("{id} 的证据损坏：{e}")))
}

fn read(row: &Row<'_>) -> rusqlite::Result<Result<Experience>> {
    let id: String = row.get(0)?;
    let kind: String = row.get(1)?;
    let origin: String = row.get(2)?;
    let state: String = row.get(3)?;
    let code: Option<String> = row.get(5)?;
    let evidence: String = row.get(8)?;
    let (Some(kind), Some(origin), Some(state)) = (
        ExperienceKind::parse(&kind),
        ExperienceOrigin::parse(&origin),
        ExperienceState::parse(&state),
    ) else {
        return Ok(Err(StoreError::Corrupt(format!(
            "经验 {id} 的种类、来源或状态未知"
        ))));
    };
    let code = match code.as_deref().map(FailureCode::parse) {
        None => None,
        Some(Some(code)) => Some(code),
        Some(None) => {
            return Ok(Err(StoreError::Corrupt(format!(
                "经验 {id} 的失败签名未知"
            ))))
        }
    };
    let evidence = match from_json(&id, &evidence) {
        Ok(evidence) => evidence,
        Err(error) => return Ok(Err(error)),
    };
    let uses: u32 = row.get(9)?;
    let wins: u32 = row.get(10)?;
    Ok(Ok(Experience {
        id: ExperienceId::from(id),
        kind,
        origin,
        state,
        body: row.get(4)?,
        code,
        detail_hash: row.get(6)?,
        source_task: row.get::<_, Option<String>>(7)?.map(TaskId::from),
        evidence,
        uses,
        wins,
        score: (f64::from(wins) + 1.0) / (f64::from(uses) + 2.0),
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
        scope: row.get(13)?,
        cites: row.get(14)?,
    }))
}

fn read_page(row: &Row<'_>) -> rusqlite::Result<Result<KnowledgePage>> {
    let id: String = row.get(0)?;
    let evidence: String = row.get(3)?;
    let evidence = match from_json(&id, &evidence) {
        Ok(evidence) => evidence,
        Err(error) => return Ok(Err(error)),
    };
    Ok(Ok(KnowledgePage {
        id: KnowledgeId::from(id),
        title: row.get(1)?,
        body: row.get(2)?,
        evidence,
        source_task: row.get::<_, Option<String>>(4)?.map(TaskId::from),
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    }))
}
