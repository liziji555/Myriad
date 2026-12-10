//! P1-4 主控动作端到端验收测试（docs/框架/07-路线图与验收.md）：
//! 1. 在故意失败的任务里，主控最多换做法重试 2 次（共 3 次尝试），每次做法严格不同，第 3 次失败后自动给出三段式「说明卡」；
//! 2. 主控调用 `ask_user` 工具发出「提问卡」，关联任务自动置为 `Waiting` 并记录 `AskUser` 决策；
//! 3. 预算耗尽的任务不重试，直接给出「说明卡」。

use sa_engine::Engine;
use sa_llm::{MockProvider, MockReply};
use sa_orchestrator::{Budget, ModelRouter, Orchestrator, ResolvedModel, Settings};
use sa_protocol::{
    CreateTaskRequest, ExperienceKind, FailureCode, MasterActionKind, MessageKind, ModelTier,
    NodeState, NodeVerdict, PermissionMode, SaveExperienceRequest, TaskState, UpdateRoomRequest,
};
use sa_store::Store;
use sa_tools::Fence;
use serde_json::json;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

struct FixedModels(Arc<MockProvider>);

impl ModelRouter for FixedModels {
    fn resolve(&self, tier: ModelTier) -> Result<ResolvedModel, String> {
        Ok(ResolvedModel {
            provider: self.0.clone(),
            model: format!("mock-{}", tier.as_str()),
            thinking: None,
            context_window: None,
        })
    }
}

