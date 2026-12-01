//! P1-3 节点表与观察器端到端集成测试：
//! 1. 计划步骤带可执行验收命令且失败时，即使 Bot 汇报完成，节点也会按客观失败落盘；
//! 2. 改动超过 30 个文件（超过交付物上限）时，第 31 个越界文件仍会被范围检查记为 `F-SCOPE`；
//! 3. 续跑任务只把本轮新改动文件与本轮执行步骤的 `touches` 比对，不继承前序步骤的改动误报 `F-SCOPE`。

use sa_engine::Engine;
use sa_llm::{MockProvider, MockReply};
use sa_orchestrator::{ModelRouter, Orchestrator, ResolvedModel, Settings};
use sa_protocol::{
    CreateTaskRequest, FailureCode, ModelTier, NodeState, NodeVerdict, PermissionMode, TaskState,
    UpdateRoomRequest,
};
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
        max_steps: 45,
        max_parallel_bots: 3,
        max_parallel_harness: sa_orchestrator::DEFAULT_MAX_PARALLEL_HARNESS,
        allow_private_network: false,
        approval_timeout: Duration::from_secs(60),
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
    // 本文件专项测试单轮观察器落盘与人工调用 resume_task 的行为，关闭自动重试回路。
    orchestrator.set_master_auto_retry(false);
    (engine, orchestrator, mock)
}

