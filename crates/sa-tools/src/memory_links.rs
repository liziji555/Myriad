//! 记忆关联（E7）：同一个 Bot 半小时内先后读的两篇记忆算「一起读了一次」。
//! 两周内一起读过两次以上，读其中一篇时就把另一篇递上去；不再一起读的关联按半衰期变淡，太淡就忘掉。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const DAY_MS: u64 = 24 * 60 * 60 * 1000;
/// 同一个 Bot 两次读相隔不超过这么久，算一起读。同一对在这段时间里只记一次。
pub const CO_READ_WINDOW_MS: u64 = 30 * 60 * 1000;
/// 关联的分量每过这么久减半。
pub const LINK_HALF_LIFE_MS: u64 = 14 * DAY_MS;
/// 分量到这么多就推荐：两周内一起读过两次。
pub const RECOMMEND_AT: f64 = 1.5;
/// 分量低于这么多就忘掉：只一起读过一次，四周没再读。
pub const FORGET_BELOW: f64 = 0.25;
const MAX_RECENT: usize = 8;
const MAX_SUGGESTIONS: usize = 3;
const FILE: &str = "links.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Edge {
    a: String,
    b: String,
    count: u32,
    weight: f64,
    last_at: u64,
}

impl Edge {
    fn weight_at(&self, now: u64) -> f64 {
        let age = now.saturating_sub(self.last_at) as f64;
        self.weight * 0.5f64.powf(age / LINK_HALF_LIFE_MS as f64)
    }

    fn other(&self, node: &str) -> Option<&str> {
        if self.a == node {
            Some(&self.b)
        } else if self.b == node {
            Some(&self.a)
        } else {
            None
        }
    }
}

/// 一条关联现在的样子，给界面和接口看。
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryLinkInfo {
    pub a: String,
    pub b: String,
    pub count: u32,
    pub weight: f64,
    pub last_at: u64,
    pub recommended: bool,
}

/// 读一篇记忆时递上去的另一篇。
#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub scope: &'static str,
    pub key: String,
    pub count: u32,
    pub last_at: u64,
}

#[derive(Debug, Default)]
pub(crate) struct LinkGraph {
    edges: Vec<Edge>,
    /// 每个 Bot 最近读过的记忆和时间。只在内存里，重启后从头算。
    recent: HashMap<String, Vec<(String, u64)>>,
}

/// 关联里的记忆名：团队共享的是 `shared/路径`，个人的是 `bot:<id>/路径`，别的 Bot 的个人记忆互不相通。
pub(crate) fn node(scope: &str, bot_id: &str, rel: &str) -> String {
    if scope == "shared" {
        format!("shared/{rel}")
    } else {
        format!("bot:{bot_id}/{rel}")
    }
}

/// 这个 Bot 能读到这篇吗；能的话给出 scope 和 key。
fn visible<'a>(node: &'a str, bot_id: &str) -> Option<(&'static str, &'a str)> {
    if let Some(key) = node.strip_prefix("shared/") {
        return Some(("shared", key));
    }
    let rest = node.strip_prefix("bot:")?;
    let (owner, key) = rest.split_once('/')?;
    (owner == bot_id).then_some(("bot", key))
}

fn path_of(root: &Path, node: &str) -> Option<PathBuf> {
    if let Some(key) = node.strip_prefix("shared/") {
        return Some(root.join("shared").join(key));
    }
    let (owner, key) = node.strip_prefix("bot:")?.split_once('/')?;
    Some(root.join("bots").join(owner).join(key))
}

