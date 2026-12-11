//! T3-3：轻量父版本谱系选择（Thompson 抽样 + 成功率/花费二维帕累托前沿）。
//!
//! 零额外第三方依赖：内置轻量 SplitMix64 + Marsaglia-Tsang Gamma 采样器实现 Beta(1+s, 1+f) 抽样。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineageNode {
    pub version_id: String,
    /// 后代在评估集上的累计成功次数。
    pub wins: u64,
    /// 后代在评估集上的累计失败次数。
    pub losses: u64,
    /// 当前版本的成功率（0.0–1.0）。
    pub success_rate: f64,
    /// 当前版本的平均单任务花费（越小越好）。
    pub avg_cost: f64,
    /// 是否为当前正式版本（现行版本永远保留在候选父池中）。
    pub is_active: bool,
}

/// 返回在 (成功率越高越好, 平均花费越低越好) 上的二维帕累托前沿（现行正式版本始终保留）。
pub fn pareto_front(nodes: &[LineageNode]) -> Vec<LineageNode> {
    nodes
        .iter()
        .filter(|cand| {
            if cand.is_active {
                return true;
            }
            !nodes.iter().any(|other| {
                other.version_id != cand.version_id
                    && other.success_rate >= cand.success_rate - 1e-9
                    && other.avg_cost <= cand.avg_cost + 1e-9
                    && (other.success_rate > cand.success_rate + 1e-9
                        || other.avg_cost < cand.avg_cost - 1e-9)
            })
        })
        .cloned()
        .collect()
}

/// 用 Beta(1 + wins, 1 + losses) Thompson 抽样挑选一个父版本（`seed` 供确定性测试或时间戳注入）。
pub fn thompson_sample_parent(nodes: &[LineageNode], seed: u64) -> Option<String> {
    if nodes.is_empty() {
        return None;
    }
    let mut rng = SplitMix64::new(seed);
    let mut best_id = None;
    let mut best_score = f64::NEG_INFINITY;
    for node in nodes {
        let alpha = 1.0 + node.wins as f64;
        let beta = 1.0 + node.losses as f64;
        let sample = sample_beta(&mut rng, alpha, beta);
        if sample > best_score {
            best_score = sample;
            best_id = Some(node.version_id.clone());
        }
    }
    best_id
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_add(0x9E37_79B9_7F4A_7C15))
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// (0, 1) 均匀分布。
    fn next_f64(&mut self) -> f64 {
        let bits = self.next_u64() >> 11;
        ((bits as f64) + 0.5) * (1.0 / ((1u64 << 53) as f64))
    }

    /// 标准正态分布 N(0, 1)（Box-Muller）。
    fn next_normal(&mut self) -> f64 {
        let u1 = self.next_f64().max(1e-12);
        let u2 = self.next_f64();
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
}

/// Marsaglia & Tsang Gamma(shape, 1) 采样（shape >= 1.0）。
fn sample_gamma(rng: &mut SplitMix64, shape: f64) -> f64 {
    let d = shape - 1.0 / 3.0;
    let c = 1.0 / (9.0 * d).sqrt();
    loop {
        let x = rng.next_normal();
        let v = 1.0 + c * x;
        if v <= 0.0 {
            continue;
        }
        let v3 = v * v * v;
        let u = rng.next_f64();
        if u < 1.0 - 0.0331 * x * x * x * x {
            return d * v3;
        }
        if u.ln() < 0.5 * x * x + d * (1.0 - v3 + v3.ln()) {
            return d * v3;
        }
    }
}

fn sample_beta(rng: &mut SplitMix64, alpha: f64, beta: f64) -> f64 {
    let x = sample_gamma(rng, alpha.max(1.0));
    let y = sample_gamma(rng, beta.max(1.0));
    x / (x + y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pareto_front_drops_dominated_nodes_and_keeps_active() {
        let nodes = vec![
            LineageNode {
                version_id: "v1".into(),
                wins: 5,
                losses: 5,
                success_rate: 0.5,
                avg_cost: 2.0,
                is_active: true,
            },
            LineageNode {
                version_id: "v2".into(),
                wins: 9,
                losses: 1,
                success_rate: 0.9,
                avg_cost: 1.5,
                is_active: false,
            },
            LineageNode {
                version_id: "v3".into(),
                wins: 6,
                losses: 4,
                success_rate: 0.6,
                avg_cost: 0.8,
                is_active: false,
            },
            LineageNode {
                version_id: "v4".into(),
                wins: 4,
                losses: 6,
                success_rate: 0.55,
                avg_cost: 1.8,
                is_active: false,
            },
        ];
        let front: Vec<String> = pareto_front(&nodes)
            .into_iter()
            .map(|n| n.version_id)
            .collect();
        assert!(front.contains(&"v1".to_string()), "现行版本必须保留");
        assert!(front.contains(&"v2".to_string()), "高成功率前沿");
        assert!(front.contains(&"v3".to_string()), "低花费前沿");
        assert!(!front.contains(&"v4".to_string()), "被 v2 严格支配的应剔除");
    }

    #[test]
    fn thompson_sampling_prefers_strong_lineage_without_starving_new_ones() {
        let nodes = vec![
            LineageNode {
                version_id: "strong".into(),
                wins: 40,
                losses: 2,
                success_rate: 0.95,
                avg_cost: 1.0,
                is_active: false,
            },
            LineageNode {
                version_id: "weak".into(),
                wins: 2,
                losses: 40,
                success_rate: 0.05,
                avg_cost: 1.0,
                is_active: false,
            },
            LineageNode {
                version_id: "fresh".into(),
                wins: 0,
                losses: 0,
                success_rate: 0.5,
                avg_cost: 1.0,
                is_active: true,
            },
        ];
        let mut strong_picks = 0;
        let mut fresh_picks = 0;
        for seed in 1..=200 {
            match thompson_sample_parent(&nodes, seed).as_deref() {
                Some("strong") => strong_picks += 1,
                Some("fresh") => fresh_picks += 1,
                _ => {}
            }
        }
        assert!(strong_picks > 140, "strong_picks={strong_picks}");
        assert!(
            fresh_picks > 0,
            "新世系应有探索机会，fresh_picks={fresh_picks}"
        );
    }
}
