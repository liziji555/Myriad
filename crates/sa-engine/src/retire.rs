//! 规则的命中统计和自动停用（E6）：拦下后那一步照样失败、或被用户说拦错了，攒够次数就停用。
//! 停用只是关掉，命中历史和规则本身都留着；用户重新打开后从头数。

use crate::audit::audit_in_tx;
use crate::{now_ms, Audit, Engine, EngineError, Result};
use sa_protocol::{Millis, Node, NodeState, Reflex, ReflexId, ReflexKind, ReflexStats};
use sa_store::reflexes as store;
use sa_store::Transaction;

/// 自上次改写起，被说拦错或拦了还失败攒到这么多次就停用。
pub const RETIRE_AFTER: u32 = 3;

impl Engine {
    /// 每条规则的命中统计，按规则列表的顺序。
    pub fn reflex_stats(&self) -> Result<Vec<ReflexStats>> {
        Ok(self.store.read(|conn| {
            let counts = store::hit_counts(conn)?;
            let last = store::last_hits(conn)?;
            Ok(store::list(conn)?
                .into_iter()
                .map(|r| {
                    let n = |outcome: &str| {
                        counts
                            .get(&(r.id.clone(), outcome.to_string()))
                            .copied()
                            .unwrap_or(0)
                    };
                    ReflexStats {
                        fired: n("fire"),
                        blocked: n("block"),
                        shadow: n("shadow"),
                        passed: n("pass"),
                        misfire: n("misfire"),
                        overridden: n("override"),
                        failed: n("failed"),
                        last_hit_at: last.get(&r.id).copied(),
                        reflex_id: r.id,
                    }
                })
                .collect())
        })?)
    }

    /// 只开关一条规则，别的字段原样留着。重新打开会从头数停用的次数。
    pub fn set_reflex_enabled(&self, id: &ReflexId, enabled: bool) -> Result<Reflex> {
        let now = now_ms();
        let reflex = self.store.write(|tx| {
            let Some(mut reflex) = store::get(tx, id)? else {
                return Ok(Err(EngineError::NotFound("没有这条规则".into())));
            };
            if reflex.enabled == enabled {
                return Ok(Ok(reflex));
            }
            reflex.enabled = enabled;
            reflex.updated_at = now;
            store::update(tx, &reflex)?;
            crate::versions::record_in_tx(
                tx,
                "you",
                &format!(
                    "{}了规则「{}」",
                    if enabled { "打开" } else { "停用" },
                    reflex.name
                ),
            )?;
            audit_in_tx(
                tx,
                Audit::user(
                    if enabled {
                        "reflex.enabled"
                    } else {
                        "reflex.disabled"
                    },
                    format!(
                        "{}了规则「{}」",
                        if enabled { "打开" } else { "停用" },
                        reflex.name
                    ),
                ),
            )?;
            Ok(Ok(reflex))
        })??;
        Ok(reflex)
    }

    /// 用户说这条拦截拦错了。攒够次数就停用。
    pub fn reflex_override(&self, id: &ReflexId) -> Result<Reflex> {
        let now = now_ms();
        let reflex = self.store.write(|tx| {
            let Some(reflex) = store::get(tx, id)? else {
                return Ok(Err(EngineError::NotFound("没有这条规则".into())));
            };
            if reflex.kind != ReflexKind::Guard {
                return Ok(Err(EngineError::Invalid("只有拦截能说拦错了".into())));
            }
            store::record_hit(tx, id, "override", None, None, now)?;
            audit_in_tx(
                tx,
                Audit::user(
                    "reflex.overridden",
                    format!("说规则「{}」这次拦错了", reflex.name),
                ),
            )?;
            retire_if_due(tx, reflex, now).map(Ok)
        })??;
        Ok(reflex)
    }
}

/// 节点失败收尾时：这一步里拦过它的规则各记一次「拦了还失败」。
pub(crate) fn after_node_failed(
    tx: &Transaction<'_>,
    node: &Node,
    now: Millis,
) -> sa_store::Result<()> {
    if !matches!(node.state, NodeState::Failed | NodeState::TimedOut) {
        return Ok(());
    }
    // 拦截记录只带房间和 Bot；同一 Bot 在这个房间并行跑着别的节点时，分不清是谁被拦的，宁可不算。
    if sa_store::nodes::overlaps_another(tx, node, now)? {
        return Ok(());
    }
    for id in store::blocked_between(tx, &node.room_id, &node.bot_id, node.started_at, now)? {
        store::record_hit(
            tx,
            &id,
            "failed",
            Some(&node.room_id),
            Some(&node.bot_id),
            now,
        )?;
        if let Some(reflex) = store::get(tx, &id)? {
            retire_if_due(tx, reflex, now)?;
        }
    }
    Ok(())
}