impl LinkGraph {
    pub(crate) fn load(root: &Path) -> Self {
        let edges = std::fs::read(root.join(FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            edges,
            recent: HashMap::new(),
        }
    }

    pub(crate) fn save(&self, root: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(root)?;
        let bytes = serde_json::to_vec_pretty(&self.edges).map_err(std::io::Error::other)?;
        crate::write::write_atomically(&root.join(FILE), &bytes)
    }

    fn forget_faded(&mut self, now: u64) -> bool {
        let before = self.edges.len();
        self.edges.retain(|e| e.weight_at(now) >= FORGET_BELOW);
        before != self.edges.len()
    }

    /// 记下这次读，和窗口里读过的别的记忆各连一次。返回有没有改关联。
    pub(crate) fn note_read(&mut self, bot_id: &str, node: &str, now: u64) -> bool {
        let mut changed = self.forget_faded(now);
        let recent = self.recent.entry(bot_id.to_string()).or_default();
        recent.retain(|(n, at)| n != node && now.saturating_sub(*at) <= CO_READ_WINDOW_MS);
        for (other, _) in recent.iter() {
            let (a, b) = if node < other.as_str() {
                (node, other.as_str())
            } else {
                (other.as_str(), node)
            };
            match self.edges.iter_mut().find(|e| e.a == a && e.b == b) {
                Some(edge) if now.saturating_sub(edge.last_at) <= CO_READ_WINDOW_MS => {}
                Some(edge) => {
                    edge.weight = edge.weight_at(now) + 1.0;
                    edge.count += 1;
                    edge.last_at = now;
                    changed = true;
                }
                None => {
                    self.edges.push(Edge {
                        a: a.to_string(),
                        b: b.to_string(),
                        count: 1,
                        weight: 1.0,
                        last_at: now,
                    });
                    changed = true;
                }
            }
        }
        recent.push((node.to_string(), now));
        if recent.len() > MAX_RECENT {
            recent.remove(0);
        }
        changed
    }

    /// 读 `node` 时推荐的记忆：这个 Bot 读得到、文件还在、分量够，按分量排。
    pub(crate) fn suggest(
        &self,
        root: &Path,
        bot_id: &str,
        node: &str,
        now: u64,
    ) -> Vec<Suggestion> {
        let mut found: Vec<(f64, Suggestion)> = self
            .edges
            .iter()
            .filter_map(|edge| {
                let other = edge.other(node)?;
                let weight = edge.weight_at(now);
                if weight < RECOMMEND_AT {
                    return None;
                }
                let (scope, key) = visible(other, bot_id)?;
                path_of(root, other)?.is_file().then(|| {
                    (
                        weight,
                        Suggestion {
                            scope,
                            key: key.to_string(),
                            count: edge.count,
                            last_at: edge.last_at,
                        },
                    )
                })
            })
            .collect();
        found.sort_by(|x, y| y.0.total_cmp(&x.0));
        found
            .into_iter()
            .take(MAX_SUGGESTIONS)
            .map(|(_, s)| s)
            .collect()
    }

    pub(crate) fn list(&self, now: u64) -> Vec<MemoryLinkInfo> {
        let mut out: Vec<MemoryLinkInfo> = self
            .edges
            .iter()
            .map(|e| {
                let weight = e.weight_at(now);
                MemoryLinkInfo {
                    a: e.a.clone(),
                    b: e.b.clone(),
                    count: e.count,
                    weight,
                    last_at: e.last_at,
                    recommended: weight >= RECOMMEND_AT,
                }
            })
            .filter(|l| l.weight >= FORGET_BELOW)
            .collect();
        out.sort_by(|x, y| y.weight.total_cmp(&x.weight));
        out
    }
}

/// 附在 `memory_read` 结果后面的推荐，写明为什么推荐。
pub(crate) fn render(suggestions: &[Suggestion], now: u64) -> String {
    if suggestions.is_empty() {
        return String::new();
    }
    let mut out = String::from("\n\n---\n常和这篇一起读的记忆（需要就用 memory_read 读）：");
    for s in suggestions {
        let days = now.saturating_sub(s.last_at) / DAY_MS;
        let when = if days == 0 {
            "今天".to_string()
        } else {
            format!("{days} 天前")
        };
        out.push_str(&format!(
            "\n- scope=\"{}\" key=\"{}\"：一起读过 {} 次，最近一次{when}",
            s.scope, s.key, s.count
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: u64 = 1_000 * DAY_MS;
    const MIN: u64 = 60 * 1000;

    fn files(root: &Path, nodes: &[&str]) {
        for n in nodes {
            let p = path_of(root, n).unwrap();
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
    }

    fn co_read(g: &mut LinkGraph, bot: &str, a: &str, b: &str, at: u64) {
        g.note_read(bot, a, at);
        g.note_read(bot, b, at + MIN);
    }

    #[test]
    fn recommends_after_reading_together_twice() {
        let dir = tempfile::tempdir().unwrap();
        files(dir.path(), &["shared/a.md", "shared/b.md"]);
        let mut g = LinkGraph::default();
        co_read(&mut g, "bot_1", "shared/a.md", "shared/b.md", T0);
        assert!(g
            .suggest(dir.path(), "bot_1", "shared/a.md", T0 + 2 * MIN)
            .is_empty());
        co_read(&mut g, "bot_1", "shared/a.md", "shared/b.md", T0 + DAY_MS);
        let s = g.suggest(dir.path(), "bot_2", "shared/a.md", T0 + DAY_MS + 2 * MIN);
        assert_eq!(s.len(), 1);
        assert_eq!(
            (s[0].scope, s[0].key.as_str(), s[0].count),
            ("shared", "b.md", 2)
        );
        assert!(render(&s, T0 + DAY_MS + 2 * MIN).contains("一起读过 2 次，最近一次今天"));
    }

    #[test]
    fn rereading_inside_the_window_counts_once() {
        let mut g = LinkGraph::default();
        for i in 0..5 {
            g.note_read("bot_1", "shared/a.md", T0 + 2 * i * MIN);
            g.note_read("bot_1", "shared/b.md", T0 + (2 * i + 1) * MIN);
        }
        assert_eq!(g.list(T0 + 10 * MIN)[0].count, 1);
    }

    #[test]
    fn reads_far_apart_or_by_different_bots_do_not_link() {
        let mut g = LinkGraph::default();
        g.note_read("bot_1", "shared/a.md", T0);
        g.note_read("bot_1", "shared/b.md", T0 + CO_READ_WINDOW_MS + 1);
        g.note_read("bot_2", "shared/c.md", T0 + CO_READ_WINDOW_MS + 2);
        assert!(g.list(T0 + CO_READ_WINDOW_MS + 3).is_empty());
    }

    #[test]
    fn private_notes_are_only_suggested_to_their_owner() {
        let dir = tempfile::tempdir().unwrap();
        files(dir.path(), &["shared/a.md", "bot:bot_1/mine.md"]);
        let mut g = LinkGraph::default();
        co_read(&mut g, "bot_1", "shared/a.md", "bot:bot_1/mine.md", T0);
        co_read(
            &mut g,
            "bot_1",
            "shared/a.md",
            "bot:bot_1/mine.md",
            T0 + DAY_MS,
        );
        let now = T0 + DAY_MS + 2 * MIN;
        assert_eq!(
            g.suggest(dir.path(), "bot_1", "shared/a.md", now)[0].scope,
            "bot"
        );
        assert!(g
            .suggest(dir.path(), "bot_2", "shared/a.md", now)
            .is_empty());
    }

    #[test]
    fn links_fade_and_are_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        files(dir.path(), &["shared/a.md", "shared/b.md"]);
        let mut g = LinkGraph::default();
        co_read(&mut g, "bot_1", "shared/a.md", "shared/b.md", T0);
        co_read(&mut g, "bot_1", "shared/a.md", "shared/b.md", T0 + DAY_MS);
        let fresh = T0 + DAY_MS + MIN;
        assert!(g.list(fresh)[0].recommended);
        // 一个半衰期后分量不到 1.5，不再推荐，但还记着。
        let later = fresh + LINK_HALF_LIFE_MS;
        assert!(!g.list(later)[0].recommended);
        assert!(g
            .suggest(dir.path(), "bot_1", "shared/a.md", later)
            .is_empty());
        // 再过三个半衰期就忘掉了，下一次读时清出去。
        let gone = later + 3 * LINK_HALF_LIFE_MS;
        assert!(g.list(gone).is_empty());
        assert!(g.note_read("bot_9", "shared/z.md", gone));
        assert!(g.edges.is_empty());
    }

    #[test]
    fn deleted_notes_are_not_suggested_and_links_persist() {
        let dir = tempfile::tempdir().unwrap();
        files(dir.path(), &["shared/a.md", "shared/b.md"]);
        let mut g = LinkGraph::default();
        co_read(&mut g, "bot_1", "shared/a.md", "shared/b.md", T0);
        co_read(&mut g, "bot_1", "shared/a.md", "shared/b.md", T0 + DAY_MS);
        g.save(dir.path()).unwrap();
        let loaded = LinkGraph::load(dir.path());
        let now = T0 + DAY_MS + 2 * MIN;
        assert_eq!(
            loaded
                .suggest(dir.path(), "bot_1", "shared/b.md", now)
                .len(),
            1
        );
        std::fs::remove_file(dir.path().join("shared/a.md")).unwrap();
        assert!(loaded
            .suggest(dir.path(), "bot_1", "shared/b.md", now)
            .is_empty());
    }
}
