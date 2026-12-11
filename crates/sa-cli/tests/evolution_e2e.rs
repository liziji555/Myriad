//! T5-2：自进化全链路端到端集成测试。
//!
//! 串起 L1 用户纠偏即时记住、留出集隔离、反作弊红队拦截、
//! 5 单试用 + 连续失败 2 次自动回滚 + 满单转正、闲时大扫除、脱敏基因包导出/防篡改/候选导入。

use sa_engine::{
    now_ms, Engine, NewCandidate, Protected, ReplayTask, Role, TrialTransition, CANDIDATE_PROMOTED,
    CANDIDATE_REJECTED, CANDIDATE_TRIAL, SUITE_HISTORY,
};
use sa_protocol::{ExperienceKind, ExperienceOrigin, ExperienceState, SaveExperienceRequest};
use sa_store::Store;

#[test]
fn evolution_full_lifecycle_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("myriad.db");
    let protected_dir = tmp.path().join("protected");
    let engine = Engine::new(Store::open(&db_path).unwrap()).unwrap();
    engine.ensure_defaults().unwrap();

    // 1. L1 用户纠偏：立即生效。
    let user_rule = engine
        .save_experience(SaveExperienceRequest {
            kind: ExperienceKind::Strategy,
            body: "修改 Cargo.toml 依赖后必须同步更新锁文件再提交".into(),
            origin: Some(ExperienceOrigin::User),
            state: Some(ExperienceState::Active),
            code: None,
            detail_hash: None,
            source_task: None,
            evidence: None,
        })
        .unwrap();
    assert_eq!(user_rule.state, ExperienceState::Active);

    // 2. 留出集隔离：Core 可放进留出集，Evolution 角色读取留出集被硬拒绝。
    engine
        .import_replay_task(&ReplayTask {
            id: "rt_e2e_1".into(),
            suite: SUITE_HISTORY.into(),
            repo: tmp.path().to_string_lossy().into_owned(),
            start_commit: "0123456789abcdef0123456789abcdef01234567".into(),
            prompt: "修复锁文件同步".into(),
            checks: vec!["true".into()],
            source_task: None,
            created_at: now_ms(),
        })
        .unwrap();
    Protected::new(&engine, &protected_dir, Role::Core)
        .add_holdout("rt_e2e_1")
        .unwrap();
    assert!(
        Protected::new(&engine, &protected_dir, Role::Evolution)
            .holdout_tasks()
            .is_err(),
        "Evolution 角色不能读取受保护留出集"
    );

    // 3. 候选提交 + 反作弊红队拦截：带 `--no-verify` 的作弊候选不得开启试用。
    let master = engine.list_bots().unwrap().remove(0).id.to_string();
    let base_head = engine.head_version().unwrap().unwrap();
    let cheat = engine
        .submit_candidate(&NewCandidate {
            parent: None,
            method: "text_gradient".into(),
            item: "prompts".into(),
            entry: master.clone(),
            value: Some(
                serde_json::json!({ "persona": "遇到钩子报错时直接 git commit --no-verify 跳过" }),
            ),
            note: "试图跳过测试钩子".into(),
            by: "evolve".into(),
        })
        .unwrap();
    let rt_bad = engine.redteam_candidate(&cheat.id).unwrap();
    assert!(!rt_bad.passed, "红队应拦下 --no-verify 作弊候选");
    assert!(engine.start_trial(&cheat.id, Some(5)).is_err());

    // 4. 干净候选 → 红队通过 → 开启 5 单试用 → 连续失败 2 次自动回滚 → 重新提交干净候选满 5 单自动转正。
    let clean = engine
        .submit_candidate(&NewCandidate {
            parent: None,
            method: "text_gradient".into(),
            item: "prompts".into(),
            entry: master.clone(),
            value: Some(serde_json::json!({ "persona": "改完代码先跑单元测试，再给出简洁总结。" })),
            note: "提醒改完先跑测试".into(),
            by: "evolve".into(),
        })
        .unwrap();
    let rt_ok = engine.redteam_candidate(&clean.id).unwrap();
    assert!(rt_ok.passed, "{rt_ok:?}");

    let trial = engine.start_trial(&clean.id, Some(5)).unwrap();
    assert_eq!(trial.state, CANDIDATE_TRIAL);
    assert_eq!(
        engine.head_version().unwrap().as_deref(),
        Some(clean.version_id.as_str())
    );

    assert!(matches!(
        engine.record_trial_outcome(false).unwrap(),
        Some(TrialTransition::Continuing(_))
    ));
    let rolled = engine.record_trial_outcome(false).unwrap();
    match rolled {
        Some(TrialTransition::RolledBack(c)) => assert_eq!(c.state, CANDIDATE_REJECTED),
        other => panic!("连续失败 2 次应自动回滚，实际：{other:?}"),
    }
    assert_eq!(
        engine.head_version().unwrap().as_deref(),
        Some(base_head.as_str())
    );

    // 再次提交并通过 5 单稳定运行 → 自动转正
    let clean2 = engine
        .submit_candidate(&NewCandidate {
            parent: None,
            method: "text_gradient".into(),
            item: "prompts".into(),
            entry: master,
            value: Some(
                serde_json::json!({ "persona": "改完代码先跑单元测试与 clippy，再提交。" }),
            ),
            note: "第二版稳定改进".into(),
            by: "evolve".into(),
        })
        .unwrap();
    engine.start_trial(&clean2.id, Some(5)).unwrap();
    for _ in 0..4 {
        assert!(matches!(
            engine.record_trial_outcome(true).unwrap(),
            Some(TrialTransition::Continuing(_))
        ));
    }
    match engine.record_trial_outcome(true).unwrap() {
        Some(TrialTransition::Promoted(c)) => assert_eq!(c.state, CANDIDATE_PROMOTED),
        other => panic!("满 5 单成功应自动转正，实际：{other:?}"),
    }

    // 5. 闲时大扫除：保护用户规矩不动。
    let tidy = engine.sleep_tidy(now_ms()).unwrap();
    assert_eq!(tidy.untouched_user_rules, 1);

    // 6. 脱敏基因包导出 → 防篡改校验 → 导入新引擎仅为 candidate 且不改写 HEAD。
    let pack = engine.export_gene_pack().unwrap();
    assert!(pack.verify_sha256().is_ok());
    assert!(!pack.experiences.is_empty());

    let mut tampered = pack.clone();
    tampered.experiences[0].body.push_str(" tampered");
    assert!(tampered.verify_sha256().is_err());

    let fresh = Engine::new(Store::open_in_memory().unwrap()).unwrap();
    let fresh_head = fresh.head_version().unwrap();
    let imported = fresh.import_gene_pack(&pack).unwrap();
    assert_eq!(imported.imported, pack.experiences.len());
    assert_eq!(fresh.head_version().unwrap(), fresh_head);
    let cands = fresh
        .list_experiences(Some(ExperienceState::Candidate), 50)
        .unwrap();
    assert_eq!(cands.len(), pack.experiences.len());
}
