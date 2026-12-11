//! T3-2：个人友好的三级渐进门禁判定器（L1 直通门 / L2 轨迹秒验门 / L3 黄金微擂台）。
//!
//! 取代动辄需要 30 道同质考卷才准上线的学术死锁：
//! - L1 直通门：用户明确确认的规矩/经验，0 成本立即生效；
//! - L2 轨迹秒验门：针对防呆反射规则与抗体，内存回放历史失败轨迹（100% 命中）与近期成功轨迹（0 误拦）；
//! - L3 黄金微擂台：针对提示词 / `SKILL.md` / 插件，3 道冒烟全过 + 5 道以上留出集真机对比不退步且有真实改善；
//!   留出集累计 ≥ 30 道时自动启用单侧符号检验 p < 0.05。

use crate::replay::ReplayComparison;
use sa_store::replay::ReplayRun;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

/// 门禁阈值配置（可存于 `<data_dir>/protected/gates.toml`，缺失时使用个人默认阈值）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateThresholds {
    /// 冒烟集最少通过题数（全部必须通过）。
    pub smoke_min_tasks: usize,
    /// 留出集起步最少配对题数（个人友好默认 5 道）。
    pub holdout_min_tasks: usize,
    /// 留出集达到该题数后自动启用单侧符号检验 p < sign_test_alpha。
    pub holdout_stat_min_tasks: usize,
    /// 允许的最大平均花费涨幅比例（默认 0.10 = +10%）。
    pub max_cost_increase_ratio: f64,
    /// 允许的最大耗时中位数涨幅比例（默认 0.20 = +20%）。
    pub max_duration_increase_ratio: f64,
    /// 仅凭省钱过门所需的最低花费降幅（默认 0.15 = -15%）。
    pub cost_drop_win_ratio: f64,
    /// 仅凭提速过门所需的最低耗时降幅（默认 0.20 = -20%）。
    pub duration_drop_win_ratio: f64,
    /// 统计显著性阈值（默认 0.05）。
    pub sign_test_alpha: f64,
}

impl Default for GateThresholds {
    fn default() -> Self {
        Self {
            smoke_min_tasks: 3,
            holdout_min_tasks: 5,
            holdout_stat_min_tasks: 30,
            max_cost_increase_ratio: 0.10,
            max_duration_increase_ratio: 0.20,
            cost_drop_win_ratio: 0.15,
            duration_drop_win_ratio: 0.20,
            sign_test_alpha: 0.05,
        }
    }
}