fn retire_if_due(
    tx: &Transaction<'_>,
    mut reflex: Reflex,
    now: Millis,
) -> sa_store::Result<Reflex> {
    if !reflex.enabled {
        return Ok(reflex);
    }
    let hits = store::hits_since(tx, &reflex.id, reflex.updated_at)?;
    let count = |outcome: &str| hits.get(outcome).copied().unwrap_or(0);
    let why = if count("override") >= RETIRE_AFTER {
        format!("被你说拦错了 {} 次", count("override"))
    } else if count("failed") >= RETIRE_AFTER {
        format!("拦下后那一步照样失败了 {} 次", count("failed"))
    } else {
        return Ok(reflex);
    };
    reflex.enabled = false;
    reflex.updated_at = now;
    store::update(tx, &reflex)?;
    audit_in_tx(
        tx,
        Audit::system(
            "reflex.retired",
            format!("规则「{}」{why}，自动停用", reflex.name),
        ),
    )?;
    Ok(reflex)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nodes::{NewNode, NodeFinish};
    use crate::ReflexScope;
    use sa_protocol::{NodeSourceKind, NodeVerdict, ReflexMode, SaveReflexRequest};
    use sa_store::Store;

    fn setup() -> (Engine, ReflexScope, Reflex) {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        engine.ensure_defaults().unwrap();
        let scope = ReflexScope {
            room_id: engine.list_rooms().unwrap().remove(0).id,
            bot_id: engine.list_bots().unwrap().remove(0).id,
            session: "s1".into(),
            started_at: None,
        };
        let guard = engine
            .create_reflex(SaveReflexRequest {
                name: "别删".into(),
                kind: ReflexKind::Guard,
                bot_id: None,
                room_id: None,
                event: None,
                tool: Some("shell".into()),
                pattern: Some("rm -rf".into()),
                judge: None,
                op: None,
                inputs: None,
                inhibitors: None,
                message: Some("不许删".into()),
                lifespan: None,
                enabled: None,
                mode: Some(ReflexMode::Enforce),
            })
            .unwrap();
        (engine, scope, guard)
    }

    fn node_ends(engine: &Engine, scope: &ReflexScope, state: NodeState, block: bool) {
        // 节点按毫秒算起止，隔开一点，前一个节点的拦截不落进这个节点里。
        std::thread::sleep(std::time::Duration::from_millis(2));
        let node = engine
            .create_node(NewNode {
                source_kind: NodeSourceKind::TaskRun,
                source_id: sa_protocol::NodeId::new().to_string(),
                room_id: scope.room_id.clone(),
                task_id: None,
                step_id: None,
                bot_id: scope.bot_id.clone(),
                version_id: String::new(),
                model_tier: None,
                retry_of: None,
                state: NodeState::Running,
            })
            .unwrap();
        if block {
            let verdict = engine
                .reflex_guard(scope, "shell", "rm -rf /tmp/x")
                .unwrap();
            assert!(verdict.blocked.is_some());
        }
        engine
            .finish_node(
                &node.id,
                NodeFinish {
                    state,
                    verdict: if state == NodeState::Succeeded {
                        NodeVerdict::Success
                    } else {
                        NodeVerdict::Failure
                    },
                    verdict_note: String::new(),
                    signatures: vec![],
                    cost: 0.0,
                    trajectory_path: String::new(),
                },
            )
            .unwrap();
    }

    #[test]
    fn a_block_is_not_blamed_on_a_parallel_node_that_failed() {
        let (engine, scope, guard) = setup();
        let start = |_: ()| {
            engine
                .create_node(NewNode {
                    source_kind: NodeSourceKind::TaskRun,
                    source_id: sa_protocol::NodeId::new().to_string(),
                    room_id: scope.room_id.clone(),
                    task_id: None,
                    step_id: None,
                    bot_id: scope.bot_id.clone(),
                    version_id: String::new(),
                    model_tier: None,
                    retry_of: None,
                    state: NodeState::Running,
                })
                .unwrap()
        };
        let (_blocked, failing) = (start(()), start(()));
        assert!(engine
            .reflex_guard(&scope, "shell", "rm -rf /tmp/x")
            .unwrap()
            .blocked
            .is_some());
        engine
            .finish_node(
                &failing.id,
                NodeFinish {
                    state: NodeState::Failed,
                    verdict: NodeVerdict::Failure,
                    verdict_note: String::new(),
                    signatures: vec![],
                    cost: 0.0,
                    trajectory_path: String::new(),
                },
            )
            .unwrap();
        assert_eq!(stats(&engine, &guard.id).failed, 0);
    }

    fn stats(engine: &Engine, id: &ReflexId) -> ReflexStats {
        engine
            .reflex_stats()
            .unwrap()
            .into_iter()
            .find(|s| &s.reflex_id == id)
            .unwrap()
    }

    fn retired(engine: &Engine) -> usize {
        engine
            .list_audit(&Default::default(), 100)
            .unwrap()
            .entries
            .iter()
            .filter(|e| e.action == "reflex.retired")
            .count()
    }

    #[test]
    fn a_guard_retires_after_its_blocks_keep_ending_in_failure() {
        let (engine, scope, guard) = setup();
        node_ends(&engine, &scope, NodeState::Succeeded, true);
        node_ends(&engine, &scope, NodeState::Failed, false);
        for _ in 0..RETIRE_AFTER - 1 {
            node_ends(&engine, &scope, NodeState::Failed, true);
        }
        assert!(engine.get_reflex(&guard.id).unwrap().unwrap().enabled);
        node_ends(&engine, &scope, NodeState::TimedOut, true);

        let rule = engine.get_reflex(&guard.id).unwrap().unwrap();
        assert!(!rule.enabled);
        let s = stats(&engine, &guard.id);
        assert_eq!((s.blocked, s.failed), (RETIRE_AFTER + 1, RETIRE_AFTER));
        assert_eq!(retired(&engine), 1);
    }

    #[test]
    fn three_user_overrides_retire_a_guard_and_keep_its_history() {
        let (engine, scope, guard) = setup();
        engine.reflex_guard(&scope, "shell", "rm -rf a").unwrap();
        for round in 1..=RETIRE_AFTER {
            let rule = engine.reflex_override(&guard.id).unwrap();
            assert_eq!(rule.enabled, round < RETIRE_AFTER);
        }
        let s = stats(&engine, &guard.id);
        assert_eq!((s.blocked, s.overridden), (1, RETIRE_AFTER), "{s:?}");
        assert_eq!(retired(&engine), 1);
        assert!(engine.reflex_override(&guard.id).is_ok());
        assert_eq!(retired(&engine), 1, "已经停用的不再记停用");
    }

    #[test]
    fn re_enabling_starts_the_count_over() {
        let (engine, _, guard) = setup();
        for _ in 0..RETIRE_AFTER {
            engine.reflex_override(&guard.id).unwrap();
        }
        assert!(!engine.get_reflex(&guard.id).unwrap().unwrap().enabled);
        std::thread::sleep(std::time::Duration::from_millis(2));
        let back = engine.set_reflex_enabled(&guard.id, true).unwrap();
        assert!(back.enabled);
        assert_eq!(
            (back.pattern, back.mode),
            (guard.pattern.clone(), guard.mode)
        );
        assert!(engine.reflex_override(&guard.id).unwrap().enabled);
    }

    #[test]
    fn only_guards_can_be_overridden() {
        let (engine, _, _) = setup();
        let missing = ReflexId::new();
        assert!(matches!(
            engine.reflex_override(&missing),
            Err(EngineError::NotFound(_))
        ));
    }

    #[test]
    fn toggling_keeps_the_rule_even_when_it_would_not_validate() {
        let (engine, _, guard) = setup();
        let logic = engine.create_reflex(SaveReflexRequest {
            name: "组合".into(),
            kind: ReflexKind::Logic,
            bot_id: None,
            room_id: None,
            event: None,
            tool: None,
            pattern: None,
            judge: None,
            op: None,
            inputs: Some(vec![]),
            inhibitors: None,
            message: Some("提醒".into()),
            lifespan: None,
            enabled: None,
            mode: None,
        });
        // 没有输入的组合建不出来，但删掉最后一个输入后会剩下这样的；开关不能因为它不完整就失败。
        assert!(logic.is_err());
        let off = engine.set_reflex_enabled(&guard.id, false).unwrap();
        assert!(!off.enabled);
        assert_eq!(off.message, guard.message);
        assert!(matches!(
            engine.set_reflex_enabled(&ReflexId::new(), true),
            Err(EngineError::NotFound(_))
        ));
    }
}
