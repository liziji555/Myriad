//! T4-1：闲时大扫除（Sleep-time Memory Tidy）。
//!
//! 在空闲时或用户手动触发时，零 LLM 成本整理经验库：
//! 1. **合并相似条目**：非用户手写的同类/同签名/同作用域经验中，字符 3-gram Jaccard 相似度 > 0.85 的合并证据并停用胜率较低者；
//! 2. **停用低胜率经验**：非用户手写的经验中，使用 ≥ 5 次且胜率 < 30% 的自动停用（`Retired`）；
//! 3. **归档长期未用经验**：非用户手写的经验中，连续 30 天未更新/未命中的自动归档停用（`Retired`）；
//! 4. **绝对保护用户手写规矩**：`origin == User` 的规矩永远不会被自动合并、停用或归档。

use crate::{now_ms, Audit, Engine, EngineError, Result};
use sa_protocol::{EventKind, Experience, ExperienceOrigin, ExperienceState};
use sa_store::experiences as store;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, HashSet};

/// 进化运行档位：关 / 仅提炼（默认）/ 半自动。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EvolutionMode {
    Off,
    #[default]
    DistillOnly,
    SemiAuto,
}

impl EvolutionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::DistillOnly => "distill_only",
            Self::SemiAuto => "semi_auto",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "off" => Self::Off,
            "semi_auto" => Self::SemiAuto,
            _ => Self::DistillOnly,
        }
    }
}

/// 自进化面板底部设置：进化档位与每日预算上限（美元）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvolutionSettings {
    pub mode: EvolutionMode,
    pub daily_budget_usd: f64,
    #[serde(default)]
    pub updated_at: i64,
}

impl Default for EvolutionSettings {
    fn default() -> Self {
        Self {
            mode: EvolutionMode::DistillOnly,
            daily_budget_usd: 1.0,
            updated_at: 0,
        }
    }
}

/// 判定两条经验高度相似的 3-gram Jaccard 阈值。
pub const TIDY_MERGE_SIMILARITY: f64 = 0.85;
/// 自动停用低胜率经验的最少使用次数。
pub const TIDY_MIN_USES_FOR_RETIRE: u32 = 5;
/// 自动停用低胜率经验的胜率下限（低于此值即停用）。
pub const TIDY_MIN_WIN_RATE: f64 = 0.30;
/// 连续多少天未用则归档（毫秒）。
pub const TIDY_STALE_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// 单条经验保留的最大证据条数。
const MAX_MERGED_EVIDENCE: usize = 20;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TidyReport {
    /// 合并的重复经验条数。
    pub merged: usize,
    /// 因低胜率停用的经验条数。
    pub disabled: usize,
    /// 因超过 30 天未用归档的经验条数。
    pub archived: usize,
    /// 受保护未动的用户手写规矩条数。
    pub untouched_user_rules: usize,
    /// 给人看的简短说明明细。
    pub details: Vec<String>,
}

/// 字符 3-gram Jaccard 相似度（中英文通用；不足 3 字退化为精确相等）。
pub fn trigram_jaccard(a: &str, b: &str) -> f64 {
    let na = normalize(a);
    let nb = normalize(b);
    if na.is_empty() || nb.is_empty() {
        return 0.0;
    }
    if na == nb {
        return 1.0;
    }
    let ga = trigrams(&na);
    let gb = trigrams(&nb);
    if ga.is_empty() || gb.is_empty() {
        return 0.0;
    }
    let inter = ga.intersection(&gb).count();
    let union = ga.union(&gb).count();
    if union == 0 {
        0.0
    } else {
        inter as f64 / union as f64
    }
}

