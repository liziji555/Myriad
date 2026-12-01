//! P1-2 计划落盘端到端验收测试：
//! 重启核心后，进行中的任务从下一个未完成步骤继续，且落盘计划与修订历史保持一致。

use sa_engine::Engine;
use sa_llm::{MockProvider, MockReply};
use sa_orchestrator::{ModelRouter, Orchestrator, ResolvedModel, Settings};
use sa_protocol::{CreateTaskRequest, EventKind, ModelTier, StepStatus, TaskState};
use sa_store::Store;
use sa_tools::Fence;
use serde_json::json;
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

fn boot(dir: &Path, replies: Vec<MockReply>) -> (Arc<Engine>, Orchestrator, Arc<MockProvider>) {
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
        max_steps: 6,
        max_parallel_bots: 3,
        max_parallel_harness: sa_orchestrator::DEFAULT_MAX_PARALLEL_HARNESS,
        allow_private_network: false,
        approval_timeout: Duration::from_secs(600),
        work_dir: data.join("tasks"),
        github: None,
        budget: Default::default(),
        watchdog: Default::default(),
        routines: Default::default(),
    };
    let orchestrator = Orchestrator::new(
        engine.clone(),
        Arc::new(FixedModels(mock.clone())),
        settings,
    );
    (engine, orchestrator, mock)
}

#[tokio::test]
async fn plan_persists_across_restart_and_resumes_from_next_uncompleted_step() {
    let dir = tempfile::tempdir().unwrap();

    // 第一次启动：Bot 在任务里创建 2 步计划，完成 s1，把 s2 标成 running 后服务关闭（模拟重启）。
    let (task_id, room_id) = {
        let plan1 = json!({
            "reason": "拆成两步实现",
            "steps": [
                {
                    "id": "s1",
                    "goal": "写入第一步文件",
                    "role": "开发",
                    "needs": [],
                    "effect": "write",
                    "touches": ["step1.txt"],
                    "check": "step1.txt 存在",
                    "status": "running"
                },
                {
                    "id": "s2",
                    "goal": "写入第二步文件",
                    "role": "开发",
                    "needs": ["s1"],
                    "effect": "write",
                    "touches": ["step2.txt"],
                    "check": "step2.txt 存在",
                    "status": "pending"
                }
            ]
        })
        .to_string();
        let plan2 = json!({
            "reason": "s1 已完成，开始 s2",
            "step_updates": [
                { "id": "s1", "status": "done", "outcome": "第一步已完成" },
                { "id": "s2", "status": "running" }
            ]
        })
        .to_string();

        let replies = vec![
            MockReply::tool_calls("", &[("call_plan_1", "plan_update", &plan1)]),
            MockReply::tool_calls("", &[("call_plan_2", "plan_update", &plan2)]),
            // 故意挂起等待关闭取消（模拟核心运行中重启）
            MockReply::Hang(vec![]),
        ];

        let (engine, orch, _mock) = boot(dir.path(), replies);
        let room = engine.list_rooms().unwrap().remove(0);
        let bot = engine.list_bots().unwrap().remove(0);
        let task = orch
            .create_task(
                &room.id,
                CreateTaskRequest {
                    title: "重启续跑计划".into(),
                    scope: "完成 s1 和 s2 两步".into(),
                    acceptance: Some("两步都标记完成".into()),
                    owner_bot_id: Some(bot.id),
                },
            )
            .await
            .unwrap();

        // 等到 s2 被标记为 running（说明 s1 已落盘 done，且任务正执行到 s2）。
        let mut reached = false;
        for _ in 0..200 {
            if let Some(plan) = engine.latest_plan(&task.id).unwrap() {
                if plan
                    .steps
                    .iter()
                    .any(|s| s.id == "s1" && s.status == StepStatus::Done)
                    && plan
                        .steps
                        .iter()
                        .any(|s| s.id == "s2" && s.status == StepStatus::Running)
                {
                    reached = true;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(reached, "第一次运行未推进到 s2 running");

        // 模拟核心关闭重启。
        orch.shutdown().await;
        assert_eq!(engine.get_task(&task.id).unwrap().state, TaskState::Open);
        let after_stop = engine.latest_plan(&task.id).unwrap().unwrap();
        // s1 保持 done，被中断的 s2 已复位为 pending。
        assert_eq!(after_stop.steps[0].status, StepStatus::Done);
        assert_eq!(after_stop.steps[1].status, StepStatus::Pending);
        (task.id, room.id)
    };

    // 第二次启动（重启核心）：从落盘计划的下一个未完成步骤 s2 自动继续，不再重做 s1。
    let plan3 = json!({
        "reason": "重启后完成 s2",
        "step_updates": [
            { "id": "s2", "status": "done", "outcome": "第二步在重启后完成" }
        ]
    })
    .to_string();
    let report = json!({
        "status": "done",
        "summary": "s1 和 s2 均已完成"
    })
    .to_string();
    let resume_replies = vec![
        MockReply::tool_calls("", &[("call_plan_3", "plan_update", &plan3)]),
        MockReply::tool_calls("", &[("call_report", "report", &report)]),
        MockReply::text("全部步骤已完成，已提交验收。"),
    ];

    let (engine2, orch2, mock2) = boot(dir.path(), resume_replies);
    orch2.resume_tasks();

    // 等到任务进入待验收。
    let mut delivered = false;
    for _ in 0..200 {
        if engine2.get_task(&task_id).unwrap().state == TaskState::Review {
            delivered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(delivered, "重启后任务未顺利完成进入 Review");

    // 验证重启后给模型的输入包含落盘计划、已完成 s1、以及下一个未完成步骤 s2。
    let requests = mock2.requests();
    assert!(!requests.is_empty());
    let resume_input = requests[0]
        .messages
        .iter()
        .rev()
        .find(|m| m.role == sa_llm::Role::User)
        .map(|m| m.content.as_str())
        .unwrap_or("");
    assert!(
        resume_input.contains("已落盘的任务计划")
            && resume_input.contains("下一个应继续执行的未完成步骤")
            && resume_input.contains("s2"),
        "重启续跑输入缺少计划和下一步提示：{resume_input}"
    );

    // 验证最终计划状态与修订记录完整一致，并产出了 PlanUpdated 事件。
    let history = engine2.get_task_plan(&task_id).unwrap();
    let current = history.current.unwrap();
    assert_eq!(current.steps[0].status, StepStatus::Done);
    assert_eq!(current.steps[0].outcome, "第一步已完成");
    assert_eq!(current.steps[1].status, StepStatus::Done);
    assert_eq!(current.steps[1].outcome, "第二步在重启后完成");
    assert!(history.revisions.len() >= 4);

    let events = engine2.events_after(0, 200).unwrap();
    assert!(events
        .iter()
        .any(|e| e.kind == EventKind::PlanUpdated && e.room_id.as_ref() == Some(&room_id)));

    orch2.shutdown().await;
}