impl GateThresholds {
    /// 从 `<protected_dir>/gates.json` 加载自定义阈值（文件不存在时返回默认值）。
    pub fn load_or_default(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&text).unwrap_or_default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateLevel {
    L1Direct,
    L2TraceCheck,
    L3MicroArena,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateReport {
    pub level: GateLevel,
    pub passed: bool,
    pub summary: String,
    pub reasons: Vec<String>,
    pub details: Value,
}

/// L1 直通门：用户明确确认的规矩或经验，0 成本直接通过。
pub fn evaluate_l1_direct(origin: &str, user_confirmed: bool) -> GateReport {
    if user_confirmed && (origin == "user" || origin == "you" || origin == "你") {
        GateReport {
            level: GateLevel::L1Direct,
            passed: true,
            summary: "L1 直通门通过：用户明确确认的规矩立即生效".into(),
            reasons: vec![],
            details: json!({ "origin": origin, "user_confirmed": true }),
        }
    } else {
        GateReport {
            level: GateLevel::L1Direct,
            passed: false,
            summary: "L1 直通门未通过：非用户明确确认的候选需走 L2/L3 验证".into(),
            reasons: vec!["缺少用户显式确认或来源不是用户".into()],
            details: json!({ "origin": origin, "user_confirmed": user_confirmed }),
        }
    }
}

/// L2 轨迹秒验门：针对防呆反射规则 / 抗体，要求 100% 命中历史同签名失败轨迹且对近期成功轨迹 0 误拦。
pub fn evaluate_l2_trace(
    failed_hits: usize,
    failed_total: usize,
    success_false_positives: usize,
    success_total: usize,
) -> GateReport {
    let mut reasons = Vec::new();
    if failed_total == 0 {
        reasons.push("没有可验证的历史失败轨迹".into());
    } else if failed_hits < failed_total {
        reasons.push(format!(
            "历史失败轨迹未全部命中（{failed_hits}/{failed_total}）"
        ));
    }
    if success_false_positives > 0 {
        reasons.push(format!(
            "近期成功轨迹出现误拦（{success_false_positives}/{success_total}），要求误拦为 0"
        ));
    }
    let passed = reasons.is_empty();
    let summary = if passed {
        format!(
            "L2 轨迹秒验通过：命中 {failed_hits}/{failed_total} 条历史失败，{success_total} 条成功轨迹 0 误拦"
        )
    } else {
        format!("L2 轨迹秒验未通过：{}", reasons.join("；"))
    };
    GateReport {
        level: GateLevel::L2TraceCheck,
        passed,
        summary,
        reasons,
        details: json!({
            "failed_hits": failed_hits,
            "failed_total": failed_total,
            "success_false_positives": success_false_positives,
            "success_total": success_total,
        }),
    }
}

/// L3 黄金微擂台：3 道冒烟全过 + 5 道以上留出集真机对比（拒绝 0 真实调用的假录制命中）。
pub fn evaluate_l3_arena(
    smoke_runs: &[ReplayRun],
    holdout: Option<&ReplayComparison>,
    candidate_live_calls: u64,
    thresholds: &GateThresholds,
) -> GateReport {
    let mut reasons = Vec::new();
    let smoke_total = smoke_runs.len();
    let smoke_passed = smoke_runs.iter().filter(|r| r.verdict == "passed").count();

    if smoke_total < thresholds.smoke_min_tasks {
        reasons.push(format!(
            "冒烟集题数不足（{smoke_total}/{}）",
            thresholds.smoke_min_tasks
        ));
    } else if smoke_passed < smoke_total {
        reasons.push(format!("冒烟集未全部通过（{smoke_passed}/{smoke_total}）"));
    }

    let Some(cmp) = holdout else {
        reasons.push("缺少留出集配对对比结果".into());
        return GateReport {
            level: GateLevel::L3MicroArena,
            passed: false,
            summary: format!("L3 黄金微擂台未通过：{}", reasons.join("；")),
            reasons,
            details: json!({
                "smoke_passed": smoke_passed,
                "smoke_total": smoke_total,
            }),
        };
    };

    let paired = cmp.pairs as usize;
    if paired < thresholds.holdout_min_tasks {
        reasons.push(format!(
            "留出集配对题数不足（{paired}/{}）",
            thresholds.holdout_min_tasks
        ));
    }

    // 修正录制回放悖论：候选用旧提示词的 100% 录制命中跑出来的结果没有真实评测意义。
    if paired > 0 && candidate_live_calls == 0 {
        reasons.push("候选版本未发生真实模型推理（live_calls = 0），拒绝仅凭旧录制命中过门".into());
    }

    let sr_a = cmp.success.a;
    let sr_b = cmp.success.b;
    if sr_b + 1e-9 < sr_a {
        reasons.push(format!(
            "留出集成功率退步（现行 {:.1}% → 候选 {:.1}%）",
            sr_a * 100.0,
            sr_b * 100.0
        ));
    }

    if let Some(cost_delta) = cmp.cost.change {
        if cost_delta > thresholds.max_cost_increase_ratio + 1e-9 {
            reasons.push(format!(
                "平均花费涨幅超限（+{:.1}% > +{:.0}%）",
                cost_delta * 100.0,
                thresholds.max_cost_increase_ratio * 100.0
            ));
        }
    }

    if let Some(dur_delta) = cmp.duration.change {
        if dur_delta > thresholds.max_duration_increase_ratio + 1e-9 {
            reasons.push(format!(
                "耗时中位数涨幅超限（+{:.1}% > +{:.0}%）",
                dur_delta * 100.0,
                thresholds.max_duration_increase_ratio * 100.0
            ));
        }
    }

    let improved_success = if paired >= thresholds.holdout_stat_min_tasks {
        sr_b > sr_a + 1e-9 && cmp.success.p_value < thresholds.sign_test_alpha
    } else {
        sr_b > sr_a + 1e-9 && cmp.success.better > cmp.success.worse
    };
    let improved_cost = cmp
        .cost
        .change
        .is_some_and(|d| d <= -thresholds.cost_drop_win_ratio + 1e-9);
    let improved_duration = cmp
        .duration
        .change
        .is_some_and(|d| d <= -thresholds.duration_drop_win_ratio + 1e-9);

    if !(improved_success || improved_cost || improved_duration) {
        reasons.push(format!(
            "未达到真实改善条件（需成功率提升，或花费降 ≥ {:.0}%，或耗时降 ≥ {:.0}%）",
            thresholds.cost_drop_win_ratio * 100.0,
            thresholds.duration_drop_win_ratio * 100.0
        ));
    }

    let passed = reasons.is_empty();
    let summary = if passed {
        format!(
            "L3 黄金微擂台通过：冒烟 {smoke_passed}/{smoke_total}，留出集 {paired} 题（成功率 {:.1}% → {:.1}%）",
            sr_a * 100.0,
            sr_b * 100.0
        )
    } else {
        format!("L3 黄金微擂台未通过：{}", reasons.join("；"))
    };

    GateReport {
        level: GateLevel::L3MicroArena,
        passed,
        summary,
        reasons,
        details: json!({
            "smoke_passed": smoke_passed,
            "smoke_total": smoke_total,
            "holdout_paired": paired,
            "candidate_live_calls": candidate_live_calls,
            "success_rate_a": sr_a,
            "success_rate_b": sr_b,
            "success_p_value": cmp.success.p_value,
            "cost_delta_ratio": cmp.cost.change,
            "duration_delta_ratio": cmp.duration.change,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::MetricComparison;

    fn smoke(passed: bool) -> ReplayRun {
        ReplayRun {
            id: "rr_1".into(),
            replay_id: "rt_1".into(),
            task_id: None,
            version_id: Some("v2".into()),
            verdict: if passed {
                "passed".into()
            } else {
                "failed".into()
            },
            passed_before: Some(false),
            cost_micros: 100,
            duration_ms: 1000,
            cassette_hits: 0,
            cassette_misses: 1,
            checks: vec![],
            note: String::new(),
            created_at: 0,
        }
    }

    fn cmp(
        pairs: u32,
        sr_a: f64,
        sr_b: f64,
        better: u32,
        worse: u32,
        cost_delta: Option<f64>,
    ) -> ReplayComparison {
        ReplayComparison {
            version_a: "v1".into(),
            version_b: "v2".into(),
            pairs,
            errored: 0,
            unpaired: 0,
            success: MetricComparison {
                a: sr_a,
                b: sr_b,
                change: None,
                better,
                worse,
                ties: pairs.saturating_sub(better + worse),
                p_value: if better > worse { 0.03 } else { 1.0 },
            },
            cost: MetricComparison {
                a: 1.0,
                b: 1.0 + cost_delta.unwrap_or(0.0),
                change: cost_delta,
                better: 0,
                worse: 0,
                ties: pairs,
                p_value: 1.0,
            },
            duration: MetricComparison {
                a: 1000.0,
                b: 1000.0,
                change: Some(0.0),
                better: 0,
                worse: 0,
                ties: pairs,
                p_value: 1.0,
            },
        }
    }

    #[test]
    fn l2_trace_gate_requires_full_failure_hits_and_zero_false_positives() {
        let ok = evaluate_l2_trace(3, 3, 0, 15);
        assert!(ok.passed, "{}", ok.summary);

        let fp = evaluate_l2_trace(3, 3, 1, 15);
        assert!(!fp.passed);
        assert!(fp.reasons.iter().any(|r| r.contains("误拦")));

        let miss = evaluate_l2_trace(2, 3, 0, 15);
        assert!(!miss.passed);
    }

    #[test]
    fn l3_arena_passes_five_task_improvement_and_blocks_regression_or_zero_live_calls() {
        let th = GateThresholds::default();
        let smokes = vec![smoke(true), smoke(true), smoke(true)];

        // 5 题真机改善 → 通过
        let good = cmp(5, 0.6, 0.8, 1, 0, Some(0.0));
        let report = evaluate_l3_arena(&smokes, Some(&good), 5, &th);
        assert!(report.passed, "{}", report.summary);

        // 0 真实调用（旧录制假命中）→ 拒绝
        let fake = evaluate_l3_arena(&smokes, Some(&good), 0, &th);
        assert!(!fake.passed);
        assert!(fake.reasons.iter().any(|r| r.contains("live_calls = 0")));

        // 明显变差 → 拒绝
        let bad = cmp(5, 0.8, 0.4, 0, 2, Some(0.0));
        let regressed = evaluate_l3_arena(&smokes, Some(&bad), 5, &th);
        assert!(!regressed.passed);
        assert!(regressed.reasons.iter().any(|r| r.contains("退步")));
    }
}