fn normalize(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn trigrams(s: &str) -> HashSet<String> {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() < 3 {
        let mut set = HashSet::new();
        if !chars.is_empty() {
            set.insert(chars.into_iter().collect());
        }
        return set;
    }
    chars
        .windows(3)
        .map(|w| w.iter().collect::<String>())
        .collect()
}

fn laplace_score(e: &Experience) -> f64 {
    (e.wins as f64 + 1.0) / (e.uses as f64 + 2.0)
}

impl Engine {
    /// 执行一次闲时大扫除，返回整理报告。`origin == User` 的规矩绝对不动。
    pub fn sleep_tidy(&self, now_ms: i64) -> Result<TidyReport> {
        let mut report = TidyReport::default();
        self.store.write(|tx| {
            let mut active = store::list(tx, Some(ExperienceState::Active), 2000)?;
            let candidates = store::list(tx, Some(ExperienceState::Candidate), 2000)?;
            active.extend(candidates);

            let mut non_user = Vec::new();
            for e in active {
                if e.origin == ExperienceOrigin::User {
                    report.untouched_user_rules += 1;
                } else {
                    non_user.push(e);
                }
            }

            // 按拉普拉斯胜率降序、更新时间降序排列，便于合并时优先保留更强条目。
            non_user.sort_by(|a, b| {
                laplace_score(b)
                    .total_cmp(&laplace_score(a))
                    .then_with(|| b.updated_at.cmp(&a.updated_at))
            });

            // 1. 合并高相似条目（同 kind / code / detail_hash / scope）。
            let mut retired_ids: HashSet<String> = HashSet::new();
            let mut merged_evidence: HashMap<String, Vec<String>> = HashMap::new();
            for i in 0..non_user.len() {
                if retired_ids.contains(non_user[i].id.as_str()) {
                    continue;
                }
                for j in (i + 1)..non_user.len() {
                    if retired_ids.contains(non_user[j].id.as_str()) {
                        continue;
                    }
                    let keeper = &non_user[i];
                    let dup = &non_user[j];
                    if keeper.kind != dup.kind
                        || keeper.code != dup.code
                        || keeper.detail_hash != dup.detail_hash
                        || keeper.scope != dup.scope
                    {
                        continue;
                    }
                    if trigram_jaccard(&keeper.body, &dup.body) > TIDY_MERGE_SIMILARITY {
                        let ev = merged_evidence
                            .entry(keeper.id.as_str().to_string())
                            .or_insert_with(|| keeper.evidence.clone());
                        for item in &dup.evidence {
                            if ev.len() < MAX_MERGED_EVIDENCE && !ev.contains(item) {
                                ev.push(item.clone());
                            }
                        }
                        store::set_state(tx, &dup.id, ExperienceState::Retired, now_ms)?;
                        retired_ids.insert(dup.id.as_str().to_string());
                        report.merged += 1;
                        report.details.push(format!(
                            "合并重复经验 {} → 保留 {}",
                            dup.id.as_str(),
                            keeper.id.as_str()
                        ));
                    }
                }
            }
            for (keeper_id, ev) in merged_evidence {
                let id = sa_protocol::ExperienceId::from(keeper_id);
                store::set_evidence(tx, &id, &ev, now_ms)?;
            }

            // 2. 停用低胜率（uses >= 5 && win_rate < 30%）与归档 30 天未用条目。
            for e in &non_user {
                if retired_ids.contains(e.id.as_str()) {
                    continue;
                }
                if e.uses >= TIDY_MIN_USES_FOR_RETIRE
                    && (e.wins as f64 / e.uses as f64) < TIDY_MIN_WIN_RATE
                {
                    store::set_state(tx, &e.id, ExperienceState::Retired, now_ms)?;
                    retired_ids.insert(e.id.as_str().to_string());
                    report.disabled += 1;
                    report.details.push(format!(
                        "停用低胜率经验 {}（{}/{}）",
                        e.id.as_str(),
                        e.wins,
                        e.uses
                    ));
                    continue;
                }
                if now_ms.saturating_sub(e.updated_at) >= TIDY_STALE_MS {
                    store::set_state(tx, &e.id, ExperienceState::Retired, now_ms)?;
                    retired_ids.insert(e.id.as_str().to_string());
                    report.archived += 1;
                    report
                        .details
                        .push(format!("归档 30 天未用经验 {}", e.id.as_str()));
                }
            }

            Ok(())
        })?;
        let summary = format!(
            "闲时整理经验库：合并 {}、停用 {}、归档 {}（保护 {} 条用户规矩）",
            report.merged, report.disabled, report.archived, report.untouched_user_rules
        );
        self.audit(Audit::system("evolve.tidy", summary).detail(report.details.join("\n")));
        self.emit_evolve_updated("tidy", None);
        Ok(report)
    }

    /// 广播 `evolve.updated` 事件，通知前端「进化」抽屉无感刷新。
    pub fn emit_evolve_updated(&self, action: &str, candidate_id: Option<&str>) {
        let payload = json!({
            "action": action,
            "candidate_id": candidate_id,
        });
        if let Ok(seq) = self.store.write(|tx| {
            sa_store::events::append(tx, None, EventKind::EvolveUpdated, &payload, now_ms())
        }) {
            self.publish(seq);
        }
    }

    /// 读取当前进化档位与每日预算上限。
    pub fn evolve_settings(&self) -> Result<EvolutionSettings> {
        let row = self.store.read(|conn| {
            let mut stmt = conn.prepare(
                "SELECT mode, daily_budget_usd, updated_at FROM evolve_settings WHERE id = 1",
            )?;
            let mut rows = stmt.query([])?;
            if let Some(r) = rows.next()? {
                let mode: String = r.get(0)?;
                let budget: f64 = r.get(1)?;
                let updated_at: i64 = r.get(2)?;
                Ok(Some(EvolutionSettings {
                    mode: EvolutionMode::from_db(&mode),
                    daily_budget_usd: budget,
                    updated_at,
                }))
            } else {
                Ok(None)
            }
        })?;
        Ok(row.unwrap_or_default())
    }

    /// 保存进化档位与每日预算上限（范围 0..=100 美元）。
    pub fn save_evolve_settings(
        &self,
        mut settings: EvolutionSettings,
    ) -> Result<EvolutionSettings> {
        if !settings.daily_budget_usd.is_finite()
            || settings.daily_budget_usd < 0.0
            || settings.daily_budget_usd > 100.0
        {
            return Err(EngineError::Invalid(
                "每日进化预算上限必须在 0 到 100 美元之间".into(),
            ));
        }
        settings.daily_budget_usd = (settings.daily_budget_usd * 100.0).round() / 100.0;
        settings.updated_at = now_ms();
        self.store.write(|tx| {
            tx.execute(
                "INSERT INTO evolve_settings (id, mode, daily_budget_usd, updated_at)
                 VALUES (1, ?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET
                   mode = excluded.mode,
                   daily_budget_usd = excluded.daily_budget_usd,
                   updated_at = excluded.updated_at",
                (
                    settings.mode.as_str(),
                    settings.daily_budget_usd,
                    settings.updated_at,
                ),
            )?;
            Ok(())
        })?;
        self.audit(Audit::user(
            "evolve.settings",
            format!(
                "调整进化设置：档位 {}，每日预算上限 ${:.2}",
                settings.mode.as_str(),
                settings.daily_budget_usd
            ),
        ));
        self.emit_evolve_updated("settings", None);
        Ok(settings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_protocol::{ExperienceKind, SaveExperienceRequest};

    #[test]
    fn sleep_tidy_merges_similar_disables_low_win_archives_stale_and_protects_user_rules() {
        let engine = Engine::new(sa_store::Store::open_in_memory().unwrap()).unwrap();
        let now = crate::now_ms();

        // 1. 用户手写规矩：即使 0 使用、60 天未更新、甚至记录了多次失败，也绝不能动。
        let user_rule = engine
            .save_experience(SaveExperienceRequest {
                kind: ExperienceKind::Strategy,
                body: "提交前必须先运行 cargo fmt 检查格式".into(),
                origin: Some(ExperienceOrigin::User),
                state: Some(ExperienceState::Active),
                code: None,
                detail_hash: None,
                source_task: None,
                evidence: None,
            })
            .unwrap();
        let old_ts = now - 60 * 24 * 60 * 60 * 1000;
        engine
            .store
            .write(|tx| {
                tx.execute(
                    "UPDATE experiences SET uses = 6, wins = 0, updated_at = ?2 WHERE id = ?1",
                    (user_rule.id.as_str(), old_ts),
                )?;
                Ok(())
            })
            .unwrap();

        // 2. 两条高度相似的非用户经验（相似度 > 0.85，低于写入时 0.90 去重阈值）：保留胜率更高者。
        let dup_hi = engine
            .save_experience(SaveExperienceRequest {
                kind: ExperienceKind::Strategy,
                body: "在修改数据库迁移脚本之后必须运行完整的集成测试确保兼容历史数据并核对甲乙"
                    .into(),
                origin: Some(ExperienceOrigin::Distilled),
                state: Some(ExperienceState::Active),
                code: None,
                detail_hash: None,
                source_task: None,
                evidence: Some(vec!["ev1".into()]),
            })
            .unwrap();
        let dup_lo = engine
            .save_experience(SaveExperienceRequest {
                kind: ExperienceKind::Strategy,
                body: "在修改数据库迁移脚本之后必须运行完整的集成测试确保兼容历史数据并核对丙丁"
                    .into(),
                origin: Some(ExperienceOrigin::Distilled),
                state: Some(ExperienceState::Active),
                code: None,
                detail_hash: None,
                source_task: None,
                evidence: Some(vec!["ev2".into()]),
            })
            .unwrap();
        assert_ne!(dup_hi.id, dup_lo.id);
        let sim = trigram_jaccard(&dup_hi.body, &dup_lo.body);
        assert!(sim > TIDY_MERGE_SIMILARITY, "sim={sim}");
        engine
            .store
            .write(|tx| {
                tx.execute(
                    "UPDATE experiences SET uses = 4, wins = 4 WHERE id = ?1",
                    [dup_hi.id.as_str()],
                )?;
                tx.execute(
                    "UPDATE experiences SET uses = 4, wins = 2 WHERE id = ?1",
                    [dup_lo.id.as_str()],
                )?;
                Ok(())
            })
            .unwrap();

        // 3. 低胜率非用户经验（uses=5, wins=1 -> 20% < 30%）：应被停用。
        let low_win = engine
            .save_experience(SaveExperienceRequest {
                kind: ExperienceKind::Antibody,
                body: "遇到端口占用时直接随机更换一个四位数端口继续运行".into(),
                origin: Some(ExperienceOrigin::Antigen),
                state: Some(ExperienceState::Active),
                code: None,
                detail_hash: None,
                source_task: None,
                evidence: None,
            })
            .unwrap();
        engine
            .store
            .write(|tx| {
                tx.execute(
                    "UPDATE experiences SET uses = 5, wins = 1 WHERE id = ?1",
                    [low_win.id.as_str()],
                )?;
                Ok(())
            })
            .unwrap();

        // 4. 超过 30 天未用的非用户经验：应被归档。
        let stale = engine
            .save_experience(SaveExperienceRequest {
                kind: ExperienceKind::Strategy,
                body: "编译前端资源前先清理缓存目录避免旧文件干扰".into(),
                origin: Some(ExperienceOrigin::Distilled),
                state: Some(ExperienceState::Active),
                code: None,
                detail_hash: None,
                source_task: None,
                evidence: None,
            })
            .unwrap();
        engine
            .store
            .write(|tx| {
                tx.execute(
                    "UPDATE experiences SET updated_at = ?2 WHERE id = ?1",
                    (stale.id.as_str(), old_ts),
                )?;
                Ok(())
            })
            .unwrap();

        let report = engine.sleep_tidy(now).unwrap();
        assert_eq!(report.untouched_user_rules, 1);
        assert_eq!(report.merged, 1);
        assert_eq!(report.disabled, 1);
        assert_eq!(report.archived, 1);

        let all = engine.list_experiences(None, 50).unwrap();
        let state_of =
            |id: &sa_protocol::ExperienceId| all.iter().find(|e| &e.id == id).unwrap().state;
        assert_eq!(state_of(&user_rule.id), ExperienceState::Active);
        assert_eq!(state_of(&dup_hi.id), ExperienceState::Active);
        assert_eq!(state_of(&dup_lo.id), ExperienceState::Retired);
        assert_eq!(state_of(&low_win.id), ExperienceState::Retired);
        assert_eq!(state_of(&stale.id), ExperienceState::Retired);

        // 确认证据已合并进保留条目
        let kept = all.iter().find(|e| e.id == dup_hi.id).unwrap();
        assert!(kept.evidence.contains(&"ev1".to_string()));
        assert!(kept.evidence.contains(&"ev2".to_string()));
    }

    #[test]
    fn evolve_settings_defaults_persists_and_validates_budget() {
        let engine = Engine::new(sa_store::Store::open_in_memory().unwrap()).unwrap();
        let def = engine.evolve_settings().unwrap();
        assert_eq!(def.mode, EvolutionMode::DistillOnly);
        assert!((def.daily_budget_usd - 1.0).abs() < 1e-6);

        let saved = engine
            .save_evolve_settings(EvolutionSettings {
                mode: EvolutionMode::SemiAuto,
                daily_budget_usd: 2.5,
                updated_at: 0,
            })
            .unwrap();
        assert_eq!(saved.mode, EvolutionMode::SemiAuto);
        assert!((saved.daily_budget_usd - 2.5).abs() < 1e-6);
        assert!(saved.updated_at > 0);
        assert_eq!(
            engine.evolve_settings().unwrap().mode,
            EvolutionMode::SemiAuto
        );

        assert!(engine
            .save_evolve_settings(EvolutionSettings {
                mode: EvolutionMode::Off,
                daily_budget_usd: -1.0,
                updated_at: 0,
            })
            .is_err());
    }
}