async fn wait_for_task_state(engine: &Engine, task_id: &sa_protocol::TaskId, expected: TaskState) {
    for _ in 0..300 {
        if engine.get_task(task_id).unwrap().state == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!(
        "任务未进入预期状态 {expected:?}，当前为 {:?}",
        engine.get_task(task_id).unwrap().state
    );
}

#[tokio::test]
async fn acceptance_command_failure_fails_node_even_when_bot_reports_done() {
    let dir = tempfile::tempdir().unwrap();
    let plan = json!({
        "reason": "建立带客观验收命令的步骤",
        "steps": [
            {
                "id": "s1",
                "goal": "修改配置并通过测试",
                "role": "开发",
                "needs": [],
                "effect": "write",
                "touches": ["notes.txt"],
                "check": "echo \"test result: FAILED\"; exit 1",
                "status": "running"
            }
        ]
    })
    .to_string();
    let write_ok = json!({ "path": "notes.txt", "content": "hello\n" }).to_string();
    let report_done = json!({ "status": "done", "summary": "我自认改完了" }).to_string();

    let replies = vec![
        MockReply::tool_calls("", &[("c1", "plan_update", &plan)]),
        MockReply::tool_calls("", &[("c2", "write", &write_ok)]),
        MockReply::tool_calls("", &[("c3", "report", &report_done)]),
        MockReply::text("完成。"),
    ];

    let (engine, orch, _mock) = boot(dir.path(), replies);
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

    let task = orch
        .create_task(
            &room.id,
            CreateTaskRequest {
                title: "验收命令失败测试".into(),
                scope: "验证客观验收命令失败不能记为成功".into(),
                acceptance: Some("验收命令必须返回 0".into()),
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();

    wait_for_task_state(&engine, &task.id, TaskState::Blocked).await;

    let nodes = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].state, NodeState::Failed);
    assert_eq!(nodes[0].verdict, Some(NodeVerdict::Failure));
    assert!(
        nodes[0]
            .signatures
            .iter()
            .any(|s| s.code == FailureCode::Test),
        "预期记录 F-TEST，实际签名：{:?}",
        nodes[0].signatures
    );
    orch.shutdown().await;
}

#[tokio::test]
async fn scope_check_catches_out_of_scope_file_beyond_30_artifact_cap() {
    let dir = tempfile::tempdir().unwrap();
    let plan = json!({
        "reason": "限定只修改 src 目录",
        "steps": [
            {
                "id": "s1",
                "goal": "生成源码文件",
                "role": "开发",
                "needs": [],
                "effect": "write",
                "touches": ["src"],
                "check": "文件生成完成",
                "status": "running"
            }
        ]
    })
    .to_string();

    // 在一次工具批次里写 31 个 src/ 下的文件 + 1 个越界文件 z-config.toml（按字母序排在第 32 位，超过 30 个交付物上限）。
    let mut write_calls: Vec<(String, String, String)> = (1..=31)
        .map(|i| {
            (
                format!("w_{i:02}"),
                "write".to_string(),
                json!({ "path": format!("src/f{i:02}.txt"), "content": format!("ok {i}\n") })
                    .to_string(),
            )
        })
        .collect();
    write_calls.push((
        "w_out".into(),
        "write".into(),
        json!({ "path": "z-config.toml", "content": "oops = true\n" }).to_string(),
    ));
    let call_refs: Vec<(&str, &str, &str)> = write_calls
        .iter()
        .map(|(id, tool, args)| (id.as_str(), tool.as_str(), args.as_str()))
        .collect();
    let report_done = json!({ "status": "done", "summary": "写完了" }).to_string();

    let replies = vec![
        MockReply::tool_calls("", &[("c1", "plan_update", &plan)]),
        MockReply::tool_calls("", &call_refs),
        MockReply::tool_calls("", &[("c3", "report", &report_done)]),
        MockReply::text("完成。"),
    ];

    let (engine, orch, _mock) = boot(dir.path(), replies);
    let room = engine.list_rooms().unwrap().remove(0);
    let bot = engine.list_bots().unwrap().remove(0);

    let task = orch
        .create_task(
            &room.id,
            CreateTaskRequest {
                title: "超过30文件范围检查".into(),
                scope: "验证超过交付物上限的越界文件仍报 F-SCOPE".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();

    wait_for_task_state(&engine, &task.id, TaskState::Review).await;

    let nodes = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].verdict, Some(NodeVerdict::Partial));
    assert!(
        nodes[0]
            .signatures
            .iter()
            .any(|s| s.code == FailureCode::Scope && s.detail.contains("z-config.toml")),
        "预期捕获第 32 个越界文件 z-config.toml，实际签名：{:?}",
        nodes[0].signatures
    );
    orch.shutdown().await;
}

#[tokio::test]
async fn resumed_run_only_checks_its_own_changed_files_against_current_step_scope() {
    let dir = tempfile::tempdir().unwrap();
    let plan_create = json!({
        "reason": "两步计划，分别只改各自目录",
        "steps": [
            {
                "id": "s1",
                "goal": "修改源码",
                "role": "开发",
                "needs": [],
                "effect": "write",
                "touches": ["src"],
                "check": "src/lib.rs 已更新",
                "status": "running"
            },
            {
                "id": "s2",
                "goal": "更新文档",
                "role": "文档",
                "needs": ["s1"],
                "effect": "write",
                "touches": ["README.md"],
                "check": "README.md 已更新",
                "status": "pending"
            }
        ]
    })
    .to_string();
    let write_src = json!({ "path": "src/lib.rs", "content": "pub fn ok() {}\n" }).to_string();
    let finish_s1 = json!({
        "reason": "s1 完成，等待确认后继续 s2",
        "step_updates": [
            { "id": "s1", "status": "done", "outcome": "已写 src/lib.rs" }
        ]
    })
    .to_string();
    let report_wait =
        json!({ "status": "needs_input", "summary": "请确认是否继续更新 README" }).to_string();

    // 第二轮（续跑）：只改 README.md 并完成 s2。
    let write_readme = json!({ "path": "README.md", "content": "# Updated\n" }).to_string();
    let finish_s2 = json!({
        "reason": "s2 完成",
        "step_updates": [
            { "id": "s2", "status": "done", "outcome": "已更新 README.md" }
        ]
    })
    .to_string();
    let report_done = json!({ "status": "done", "summary": "两步全部完成" }).to_string();

    let replies = vec![
        // Run 1
        MockReply::tool_calls("", &[("r1_p1", "plan_update", &plan_create)]),
        MockReply::tool_calls("", &[("r1_w1", "write", &write_src)]),
        MockReply::tool_calls("", &[("r1_p2", "plan_update", &finish_s1)]),
        MockReply::tool_calls("", &[("r1_rep", "report", &report_wait)]),
        MockReply::text("第一步完成，等待确认。"),
        // Run 2
        MockReply::tool_calls("", &[("r2_w1", "write", &write_readme)]),
        MockReply::tool_calls("", &[("r2_p1", "plan_update", &finish_s2)]),
        MockReply::tool_calls("", &[("r2_rep", "report", &report_done)]),
        MockReply::text("全部完成。"),
    ];

    let (engine, orch, _mock) = boot(dir.path(), replies);
    let room = engine.list_rooms().unwrap().remove(0);
    let bot = engine.list_bots().unwrap().remove(0);

    let task = orch
        .create_task(
            &room.id,
            CreateTaskRequest {
                title: "续跑范围隔离测试".into(),
                scope: "验证续跑不会把前序步骤的改动误判为当前步骤越界".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();

    wait_for_task_state(&engine, &task.id, TaskState::Waiting).await;
    orch.resume_task(&task.id, "继续做第二步".to_string(), None)
        .await
        .unwrap();
    wait_for_task_state(&engine, &task.id, TaskState::Review).await;

    let nodes = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes.len(), 2);
    // 第二轮只改了 README.md，完全符合 s2 的 touches，不应有 F-SCOPE。
    assert_eq!(nodes[1].step_id.as_deref(), Some("s2"));
    assert_eq!(nodes[1].state, NodeState::Succeeded);
    assert_eq!(nodes[1].verdict, Some(NodeVerdict::Success));
    assert!(
        nodes[1].signatures.is_empty(),
        "第二轮不应继承第一轮的 src/lib.rs 报超范围，实际签名：{:?}",
        nodes[1].signatures
    );
    orch.shutdown().await;
}

#[tokio::test]
async fn failed_acceptance_check_is_rerun_on_resume_even_when_step_is_marked_done() {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(not(windows))]
    let check_cmd = "test -f passed.flag";
    #[cfg(windows)]
    let check_cmd = "cmd /c \"if not exist passed.flag exit /b 1\"";
    let plan = json!({
        "reason": "单步带验收命令",
        "steps": [
            {
                "id": "s1",
                "goal": "生成 passed.flag 并完成",
                "role": "开发",
                "needs": [],
                "effect": "write",
                "touches": ["passed.flag", "notes.txt"],
                "check": check_cmd,
                "status": "running"
            }
        ]
    })
    .to_string();
    let mark_done = json!({
        "reason": "Bot 自行标 Done",
        "step_updates": [
            { "id": "s1", "status": "done", "outcome": "声称已完成" }
        ]
    })
    .to_string();
    let write_notes = json!({ "path": "notes.txt", "content": "not ready yet\n" }).to_string();
    let write_flag = json!({ "path": "passed.flag", "content": "ok\n" }).to_string();
    let report_done = json!({ "status": "done", "summary": "已完成" }).to_string();

    let replies = vec![
        // Run 1：Bot 把 s1 标 Done 但没写 passed.flag -> 验收失败 -> Blocked
        MockReply::tool_calls("", &[("r1_p1", "plan_update", &plan)]),
        MockReply::tool_calls("", &[("r1_w1", "write", &write_notes)]),
        MockReply::tool_calls("", &[("r1_p2", "plan_update", &mark_done)]),
        MockReply::tool_calls("", &[("r1_rep", "report", &report_done)]),
        MockReply::text("第一轮做完了。"),
        // Run 2（续跑）：Bot 不改计划直接再报 Done，仍然没写 passed.flag -> 必须重跑验收并再次拦截
        MockReply::tool_calls("", &[("r2_rep", "report", &report_done)]),
        MockReply::text("第二轮做完了。"),
        // Run 3（续跑）：补写 passed.flag 再报 Done -> 验收通过 -> Review
        MockReply::tool_calls("", &[("r3_w1", "write", &write_flag)]),
        MockReply::tool_calls("", &[("r3_rep", "report", &report_done)]),
        MockReply::text("第三轮补齐了。"),
    ];

    let (engine, orch, _mock) = boot(dir.path(), replies);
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

    let task = orch
        .create_task(
            &room.id,
            CreateTaskRequest {
                title: "续跑复验失败检查测试".into(),
                scope: "验证步骤已标 Done 但验收失败后，续跑不可跳过检查直接进 Review".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();

    // Run 1 必须失败并进入 Blocked
    wait_for_task_state(&engine, &task.id, TaskState::Blocked).await;
    let nodes1 = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes1.len(), 1);
    assert_eq!(nodes1[0].state, NodeState::Failed);

    // Run 2 续跑：依然没满足验收条件，必须再次 Blocked（绝不能混进 Review）
    orch.resume_task(&task.id, "再试一次".to_string(), None)
        .await
        .unwrap();
    for _ in 0..300 {
        let nodes = engine.list_task_nodes(&task.id).unwrap();
        if nodes.len() >= 2 && nodes[1].state.is_finished() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    wait_for_task_state(&engine, &task.id, TaskState::Blocked).await;
    let nodes2 = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes2.len(), 2);
    assert_eq!(nodes2[1].state, NodeState::Failed);
    assert_eq!(nodes2[1].verdict, Some(NodeVerdict::Failure));
    assert_eq!(nodes2[1].retry_of.as_ref(), Some(&nodes2[0].id));

    // Run 3 续跑：补齐 passed.flag，验收通过，进入 Review
    orch.resume_task(&task.id, "补齐 passed.flag".to_string(), None)
        .await
        .unwrap();
    wait_for_task_state(&engine, &task.id, TaskState::Review).await;
    let nodes3 = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes3.len(), 3);
    assert_eq!(nodes3[2].state, NodeState::Succeeded);
    assert_eq!(nodes3[2].verdict, Some(NodeVerdict::Success));
    orch.shutdown().await;
}

#[tokio::test]
async fn retry_does_not_replay_already_passed_step_check_when_later_step_consumes_its_output() {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(not(windows))]
    let (check_s1, check_s2, move_cmd) = (
        "test -f staging.csv",
        "test -f published.csv",
        "mv staging.csv published.csv",
    );
    #[cfg(windows)]
    let (check_s1, check_s2, move_cmd) = (
        "cmd /c \"if not exist staging.csv exit /b 1\"",
        "cmd /c \"if not exist published.csv exit /b 1\"",
        "Move-Item staging.csv published.csv",
    );

    let plan = json!({
        "reason": "导出中间文件后再发布",
        "steps": [
            {
                "id": "s1",
                "goal": "导出 staging.csv",
                "role": "开发",
                "needs": [],
                "effect": "write",
                "touches": ["staging.csv"],
                "check": check_s1,
                "status": "running"
            },
            {
                "id": "s2",
                "goal": "将 staging.csv 发布为 published.csv",
                "role": "开发",
                "needs": ["s1"],
                "effect": "write",
                "touches": ["staging.csv", "published.csv"],
                "check": check_s2,
                "status": "pending"
            }
        ]
    })
    .to_string();
    let write_staging = json!({ "path": "staging.csv", "content": "a,b\n1,2\n" }).to_string();
    let mark_both_done = json!({
        "reason": "两步均标记完成",
        "step_updates": [
            { "id": "s1", "status": "done", "outcome": "已导出 staging.csv" },
            { "id": "s2", "status": "done", "outcome": "声称已发布" }
        ]
    })
    .to_string();
    let move_staging = json!({ "command": move_cmd }).to_string();
    let report_done = json!({ "status": "done", "summary": "发布完成" }).to_string();

    let replies = vec![
        // Run 1：s1 写出 staging.csv（验收通过），s2 忘写 published.csv（验收失败）-> Blocked
        MockReply::tool_calls("", &[("r1_p1", "plan_update", &plan)]),
        MockReply::tool_calls("", &[("r1_w1", "write", &write_staging)]),
        MockReply::tool_calls("", &[("r1_p2", "plan_update", &mark_both_done)]),
        MockReply::tool_calls("", &[("r1_rep", "report", &report_done)]),
        MockReply::text("第一轮结束。"),
        // Run 2（续跑）：把 staging.csv 挪成 published.csv 后报完成。
        // s1 的中间文件已被消费，但不应重放已通过的 s1 检查；仅复验失败的 s2 并成功进入 Review。
        MockReply::tool_calls("", &[("r2_sh", "shell", &move_staging)]),
        MockReply::tool_calls("", &[("r2_rep", "report", &report_done)]),
        MockReply::text("已把 staging.csv 发布为 published.csv。"),
    ];

    let (engine, orch, _mock) = boot(dir.path(), replies);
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

    let task = orch
        .create_task(
            &room.id,
            CreateTaskRequest {
                title: "续跑不重放已通过步骤检查".into(),
                scope: "验证 s1 已通过、s2 失败后，续跑消费 s1 中间产物仅复验 s2 即可通过".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();

    wait_for_task_state(&engine, &task.id, TaskState::Blocked).await;
    let checks_after_r1 = engine.list_step_checks(&task.id).unwrap();
    assert_eq!(
        checks_after_r1.get("s1").map(|(s, _)| s.as_str()),
        Some("passed")
    );
    assert_eq!(
        checks_after_r1.get("s2").map(|(s, _)| s.as_str()),
        Some("failed")
    );

    orch.resume_task(&task.id, "修复发布步骤".to_string(), None)
        .await
        .unwrap();
    wait_for_task_state(&engine, &task.id, TaskState::Review).await;

    let checks_after_r2 = engine.list_step_checks(&task.id).unwrap();
    assert_eq!(
        checks_after_r2.get("s1").map(|(s, _)| s.as_str()),
        Some("passed")
    );
    assert_eq!(
        checks_after_r2.get("s2").map(|(s, _)| s.as_str()),
        Some("passed")
    );
    let nodes = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes.len(), 2);
    assert_eq!(nodes[1].step_id.as_deref(), Some("s2"));
    assert_eq!(nodes[1].state, NodeState::Succeeded);
    assert_eq!(nodes[1].verdict, Some(NodeVerdict::Success));
    orch.shutdown().await;
}

#[tokio::test]
async fn revised_check_on_done_step_runs_and_multi_step_retry_shares_scope_and_dedups_commands() {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(not(windows))]
    let (check_a_v1, check_a_v2, check_b, check_shared) = (
        "test -f report.csv",
        "test -s report.csv",
        "test -f details.csv",
        "test -f report.csv && test -f details.csv",
    );
    #[cfg(windows)]
    let (check_a_v1, check_a_v2, check_b, check_shared) = (
        "cmd /c \"if not exist report.csv exit /b 1\"",
        "powershell -Command \"if ((Get-Item report.csv).Length -le 0) { exit 1 }\"",
        "cmd /c \"if not exist details.csv exit /b 1\"",
        "cmd /c \"if not exist report.csv exit /b 1 & if not exist details.csv exit /b 1\"",
    );

    let plan_v1 = json!({
        "reason": "两步导出，各自有独立 touches",
        "steps": [
            {
                "id": "s1",
                "goal": "生成 report.csv",
                "role": "开发",
                "needs": [],
                "effect": "write",
                "touches": ["report.csv"],
                "check": check_a_v1,
                "status": "done",
                "outcome": "生成了 report.csv"
            },
            {
                "id": "s2",
                "goal": "生成 details.csv",
                "role": "开发",
                "needs": ["s1"],
                "effect": "write",
                "touches": ["details.csv"],
                "check": check_b,
                "status": "done",
                "outcome": "准备生成 details.csv"
            }
        ]
    })
    .to_string();
    // 续跑时把 s1 的验收命令从「存在」改为「非空」（保持 s1 仍为 Done），但 report.csv 仍是空文件 -> 必须拦截！
    let plan_v2 = json!({
        "reason": "收紧 s1 的验收命令为非空校验",
        "steps": [
            {
                "id": "s1",
                "goal": "生成 report.csv",
                "role": "开发",
                "needs": [],
                "effect": "write",
                "touches": ["report.csv"],
                "check": check_a_v2,
                "status": "done",
                "outcome": "生成了 report.csv"
            },
            {
                "id": "s2",
                "goal": "生成 details.csv",
                "role": "开发",
                "needs": ["s1"],
                "effect": "write",
                "touches": ["details.csv"],
                "check": check_b,
                "status": "done",
                "outcome": "准备生成 details.csv"
            }
        ]
    })
    .to_string();
    // 第三轮两步共享同一验收命令并同时写 report.csv + details.csv（验证去重只执行一次、范围涵盖两步、无 F-SCOPE）。
    let plan_v3 = json!({
        "reason": "两步共用验收命令",
        "steps": [
            {
                "id": "s1",
                "goal": "生成 report.csv",
                "role": "开发",
                "needs": [],
                "effect": "write",
                "touches": ["report.csv"],
                "check": check_shared,
                "status": "done",
                "outcome": "生成了 report.csv"
            },
            {
                "id": "s2",
                "goal": "生成 details.csv",
                "role": "开发",
                "needs": ["s1"],
                "effect": "write",
                "touches": ["details.csv"],
                "check": check_shared,
                "status": "done",
                "outcome": "准备生成 details.csv"
            }
        ]
    })
    .to_string();

    let write_empty_report = json!({ "path": "report.csv", "content": "" }).to_string();
    let write_details = json!({ "path": "details.csv", "content": "d,1\n" }).to_string();
    let write_nonempty_report = json!({ "path": "report.csv", "content": "r,1\n" }).to_string();
    let report_done = json!({ "status": "done", "summary": "完成" }).to_string();

    let replies = vec![
        // Run 1：report.csv 为空（s1 check_a_v1 通过），缺少 details.csv（s2 失败）-> Blocked
        MockReply::tool_calls("", &[("r1_p", "plan_update", &plan_v1)]),
        MockReply::tool_calls("", &[("r1_w", "write", &write_empty_report)]),
        MockReply::tool_calls("", &[("r1_r", "report", &report_done)]),
        MockReply::text("一轮结束"),
        // Run 2：替换 s1 的验收命令为 check_a_v2（非空校验），补齐 details.csv 但 report.csv 仍空 -> 必须重跑 s1 并拦截！
        MockReply::tool_calls("", &[("r2_p", "plan_update", &plan_v2)]),
        MockReply::tool_calls("", &[("r2_w", "write", &write_details)]),
        MockReply::tool_calls("", &[("r2_r", "report", &report_done)]),
        MockReply::text("二轮结束"),
        // Run 3：补齐 report.csv 内容，且两步共享同一验收命令 -> 去重只跑一次、范围涵盖两步、无 F-SCOPE 进入 Review！
        MockReply::tool_calls("", &[("r3_p", "plan_update", &plan_v3)]),
        MockReply::tool_calls("", &[("r3_w1", "write", &write_nonempty_report)]),
        MockReply::tool_calls("", &[("r3_w2", "write", &write_details)]),
        MockReply::tool_calls("", &[("r3_r", "report", &report_done)]),
        MockReply::text("三轮结束"),
    ];

    let (engine, orch, _mock) = boot(dir.path(), replies);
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

    let task = orch
        .create_task(
            &room.id,
            CreateTaskRequest {
                title: "改写验收命令与多步重试范围去重".into(),
                scope: "验证改写 Done 步骤 check 不会沿用旧 pass，且多步修复共享范围、去重命令"
                    .into(),
                acceptance: None,
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();

    // Run 1：s1 passed, s2 failed -> Blocked
    wait_for_task_state(&engine, &task.id, TaskState::Blocked).await;

    // Run 2：s1 命令被改写为非空校验，report.csv 仍空 -> 必须再次 Blocked，绝不进 Review
    orch.resume_task(&task.id, "收紧 s1 检查并补 details.csv".to_string(), None)
        .await
        .unwrap();
    for _ in 0..300 {
        let nodes = engine.list_task_nodes(&task.id).unwrap();
        if nodes.len() >= 2 && nodes[1].state.is_finished() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    wait_for_task_state(&engine, &task.id, TaskState::Blocked).await;
    let checks_r2 = engine.list_step_checks(&task.id).unwrap();
    assert_eq!(checks_r2.get("s1").map(|(s, _)| s.as_str()), Some("failed"));

    // Run 3：补齐 report.csv 并改写两步共享同一验收命令 -> 去重只跑 1 次，且不报 F-SCOPE，成功进入 Review
    orch.resume_task(&task.id, "补齐 report.csv".to_string(), None)
        .await
        .unwrap();
    wait_for_task_state(&engine, &task.id, TaskState::Review).await;
    let nodes = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes.len(), 3);
    assert_eq!(nodes[2].state, NodeState::Succeeded);
    assert_eq!(nodes[2].verdict, Some(NodeVerdict::Success));
    assert!(
        nodes[2].signatures.is_empty(),
        "多步修复同时改动 report.csv 与 details.csv 不应报 F-SCOPE，实际：{:?}",
        nodes[2].signatures
    );
    let checks_r3 = engine.list_step_checks(&task.id).unwrap();
    assert_eq!(checks_r3.get("s1").map(|(s, _)| s.as_str()), Some("passed"));
    assert_eq!(checks_r3.get("s2").map(|(s, _)| s.as_str()), Some("passed"));
    orch.shutdown().await;
}
