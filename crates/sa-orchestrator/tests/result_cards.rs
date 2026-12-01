//! P1-6 结构化结果卡端到端验收测试（docs/框架/01-主控与执行.md 第 1.1、6 节 & 05-接口.md 第 6 节）：
//! 1. 执行任务进入 `Review` 时，交付卡自动携带完整 `ResultCard`（结论、文件列表、检查计数、花费/耗时/节点数/重试数、预估对比、分支），
//!    且 `Orchestrator::task_diff` 能返回改动文件的真实 Unified Diff 并拒绝目录穿越；
//! 2. 主控调用 `deliver` 工具能把任务推进到 `Review`、发出结果卡、保留既有检查记录并写入 `MasterActionKind::Deliver` 决策；
//! 3. 失败后自动重试再成功的任务，最终结果卡准确统计 `node_count >= 2` 与 `retry_count >= 1`。

use sa_engine::Engine;
use sa_llm::{MockProvider, MockReply};
use sa_orchestrator::{Budget, ModelRouter, Orchestrator, ResolvedModel, Settings};
use sa_protocol::{
    CreateTaskRequest, MasterActionKind, MessageKind, ModelTier, PermissionMode, TaskState,
    UpdateRoomRequest,
};
use sa_store::Store;
use sa_tools::Fence;
use serde_json::json;
use std::path::Path;
use std::process::Command;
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

fn init_git_repo(work: &Path) {
    let run = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(work)
            .output()
            .expect("git should be installed");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init"]);
    run(&["config", "user.email", "test@myriad.local"]);
    run(&["config", "user.name", "Myriad Test"]);
    std::fs::write(work.join("README.md"), "# demo\n").unwrap();
    run(&["add", "."]);
    run(&["commit", "-m", "initial"]);
}

fn boot(dir: &Path, replies: Vec<MockReply>) -> (Arc<Engine>, Orchestrator) {
    let data = dir.join("data");
    let work = dir.join("work");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    init_git_repo(&work);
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
        budget: Budget {
            currency: "CNY".into(),
            ..Budget::default()
        },
        watchdog: Default::default(),
        routines: Default::default(),
    };
    let orchestrator = Orchestrator::new(engine.clone(), Arc::new(FixedModels(mock)), settings);
    (engine, orchestrator)
}