fn boot_with_budget(
    dir: &Path,
    replies: Vec<MockReply>,
    budget: Budget,
) -> (Arc<Engine>, Orchestrator, Arc<MockProvider>) {
    let data = dir.join("data");
    let work = dir.join("work");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let engine = Arc::new(Engine::new(Store::open(&data.join("state.db")).unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    engine.recover_interrupted().unwrap();
    engine.recover_runs().unwrap();
    let mock = Arc::new(MockProvider::scripted(replies));
    let settings = Settings {
        sessions_dir: data.join("sessions"),
        fence: Fence::new(&work, std::slice::from_ref(&data)).unwrap(),
        prompt: None,
        max_steps: 10,
        max_parallel_bots: 3,
        max_parallel_harness: sa_orchestrator::DEFAULT_MAX_PARALLEL_HARNESS,
        allow_private_network: false,
        approval_timeout: Duration::from_secs(60),
        work_dir: data.join("tasks"),
        github: None,
        budget,
        watchdog: Default::default(),
        routines: Default::default(),
    };
    // 使用默认 master_auto_retry = true（生产行为）
    let orchestrator = Orchestrator::new(
        engine.clone(),
        Arc::new(FixedModels(mock.clone())),
        settings,
    );
    (engine, orchestrator, mock)
}

#[tokio::test]
async fn deliberately_failing_task_retries_at_most_twice_with_different_approaches_then_posts_explanation_card(
) {
    let dir = tempfile::tempdir().unwrap();
    let plan = json!({
        "reason": "单步故意失败验收命令",
        "steps": [
            {
                "id": "s1",
                "goal": "尝试通过严格验收",
                "role": "开发",
                "needs": [],
                "effect": "write",
                "touches": ["attempt.txt"],
                "check": "echo \"test result: FAILED\"; exit 1",
                "fallback": "改用反向排查法重新检查输入",
                "status": "running"
            }
        ]
    })
    .to_string();
    let write_a1 = json!({ "path": "attempt.txt", "content": "try 1\n" }).to_string();
    let write_a2 = json!({ "path": "attempt.txt", "content": "try 2\n" }).to_string();
    let write_a3 = json!({ "path": "attempt.txt", "content": "try 3\n" }).to_string();
    let report_done = json!({ "status": "done", "summary": "已尝试修复" }).to_string();

    let replies = vec![
        // 第 1 次尝试（初始）
        MockReply::tool_calls("", &[("a1_p", "plan_update", &plan)]),
        MockReply::tool_calls("", &[("a1_w", "write", &write_a1)]),
        MockReply::tool_calls("", &[("a1_r", "report", &report_done)]),
        MockReply::text("首次尝试结束。"),
        // 第 2 次尝试（主控第 1 次换做法重试：步骤 fallback 策略）
        MockReply::tool_calls("", &[("a2_w", "write", &write_a2)]),
        MockReply::tool_calls("", &[("a2_r", "report", &report_done)]),
        MockReply::text("第一次重试结束。"),
        // 第 3 次尝试（主控第 2 次换做法重试：换房间里的另一名 Bot）
        MockReply::tool_calls("", &[("a3_w", "write", &write_a3)]),
        MockReply::tool_calls("", &[("a3_r", "report", &report_done)]),
        MockReply::text("第二次重试结束。"),
    ];

    let (engine, orch, _mock) = boot_with_budget(dir.path(), replies, Budget::default());
    let room = engine.list_rooms().unwrap().remove(0);
    engine
        .edit_room(
            &room.id,
            &UpdateRoomRequest {
                permission: Some(PermissionMode::Full),
                ..Default::default()
            },
        )
        .unwrap();
    let master_bot = engine.list_bots().unwrap().remove(0);
    let worker_bot = engine
        .create_bot("工程师", ModelTier::Mid, "负责排查与修复代码")
        .unwrap();
    engine.add_room_member(&room.id, &worker_bot.id).unwrap();

    let task = orch
        .create_task(
            &room.id,
            CreateTaskRequest {
                title: "故意失败的重试上限测试".into(),
                scope: "验证主控最多重试 2 次且每次换做法，然后给出说明卡".into(),
                acceptance: Some("验收命令返回 0".into()),
                owner_bot_id: Some(master_bot.id.clone()),
            },
        )
        .await
        .unwrap();

    // 等到房间出现主控发出的说明卡（MessageKind::Explanation）。
    let mut explanation = None;
    for _ in 0..400 {
        let page = engine.list_messages(&room.id, None, 100).unwrap();
        if let Some(msg) = page
            .messages
            .into_iter()
            .find(|m| m.kind == MessageKind::Explanation && m.task_id.as_ref() == Some(&task.id))
        {
            explanation = Some(msg);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let explanation = explanation.expect("第 3 次失败后主控必须发出说明卡");

    // 给短暂缓冲，确认不会开启第 4 次运行。
    tokio::time::sleep(Duration::from_millis(120)).await;

    let nodes = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(
        nodes.len(),
        3,
        "同一步应恰好执行 3 次（1 次初始 + 2 次换做法重试），实际：{} 次",
        nodes.len()
    );
    assert_eq!(nodes[0].state, NodeState::Reported);
    assert_eq!(nodes[1].state, NodeState::Reported);
    assert_eq!(nodes[2].state, NodeState::Reported);
    assert_eq!(nodes[0].verdict, Some(NodeVerdict::Failure));
    assert_eq!(nodes[1].verdict, Some(NodeVerdict::Failure));
    assert_eq!(nodes[2].verdict, Some(NodeVerdict::Failure));
    assert_eq!(nodes[1].retry_of.as_ref(), Some(&nodes[0].id));
    assert_eq!(nodes[2].retry_of.as_ref(), Some(&nodes[1].id));

    let decisions = engine.list_master_decisions(&task.id).unwrap();
    let retries: Vec<_> = decisions
        .iter()
        .filter(|d| d.action == MasterActionKind::Retry)
        .collect();
    let give_ups: Vec<_> = decisions
        .iter()
        .filter(|d| d.action == MasterActionKind::GiveUp)
        .collect();
    assert_eq!(retries.len(), 2, "主控最多重试 2 次");
    assert_eq!(give_ups.len(), 1, "达到上限后应记录 1 次 GiveUp 决策");

    // 校验 3 次尝试（1 次初始 Dispatch + 2 次 Retry）的做法指纹严格两两不同。
    let attempt_keys: Vec<&str> = decisions
        .iter()
        .filter(|d| {
            matches!(
                d.action,
                MasterActionKind::Dispatch | MasterActionKind::Retry
            )
        })
        .map(|d| d.approach_key.as_str())
        .collect();
    assert_eq!(attempt_keys.len(), 3);
    let unique_keys: HashSet<&str> = attempt_keys.iter().copied().collect();
    assert_eq!(
        unique_keys.len(),
        3,
        "每次重试必须换做法，不能原样重来：{attempt_keys:?}"
    );
    // 第 2 次重试切换了房间里的另一名 Bot（工程师）。
    assert_eq!(nodes[2].bot_id, worker_bot.id);

    // 校验说明卡包含固定三段内容。
    assert!(explanation.content.contains("【说明卡】"));
    assert!(explanation.content.contains("### 做到哪"));
    assert!(explanation.content.contains("### 卡在哪"));
    assert!(explanation.content.contains("### 建议怎么办"));
    assert_eq!(engine.get_task(&task.id).unwrap().state, TaskState::Blocked);

    orch.shutdown().await;
}

#[tokio::test]
async fn master_ask_user_tool_posts_question_card_and_pauses_task_in_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let work = dir.path().join("work");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let engine = Arc::new(Engine::new(Store::open(&data.join("state.db")).unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    let room = engine.list_rooms().unwrap().remove(0);
    let master_bot = engine.list_bots().unwrap().remove(0);

    // 先建一个任务（不立即开工，留给提问卡关联）。
    let task = engine
        .create_task(sa_engine::NewTask {
            room_id: room.id.clone(),
            title: "数据库迁移策略确认".into(),
            scope: "需要用户拍板是否保留旧表".into(),
            acceptance: String::new(),
            owner_bot_id: Some(master_bot.id.clone()),
            created_by: sa_protocol::Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();

    let ask_args = json!({
        "question": "迁移完成后是否立即删除旧表 legacy_logs？",
        "context": "删除旧表不可逆，当前仍有 30 天历史数据。",
        "options": ["保留旧表 7 天观察期", "迁移完立即删除旧表"],
        "recommended": "建议先保留旧表 7 天观察期，确认线上无回滚需求再清理。",
        "task_id": task.id.as_str()
    })
    .to_string();
    let mock = Arc::new(MockProvider::scripted(vec![
        MockReply::tool_calls("", &[("ask_1", "ask_user", &ask_args)]),
        MockReply::text("我已发出提问卡，等你确认方案后继续。"),
    ]));
    let settings = Settings {
        sessions_dir: data.join("sessions"),
        fence: Fence::new(&work, std::slice::from_ref(&data)).unwrap(),
        prompt: None,
        max_steps: 10,
        max_parallel_bots: 3,
        max_parallel_harness: sa_orchestrator::DEFAULT_MAX_PARALLEL_HARNESS,
        allow_private_network: false,
        approval_timeout: Duration::from_secs(60),
        work_dir: data.join("tasks"),
        github: None,
        budget: Budget::default(),
        watchdog: Default::default(),
        routines: Default::default(),
    };
    let orch = Orchestrator::new(engine.clone(), Arc::new(FixedModels(mock)), settings);

    orch.post_message(&room.id, "帮我处理一下数据库迁移".into())
        .await
        .unwrap();

    let mut question_msg = None;
    for _ in 0..300 {
        let page = engine.list_messages(&room.id, None, 100).unwrap();
        if let Some(m) = page
            .messages
            .into_iter()
            .find(|m| m.kind == MessageKind::Question)
        {
            question_msg = Some(m);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let question_msg = question_msg.expect("主控调用 ask_user 后应产生提问卡消息");
    assert!(question_msg.content.contains("【提问卡】"));
    assert!(question_msg.content.contains("保留旧表 7 天观察期"));
    assert_eq!(question_msg.task_id.as_ref(), Some(&task.id));
    assert_eq!(engine.get_task(&task.id).unwrap().state, TaskState::Waiting);

    let decisions = engine.list_master_decisions(&task.id).unwrap();
    assert!(decisions
        .iter()
        .any(|d| d.action == MasterActionKind::AskUser));

    orch.shutdown().await;
}

#[tokio::test]
async fn reported_blocked_with_long_brief_retries_without_resetting_spend_floor() {
    let dir = tempfile::tempdir().unwrap();
    let report_blocked = json!({ "status": "blocked", "summary": "依赖环境暂不可用" }).to_string();
    let replies = vec![
        // 3 次均主动回报 blocked -> 必须触发 2 次换做法重试后给说明卡
        MockReply::tool_calls("", &[("b1", "report", &report_blocked)]),
        MockReply::text("卡住了 1"),
        MockReply::tool_calls("", &[("b2", "report", &report_blocked)]),
        MockReply::text("卡住了 2"),
        MockReply::tool_calls("", &[("b3", "report", &report_blocked)]),
        MockReply::text("卡住了 3"),
    ];
    let (engine, orch, _mock) = boot_with_budget(dir.path(), replies, Budget::default());
    let room = engine.list_rooms().unwrap().remove(0);
    let master_bot = engine.list_bots().unwrap().remove(0);

    // 构造超过 8000 字合并长度的长任务简介（scope 4800 + acceptance 4000），验证不会阻塞自动重试。
    let long_scope = "背景说明".repeat(1200);
    let long_acceptance = "验收要求".repeat(1000);
    let task = orch
        .create_task(
            &room.id,
            CreateTaskRequest {
                title: "长简介与汇报阻塞自动重试".into(),
                scope: long_scope,
                acceptance: Some(long_acceptance),
                owner_bot_id: Some(master_bot.id),
            },
        )
        .await
        .unwrap();

    let mut explanation = None;
    for _ in 0..400 {
        let page = engine.list_messages(&room.id, None, 100).unwrap();
        if let Some(msg) = page
            .messages
            .into_iter()
            .find(|m| m.kind == MessageKind::Explanation && m.task_id.as_ref() == Some(&task.id))
        {
            explanation = Some(msg);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        explanation.is_some(),
        "汇报 blocked 也应经过 2 次换做法重试后输出说明卡"
    );
    let nodes = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes.len(), 3);
    // 自动重试绝不重置 spend_floor（保持初始 0）。
    assert_eq!(engine.task_spend(&task.id).unwrap().floor, 0);

    orch.shutdown().await;
}

#[tokio::test]
async fn draft_question_answer_delivers_question_options_and_reply_to_assigned_bot() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let work = dir.path().join("work");
    std::fs::create_dir_all(&work).unwrap();
    let engine = Arc::new(Engine::new(Store::open_in_memory().unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    let room = engine.list_rooms().unwrap().remove(0);
    let master_bot = engine.list_bots().unwrap().remove(0);
    let worker_bot = engine
        .create_bot("后端工程师", ModelTier::Strong, "负责数据库迁移")
        .unwrap();
    engine.add_room_member(&room.id, &worker_bot.id).unwrap();

    // 创建一个未指派负责人的草稿任务。
    let draft = engine
        .create_task(sa_engine::NewTask {
            room_id: room.id.clone(),
            title: "数据表迁移".into(),
            scope: "按用户选择的目标表执行迁移".into(),
            acceptance: String::new(),
            owner_bot_id: None,
            created_by: sa_protocol::Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    assert_eq!(draft.state, TaskState::Draft);

    let ask_args = json!({
        "question": "本次迁移需要处理哪张表？",
        "context": "两张表结构不同，需要明确目标表名。",
        "options": ["customers", "customers_archive"],
        "recommended": "customers_archive",
        "task_id": draft.id.as_str()
    })
    .to_string();
    let report_done =
        json!({ "status": "done", "summary": "已按选项 2 处理 customers_archive" }).to_string();
    let mock = Arc::new(MockProvider::scripted(vec![
        // 1-2: 主控调用 ask_user 发出提问卡并回复房间
        MockReply::tool_calls("", &[("ask_draft", "ask_user", &ask_args)]),
        MockReply::text("已就草稿发出提问卡。"),
        // 3-4: 被指派的执行 Bot 首轮执行并 report 完成
        MockReply::tool_calls("", &[("rep_1", "report", &report_done)]),
        MockReply::text("已完成迁移。"),
    ]));
    let settings = Settings {
        sessions_dir: data.join("sessions"),
        fence: Fence::new(&work, std::slice::from_ref(&data)).unwrap(),
        prompt: None,
        max_steps: 10,
        max_parallel_bots: 3,
        max_parallel_harness: sa_orchestrator::DEFAULT_MAX_PARALLEL_HARNESS,
        allow_private_network: false,
        approval_timeout: Duration::from_secs(60),
        work_dir: data.join("tasks"),
        github: None,
        budget: Budget::default(),
        watchdog: Default::default(),
        routines: Default::default(),
    };
    let orch = Orchestrator::new(
        engine.clone(),
        Arc::new(FixedModels(mock.clone())),
        settings,
    );

    // 只点名主控提出带编号选项的提问卡，避免房间内其他成员消费脚本回复。
    orch.post_message(
        &room.id,
        format!("@{} 帮我看一下这个迁移草稿", master_bot.name),
    )
    .await
    .unwrap();
    for _ in 0..300 {
        let page = engine.list_messages(&room.id, None, 100).unwrap();
        let has_q = page
            .messages
            .iter()
            .any(|m| m.kind == MessageKind::Question);
        let done_reply = page.messages.iter().any(|m| {
            m.kind == MessageKind::Chat
                && m.state == sa_protocol::MessageState::Complete
                && m.content.contains("已就草稿发出提问卡")
        });
        if has_q && done_reply {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(engine.get_task(&draft.id).unwrap().state, TaskState::Draft);

    // 用户选定负责人并只回复编号「选项 2」，通过 resume_task 同时启动任务。
    orch.resume_task(&draft.id, "选项 2".into(), Some(worker_bot.id.clone()))
        .await
        .unwrap();

    for _ in 0..300 {
        let state = engine.get_task(&draft.id).unwrap().state;
        if state == TaskState::Review {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(engine.get_task(&draft.id).unwrap().state, TaskState::Review);

    // 检查新指派的 Bot 第一轮实际收到的请求里同时包含原问题、两个表名选项和用户的「选项 2」。
    let seen = mock.requests();
    let worker_first_turn = seen
        .iter()
        .find(|req| {
            req.messages
                .iter()
                .any(|m| m.content.contains("【任务】数据表迁移"))
        })
        .expect("应捕获到新指派执行 Bot 的首轮请求");
    let combined: String = worker_first_turn
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        combined.contains("本次迁移需要处理哪张表"),
        "执行 Bot 首轮应看到原问题，实际：{combined}"
    );
    assert!(
        combined.contains("customers") && combined.contains("customers_archive"),
        "执行 Bot 首轮应看到提问卡的完整选项列表，实际：{combined}"
    );
    assert!(
        combined.contains("选项 2"),
        "执行 Bot 首轮应看到用户的回答，实际：{combined}"
    );

    orch.shutdown().await;
}

#[tokio::test]
async fn failed_step_retries_with_the_experience_for_its_signature_and_scores_it() {
    let dir = tempfile::tempdir().unwrap();
    let plan = json!({
        "reason": "单步，验收看文件内容",
        "steps": [
            {
                "id": "s1",
                "goal": "让验收通过",
                "role": "开发",
                "needs": [],
                "effect": "write",
                "touches": ["attempt.txt"],
                "check": "sh -c 'grep -q fixed attempt.txt || { echo \"test result: FAILED\"; exit 1; }'",
                "fallback": "改用反向排查法重新检查输入",
                "status": "running"
            }
        ]
    })
    .to_string();
    let write_bad = json!({ "path": "attempt.txt", "content": "try 1\n" }).to_string();
    let write_fixed = json!({ "path": "attempt.txt", "content": "fixed\n" }).to_string();
    let report_done = json!({ "status": "done", "summary": "已修好" }).to_string();
    let replies = vec![
        MockReply::tool_calls("", &[("a1_p", "plan_update", &plan)]),
        MockReply::tool_calls("", &[("a1_w", "write", &write_bad)]),
        MockReply::tool_calls("", &[("a1_r", "report", &report_done)]),
        MockReply::text("首次尝试结束。"),
        MockReply::tool_calls("", &[("a2_w", "write", &write_fixed)]),
        MockReply::tool_calls("", &[("a2_r", "report", &report_done)]),
        MockReply::text("按经验重试结束。"),
    ];
    let (engine, orch, mock) = boot_with_budget(dir.path(), replies, Budget::default());
    let room = engine.list_rooms().unwrap().remove(0);
    engine
        .edit_room(
            &room.id,
            &UpdateRoomRequest {
                permission: Some(PermissionMode::Full),
                ..Default::default()
            },
        )
        .unwrap();
    let master_bot = engine.list_bots().unwrap().remove(0);
    let lesson = "测试失败时先把 attempt.txt 写成 fixed 再跑验收";
    let exp = engine
        .save_experience(SaveExperienceRequest {
            kind: ExperienceKind::Strategy,
            body: lesson.into(),
            origin: None,
            state: None,
            code: Some(FailureCode::Test),
            detail_hash: None,
            source_task: None,
            evidence: None,
        })
        .unwrap();

    let task = orch
        .create_task(
            &room.id,
            CreateTaskRequest {
                title: "按经验重试".into(),
                scope: "第一次失败后按经验库里的做法重试".into(),
                acceptance: Some("验收命令返回 0".into()),
                owner_bot_id: Some(master_bot.id.clone()),
            },
        )
        .await
        .unwrap();

    let mut scored = None;
    for _ in 0..400 {
        let current = engine.get_experience(&exp.id).unwrap();
        if current.uses > 0 {
            scored = Some(current);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let scored = scored.unwrap_or_else(|| {
        panic!(
            "按经验重试的节点跑完后，经验要记一次成绩：{:#?} {:#?} {:?}",
            engine.list_task_nodes(&task.id).unwrap(),
            engine.list_master_decisions(&task.id).unwrap(),
            engine.get_task(&task.id).unwrap().state
        )
    });
    assert_eq!((scored.uses, scored.wins), (1, 1));

    let nodes = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes.len(), 2);
    assert_eq!(nodes[0].verdict, Some(NodeVerdict::Failure));
    assert_eq!(nodes[0].signatures[0].code, FailureCode::Test);
    assert_eq!(nodes[1].verdict, Some(NodeVerdict::Success));
    assert_eq!(nodes[1].retry_of.as_ref(), Some(&nodes[0].id));

    let retry = engine
        .list_master_decisions(&task.id)
        .unwrap()
        .into_iter()
        .find(|d| d.action == MasterActionKind::Retry)
        .expect("应该有一次重试");
    assert!(
        retry.approach_note.contains(lesson),
        "{}",
        retry.approach_note
    );
    assert_eq!(
        sa_orchestrator::master::experience_in_key(&retry.approach_key),
        Some(exp.id.clone())
    );
    assert!(
        mock.requests()
            .iter()
            .any(|r| format!("{r:?}").contains(&format!("按经验换做法：{lesson}"))),
        "重试输入里要写明按哪条经验换的做法"
    );

    orch.shutdown().await;
}
