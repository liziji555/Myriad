//! 自我画像：`self_profile` 按格累计节点成绩，`profile_predictions` 存每个节点的预估和结果。

use crate::{Result, StoreError};
use rusqlite::{params, Connection, OptionalExtension, Row};
use sa_protocol::{BotId, CalibrationEntry, ProfileEntry};
use std::collections::BTreeMap;

const COLUMNS: &str =
    "form, role, lang, bot_id, model, n, success, cost_sum, time_sum, failures_json, updated_at";

/// 画像里的一格。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileKey {
    pub form: String,
    pub role: String,
    pub lang: String,
    pub bot_id: String,
    pub model: String,
}

/// 一组样本合起来的成绩。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Totals {
    pub n: u32,
    pub success: u32,
    pub cost_sum: f64,
    pub time_sum: i64,
}

/// 给一格加一个样本。
pub fn record(
    conn: &Connection,
    key: &ProfileKey,
    success: bool,
    cost: f64,
    time_ms: i64,
    failure_codes: &[&str],
    now: i64,
) -> Result<()> {
    let mut failures = get(conn, key)?.map(|e| e.failures).unwrap_or_default();
    for code in failure_codes {
        *failures.entry((*code).to_string()).or_default() += 1;
    }
    let failures_json = serde_json::to_string(&failures)
        .map_err(|e| StoreError::Corrupt(format!("失败签名统计无法序列化：{e}")))?;
    conn.execute(
        "INSERT INTO self_profile (form, role, lang, bot_id, model, n, success, cost_sum, time_sum, failures_json, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 1, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT (form, role, lang, bot_id, model) DO UPDATE SET
             n = n + 1,
             success = success + excluded.success,
             cost_sum = cost_sum + excluded.cost_sum,
             time_sum = time_sum + excluded.time_sum,
             failures_json = excluded.failures_json,
             updated_at = excluded.updated_at",
        params![
            key.form,
            key.role,
            key.lang,
            key.bot_id,
            key.model,
            i64::from(success),
            cost,
            time_ms,
            failures_json,
            now,
        ],
    )?;
    Ok(())
}

pub fn get(conn: &Connection, key: &ProfileKey) -> Result<Option<ProfileEntry>> {
    conn.query_row(
        &format!(
            "SELECT {COLUMNS} FROM self_profile
             WHERE form = ?1 AND role = ?2 AND lang = ?3 AND bot_id = ?4 AND model = ?5"
        ),
        params![key.form, key.role, key.lang, key.bot_id, key.model],
        read,
    )
    .optional()?
    .transpose()
}

/// 同一形态的全部样本合计。
pub fn form_totals(conn: &Connection, form: &str) -> Result<Totals> {
    Ok(conn.query_row(
        "SELECT COALESCE(SUM(n), 0), COALESCE(SUM(success), 0), COALESCE(SUM(cost_sum), 0), COALESCE(SUM(time_sum), 0)
         FROM self_profile WHERE form = ?1",
        [form],
        |row| {
            Ok(Totals {
                n: row.get::<_, i64>(0)?.try_into().unwrap_or(u32::MAX),
                success: row.get::<_, i64>(1)?.try_into().unwrap_or(u32::MAX),
                cost_sum: row.get(2)?,
                time_sum: row.get(3)?,
            })
        },
    )?)
}

/// 全部格子，样本多的在前。
pub fn list(conn: &Connection) -> Result<Vec<ProfileEntry>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM self_profile ORDER BY n DESC, updated_at DESC"
    ))?;
    let rows = stmt.query_map([], read)?;
    rows.map(|row| row?).collect()
}

/// 记下一个节点结束时它的预估和结果；同一个节点只记一次。
pub fn insert_prediction(
    conn: &Connection,
    node_id: &str,
    version_id: &str,
    predicted: f64,
    outcome: bool,
    now: i64,
) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO profile_predictions (node_id, version_id, predicted, outcome, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![node_id, version_id, predicted, i64::from(outcome), now],
    )?;
    Ok(())
}

/// 每个配置版本的 Brier 分数：预估成功率和实际结果（成功 1、失败 0）之差的平方的平均。
pub fn calibration(conn: &Connection) -> Result<Vec<CalibrationEntry>> {
    let mut stmt = conn.prepare(
        "SELECT version_id, COUNT(*), AVG((predicted - outcome) * (predicted - outcome)), MAX(created_at) AS last
         FROM profile_predictions GROUP BY version_id ORDER BY last DESC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(CalibrationEntry {
            version_id: row.get(0)?,
            n: row.get::<_, i64>(1)?.try_into().unwrap_or(u32::MAX),
            brier: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn read(row: &Row<'_>) -> rusqlite::Result<Result<ProfileEntry>> {
    let failures_json: String = row.get(9)?;
    let entry = ProfileEntry {
        form: row.get(0)?,
        role: row.get(1)?,
        lang: row.get(2)?,
        bot_id: BotId::from(row.get::<_, String>(3)?),
        model: row.get(4)?,
        n: row.get::<_, i64>(5)?.try_into().unwrap_or(u32::MAX),
        success: row.get::<_, i64>(6)?.try_into().unwrap_or(u32::MAX),
        cost_sum: row.get(7)?,
        time_sum_ms: row.get(8)?,
        failures: BTreeMap::new(),
        updated_at: row.get(10)?,
    };
    Ok(serde_json::from_str(&failures_json)
        .map(|failures| ProfileEntry { failures, ..entry })
        .map_err(|e| StoreError::Corrupt(format!("self_profile.failures_json 损坏：{e}"))))
}