async fn wait_task_state(engine: &Engine, task_id: &sa_protocol::TaskId, target: TaskState) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let task = engine.get_task(task_id).unwrap();
        if task.state == target {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "任务未在超时前进入 {:?}，当前状态 {:?}，说明={}",
            target,
            task.state,
            task.note
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

#[tokio::test]
async fn worker_delivery_attaches_full_result_card_and_serves_diff() {
    let dir = tempfile::tempdir().unwrap();
    let plan_done = json!({
        "reason": "单步生成文件并跑通验收检查",
        "steps": [
            {
                "id": "s1",
                "goal": "写入 hello.txt 并通过单测",
                "role": "开发",
                "needs": [],
                "effect": "write",
                "touches": ["hello.txt"],
                "check": "echo \"test result: ok. 7 passed; 0 failed; 0 ignored\"",
                "budget": { "cny": 1.5, "minutes": 5 },
                "status": "done",
                "outcome": "已生成 hello.txt"
            }
        ]
    })
    .to_string();
    let write_hello = json!({
        "path": "hello.txt",
        "content": "hello myriad result card\n"
    })
    .to_string();
    let report_done = json!({
        "status": "done",
        "summary": "已生成 hello.txt 并通过全部 7 项测试\n\n详情：写入了测试欢迎语。"
    })
    .to_string();

    let replies = vec![
        MockReply::tool_calls("", &[("c1", "write", &write_hello)]),
        MockReply::tool_calls("", &[("c2", "plan_update", &plan_done)]),
        MockReply::tool_calls("", &[("c3", "report", &report_done)]),
        MockReply::text("任务已完成。"),
    ];

    let (engine, orchestrator) = boot(dir.path(), replies);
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
    let bot = engine.list_bots().unwrap().remove(0);

    let task = orchestrator
        .create_task(
            &room.id,
            CreateTaskRequest {
                title: "生成欢迎文件".into(),
                scope: "创建 hello.txt 并通过检查".into(),
                acceptance: Some("hello.txt 存在且测试通过".into()),
                owner_bot_id: Some(bot.id.clone()),
            },
        )
        .await
        .unwrap();

    wait_task_state(&engine, &task.id, TaskState::Review).await;

    // 1. 交付消息上带有完整的结构化结果卡
    let page = engine.list_messages(&room.id, None, 50).unwrap();
    let delivery = page
        .messages
        .iter()
        .rev()
        .find(|m| m.kind == MessageKind::Delivery && m.task_id.as_ref() == Some(&task.id))
        .expect("进入 Review 必须生成交付卡消息");
    let card = delivery
        .result_card
        .as_ref()
        .expect("交付卡必须附带结构化 ResultCard");

    // 2. 通过 Engine 查询接口拿到的结果卡与消息一致
    let fetched = engine
        .task_result_card(&task.id)
        .unwrap()
        .expect("task_result_card 应返回最新结果卡");
    assert_eq!(&fetched, card);

    // 3. 验证 01 §6 全部固定字段
    assert_eq!(card.conclusion, "已生成 hello.txt 并通过全部 7 项测试");
    assert!(
        card.files.iter().any(|f| f.path == "hello.txt"),
        "结果卡应列出改动文件 hello.txt，实际: {:?}",
        card.files
    );
    let check = card
        .checks
        .iter()
        .find(|c| c.command.contains("7 passed"))
        .expect("结果卡应记录跑过的客观检查命令");
    assert_eq!(check.status, "passed");
    assert_eq!(check.passed, 7);
    assert_eq!(check.failed, 0);
    assert_eq!(card.currency, "CNY");
    assert!(card.node_count >= 1);
    assert_eq!(card.retry_count, 0);
    assert_eq!(card.estimate_comparison.estimated_cost, Some(1.5));
    assert_eq!(card.estimate_comparison.estimated_minutes, Some(5));
    assert!(card.estimate_comparison.summary.contains("预计 1.50 CNY"));
    assert!(card.estimate_comparison.summary.contains("预计 5 分钟"));
    assert!(card.branch.is_some(), "git 仓库任务应附带任务分支名");

    // 4. `Orchestrator::task_diff` 能查看该文件的真实 Unified Diff，并拦截非法路径
    let diff = orchestrator.task_diff(&task.id, "hello.txt").await.unwrap();
    assert_eq!(diff.path, "hello.txt");
    assert!(!diff.binary);
    assert!(
        diff.patch.contains("+hello myriad result card"),
        "Diff 应包含新增内容，实际:\n{}",
        diff.patch
    );
    assert!(
        orchestrator
            .task_diff(&task.id, "../secret.txt")
            .await
            .is_err(),
        "非法穿越路径必须被拒绝"
    );

    orchestrator.shutdown().await;
}

#[tokio::test]
async fn master_deliver_tool_transitions_task_and_preserves_prior_checks() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let work = dir.path().join("work");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    init_git_repo(&work);
    let engine = Arc::new(Engine::new(Store::open(&data.join("state.db")).unwrap()).unwrap());
    engine.ensure_defaults().unwrap();

    let room = engine.list_rooms().unwrap().remove(0);
    let bots = engine.list_bots().unwrap();
    let master = bots
        .iter()
        .find(|b| b.is_master)
        .cloned()
        .unwrap_or_else(|| bots[0].clone());
    assert!(master.is_master, "默认种子团队应包含主控 Bot");

    let task = engine
        .create_task(sa_engine::NewTask {
            room_id: room.id.clone(),
            title: "联调接口并交付".into(),
            scope: "完成后端接口并补测试".into(),
            acceptance: "单测与类型检查全部通过".into(),
            owner_bot_id: Some(master.id.clone()),
            created_by: sa_protocol::Sender::User,
            workspace: String::new(),
        })
        .unwrap();

    // 模拟此前一轮执行已经生成过一条带检查记录的交付卡
    let (run, _, _) = engine.start_run(&task.id, &master.id).unwrap();
    engine
        .finish_run_with_delivery(
            &run.id,
            sa_engine::RunOutcome {
                state: sa_protocol::RunState::Succeeded,
                task_state: Some(TaskState::Review),
                note: String::new(),
                report: Some(sa_protocol::Report {
                    status: sa_protocol::ReportStatus::Done,
                    summary: "初版完成".into(),
                }),
                error: None,
                artifacts: Some(vec![(
                    sa_protocol::ArtifactKind::File,
                    "src/api.rs".into(),
                    "修改".into(),
                )]),
            },
            None,
            &[],
            &[sa_protocol::ResultCardCheck {
                command: "cargo test -p sa-server".into(),
                passed: 12,
                failed: 0,
                status: "passed".into(),
                detail: "12 passed; 0 failed".into(),
            }],
            "CNY",
        )
        .unwrap();

    let deliver_args = json!({
        "task_id": task.id.as_str(),
        "conclusion": "主控复核全部改动无误，正式交付验收",
        "checks": [
            {
                "command": "npm run typecheck",
                "passed": 1,
                "failed": 0,
                "status": "passed",
                "detail": "tsc --noEmit 0 errors"
            }
        ]
    })
    .to_string();

    let mock = Arc::new(MockProvider::scripted(vec![
        MockReply::tool_calls("", &[("d1", "deliver", &deliver_args)]),
        MockReply::text("结果卡已生成，请您验收。"),
    ]));
    let orchestrator = Orchestrator::new(
        engine.clone(),
        Arc::new(FixedModels(mock)),
        Settings {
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
            budget: Budget {
                currency: "CNY".into(),
                ..Budget::default()
            },
            watchdog: Default::default(),
            routines: Default::default(),
        },
    );

    orchestrator
        .post_message(&room.id, "请复核并正式交付这个任务".into())
        .await
        .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(card) = engine.task_result_card(&task.id).unwrap() {
            if card.conclusion == "主控复核全部改动无误，正式交付验收" {
                assert!(
                    card.checks
                        .iter()
                        .any(|c| c.command == "cargo test -p sa-server" && c.passed == 12),
                    "应保留前一轮收集的 cargo test 检查记录: {:?}",
                    card.checks
                );
                assert!(
                    card.checks
                        .iter()
                        .any(|c| c.command == "npm run typecheck" && c.passed == 1),
                    "应包含主控补充的 typecheck 检查记录: {:?}",
                    card.checks
                );
                assert!(card.files.iter().any(|f| f.path == "src/api.rs"));
                break;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "主控未在超时前通过 deliver 工具生成新结果卡"
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }

    let task_after = engine.get_task(&task.id).unwrap();
    assert_eq!(task_after.state, TaskState::Review);

    let decisions = engine.list_master_decisions(&task.id).unwrap();
    assert!(
        decisions
            .iter()
            .any(|d| d.action == MasterActionKind::Deliver),
        "主控调用 deliver 必须记录 MasterActionKind::Deliver 决策"
    );

    orchestrator.shutdown().await;
}

#[tokio::test]
async fn retried_task_reports_accurate_node_and_retry_counts() {
    let dir = tempfile::tempdir().unwrap();
    let check_cmd = if cfg!(windows) {
        "if exist ok.txt (echo 4 passed; 0 failed) else (echo 1 failed & exit /b 1)"
    } else {
        "test -f ok.txt && echo '4 passed; 0 failed' || (echo '1 failed' && exit 1)"
    };
    let plan = json!({
        "reason": "重试测试计划",
        "steps": [
            {
                "id": "s1",
                "goal": "生成 ok.txt",
                "role": "开发",
                "needs": [],
                "effect": "write",
                "touches": ["ok.txt", "wrong.txt"],
                "check": check_cmd,
                "fallback": "检查目标文件名并写入 ok.txt",
                "status": "running"
            }
        ]
    })
    .to_string();
    let write_wrong = json!({ "path": "wrong.txt", "content": "nope\n" }).to_string();
    let report_first = json!({ "status": "done", "summary": "第一次尝试" }).to_string();
    let write_ok = json!({ "path": "ok.txt", "content": "fixed\n" }).to_string();
    let report_second =
        json!({ "status": "done", "summary": "重试后修复成功并全部通过" }).to_string();

    let replies = vec![
        // 第一次尝试：只写 wrong.txt 并 report done -> 客观验收失败
        MockReply::tool_calls("", &[("p1", "plan_update", &plan)]),
        MockReply::tool_calls("", &[("w1", "write", &write_wrong)]),
        MockReply::tool_calls("", &[("r1", "report", &report_first)]),
        MockReply::text("第一次完成"),
        // 第二次尝试（主控自动换做法重试）：写入 ok.txt 并 report done -> 客观验收通过
        MockReply::tool_calls("", &[("w2", "write", &write_ok)]),
        MockReply::tool_calls("", &[("r2", "report", &report_second)]),
        MockReply::text("第二次完成"),
    ];

    let (engine, orchestrator) = boot(dir.path(), replies);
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
    let bot = engine.list_bots().unwrap().remove(0);

    let task = orchestrator
        .create_task(
            &room.id,
            CreateTaskRequest {
                title: "重试后交付的任务".into(),
                scope: "生成 ok.txt 并通过验收".into(),
                acceptance: Some("ok.txt 存在".into()),
                owner_bot_id: Some(bot.id.clone()),
            },
        )
        .await
        .unwrap();

    wait_task_state(&engine, &task.id, TaskState::Review).await;

    let card = engine
        .task_result_card(&task.id)
        .unwrap()
        .expect("重试后进入 Review 必须生成结果卡");
    assert_eq!(card.conclusion, "重试后修复成功并全部通过");
    assert!(
        card.node_count >= 2,
        "至少执行了 2 个节点，实际 {}",
        card.node_count
    );
    assert!(
        card.retry_count >= 1,
        "至少记录了 1 次重试，实际 {}",
        card.retry_count
    );
    assert!(card.files.iter().any(|f| f.path == "ok.txt"));
    assert!(
        card.checks
            .iter()
            .any(|c| c.status == "passed" && c.passed == 4 && c.failed == 0),
        "结果卡应反映最终通过的 4 passed 检查，实际 {:?}",
        card.checks
    );

    orchestrator.shutdown().await;
}
