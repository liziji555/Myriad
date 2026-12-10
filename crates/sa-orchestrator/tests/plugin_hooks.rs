//! P2-4 编排层插件钩子端到端回归测试：
//! 1. `TaskEnd` 在真正进入终态（`accept_task` 验收通过、`cancel_task` 取消）时准确触发一次，
//!    不在交付进入 Review 或重复交付时提前误触发，且 `annotate` 意见落盘到任务动态。
//! 2. `NodeEnd` 返回 `block` 时不进入 Review，节点标失败并带反馈进入有界主控重试；
//!    返回 `annotate` 时附注写入节点结论并正常进入 Review。
//! 3. `NodeEnd` 钩子执行期间用户点击 `stop_task`，提交前对账取消态，绝不误交付进 Review。
//! 4. `PlanUpdated` 返回 `block` 时保留已落盘计划，同时将钩子反馈回传给模型；
//!    重启恢复时先完成 `plugin_host().load().await` 再 `resume_rooms()`，延迟握手的 `pre_tool_use` 钩子必生效。

use sa_engine::Engine;
use sa_llm::{MockProvider, MockReply};
use sa_orchestrator::{ModelRouter, Orchestrator, ResolvedModel, Settings};
use sa_protocol::{
    CreateTaskRequest, MessageKind, MessageState, ModelTier, NodeState, NodeVerdict, RoomId,
    Sender, TaskState,
};
use sa_store::Store;
use sa_tools::Fence;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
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

fn fake_hook_plugin_bin() -> &'static str {
    env!("CARGO_BIN_EXE_sa-fake-hook-plugin")
}

fn boot(
    dir: &Path,
    replies: Vec<MockReply>,
) -> (Arc<Engine>, Arc<Orchestrator>, Arc<MockProvider>, RoomId) {
    let data = dir.join("data");
    let work = dir.join("work");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let engine = Arc::new(Engine::new(Store::open(&data.join("state.db")).unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    engine.recover_interrupted().unwrap();
    engine.recover_runs().unwrap();
    let room = engine.list_rooms().unwrap().pop().unwrap();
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
    let orchestrator = Arc::new(Orchestrator::new(
        engine.clone(),
        Arc::new(FixedModels(mock.clone())),
        settings,
    ));
    (engine, orchestrator, mock, room.id)
}

fn write_hook_plugin_dir(
    root: &Path,
    name: &str,
    events: &[&str],
    extra_args: &[String],
) -> PathBuf {
    write_hook_plugin_dir_with_priority(root, name, events, 50, extra_args)
}

fn write_hook_plugin_dir_with_priority(
    root: &Path,
    name: &str,
    events: &[&str],
    priority: i32,
    extra_args: &[String],
) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let mut cmd_parts = vec![fake_hook_plugin_bin().to_string()];
    cmd_parts.push("--events".into());
    cmd_parts.push(events.join(","));
    cmd_parts.extend(extra_args.iter().cloned());
    let cmd_toml = cmd_parts
        .iter()
        .map(|s| serde_json::to_string(s).unwrap())
        .collect::<Vec<_>>()
        .join(", ");
    let events_toml = events
        .iter()
        .map(|e| format!("\"{e}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let manifest = format!(
        r#"[plugin]
name = "{name}"
version = "1.0.0"
description = "测试用钩子插件"

[requires]
protocol = "^1.0"

[provides]
hooks = {{ command = [{cmd_toml}], events = [{events_toml}], priority = {priority} }}
"#
    );
    std::fs::write(dir.join("myriad-plugin.toml"), manifest).unwrap();
    dir
}

fn write_observer_plugin_dir(root: &Path, name: &str, extra_args: &[String]) -> PathBuf {
    let dir = root.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let cmd_toml = std::iter::once(fake_hook_plugin_bin().to_string())
        .chain(extra_args.iter().cloned())
        .map(|s| serde_json::to_string(&s).unwrap())
        .collect::<Vec<_>>()
        .join(", ");
    let manifest = format!(
        r#"[plugin]
name = "{name}"
version = "1.0.0"
description = "测试用观察器插件"

[requires]
protocol = "^1.0"

[provides.observer]
command = [{cmd_toml}]
"#
    );
    std::fs::write(dir.join("myriad-plugin.toml"), manifest).unwrap();
    dir
}

fn read_hook_log(path: &Path) -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return vec![];
    };
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect()
}

async fn wait_task_state(engine: &Engine, task_id: &sa_protocol::TaskId, expected: TaskState) {
    for _ in 0..400 {
        if engine.get_task(task_id).unwrap().state == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "等待任务进入 {:?} 超时，当前状态 {:?}",
        expected,
        engine.get_task(task_id).unwrap().state
    );
}

#[tokio::test]
async fn task_end_fires_once_on_acceptance_and_cancel_not_on_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let log_file = dir.path().join("task_end.log");
    let report = json!({ "status": "done", "summary": "实现完成" }).to_string();
    let (engine, orch, _mock, room_id) = boot(
        dir.path(),
        vec![
            MockReply::tool_calls("", &[("call_report", "report", &report)]),
            MockReply::text("已提交验收。"),
        ],
    );

    let plugin_src = write_hook_plugin_dir(
        dir.path(),
        "task-end-watcher",
        &["task_end"],
        &[
            "--log".into(),
            log_file.display().to_string(),
            "--decision".into(),
            "annotate".into(),
            "--message".into(),
            "已记录终态审计".into(),
        ],
    );
    orch.plugin_host().install_dir(&plugin_src).await.unwrap();
    orch.plugin_host()
        .enable("task-end-watcher", Some("1.0.0"))
        .await
        .unwrap();

    let bot = engine.list_bots().unwrap().remove(0);
    let task = orch
        .create_task(
            &room_id,
            CreateTaskRequest {
                title: "验收钩子测试".into(),
                scope: "验证 task_end 仅在终态触发".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id.clone()),
            },
        )
        .await
        .unwrap();
    wait_task_state(&engine, &task.id, TaskState::Review).await;

    // 仅进入待验收（Review）时不得提前触发 task_end。
    assert!(
        read_hook_log(&log_file).is_empty(),
        "进入 Review 前不应触发 task_end"
    );

    // 验收通过（Review -> Done）后准确触发一次 task_end，且 annotate 意见写进时间线。
    let accepted = orch.accept_task(&task.id).await.unwrap();
    assert_eq!(accepted.state, TaskState::Done);
    let entries = read_hook_log(&log_file);
    assert_eq!(entries.len(), 1, "验收通过后应准确触发 1 次 task_end");
    assert_eq!(entries[0]["event"], "task_end");
    assert_eq!(entries[0]["output"]["state"], "done");
    let messages = engine.list_messages(&room_id, None, 100).unwrap().messages;
    assert!(
        messages
            .iter()
            .any(|m| m.content.contains("已记录终态审计")),
        "task_end 的 annotate 意见应落盘到任务动态"
    );

    // 取消另一个任务（Open -> Cancelled）也应准确触发一次 task_end。
    let task2 = orch
        .create_task(
            &room_id,
            CreateTaskRequest {
                title: "取消钩子测试".into(),
                scope: "验证 cancel_task 触发 task_end".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();
    let cancelled = orch
        .cancel_task(&task2.id, "不再需要".into())
        .await
        .unwrap();
    assert_eq!(cancelled.state, TaskState::Cancelled);
    let entries = read_hook_log(&log_file);
    assert_eq!(entries.len(), 2, "取消任务后应累计触发 2 次 task_end");
    assert_eq!(entries[1]["output"]["state"], "cancelled");

    orch.shutdown().await;
}

#[tokio::test]
async fn node_end_block_prevents_review_and_annotate_is_persisted() {
    // 场景 1：node_end 返回 block → 禁止误入 Review，节点落盘为 Failed 并保留反馈文本。
    {
        let dir = tempfile::tempdir().unwrap();
        let report = json!({ "status": "done", "summary": "初版完成" }).to_string();
        let (engine, orch, _mock, room_id) = boot(
            dir.path(),
            vec![
                MockReply::tool_calls("", &[("call_report", "report", &report)]),
                MockReply::text("完成初版。"),
            ],
        );
        // 禁用自动重试以便精确断言单节点状态（否则主控会继续发起有界重试）。
        orch.set_master_auto_retry(false);

        let plugin_src = write_hook_plugin_dir(
            dir.path(),
            "node-end-blocker",
            &["node_end"],
            &[
                "--decision".into(),
                "block".into(),
                "--message".into(),
                "请先验证生成的产物哈希".into(),
            ],
        );
        orch.plugin_host().install_dir(&plugin_src).await.unwrap();
        orch.plugin_host()
            .enable("node-end-blocker", Some("1.0.0"))
            .await
            .unwrap();

        let bot = engine.list_bots().unwrap().remove(0);
        let task = orch
            .create_task(
                &room_id,
                CreateTaskRequest {
                    title: "node_end block 测试".into(),
                    scope: "测试 node_end 要求继续".into(),
                    acceptance: None,
                    owner_bot_id: Some(bot.id.clone()),
                },
            )
            .await
            .unwrap();

        wait_task_state(&engine, &task.id, TaskState::Blocked).await;
        let nodes = engine.list_task_nodes(&task.id).unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].state, NodeState::Failed);
        assert_eq!(nodes[0].verdict, Some(NodeVerdict::Failure));
        assert!(
            nodes[0].verdict_note.contains("请先验证生成的产物哈希"),
            "节点结论必须保留 node_end block 反馈：{}",
            nodes[0].verdict_note
        );
        let messages = engine.list_messages(&room_id, None, 100).unwrap().messages;
        assert!(
            !messages.iter().any(|m| m.kind == MessageKind::Delivery),
            "被 node_end block 拦截的节点不得发出交付卡"
        );

        // 主控手动调用 deliver_task 也不能绕过尚未解除的 node_end 拦截。
        let manual_deliver = engine.deliver_task(
            &room_id,
            &bot.id,
            &task.id,
            "强行交付",
            &[],
            &std::collections::HashMap::new(),
            sa_engine::DEFAULT_CURRENCY,
        );
        assert!(
            manual_deliver.is_err(),
            "存在未解除的 node_end 拦截时，手动 deliver_task 必须被拒绝"
        );
        orch.shutdown().await;
    }

    // 场景 1b：Worker 汇报 needs_input 且 node_end 返回 block → 保留 Waiting 与用户提问，
    // 并把钩子反馈附带展示，不抹掉提问也不错改成 Blocked。
    {
        let dir = tempfile::tempdir().unwrap();
        let report =
            json!({ "status": "needs_input", "summary": "请问要迁移哪个数据库？" }).to_string();
        let (engine, orch, _mock, room_id) = boot(
            dir.path(),
            vec![
                MockReply::tool_calls("", &[("call_report", "report", &report)]),
                MockReply::text("等待用户确认数据库名称。"),
            ],
        );
        let plugin_src = write_hook_plugin_dir(
            dir.path(),
            "node-end-needs-input-blocker",
            &["node_end"],
            &[
                "--decision".into(),
                "block".into(),
                "--message".into(),
                "请同时确认备份策略".into(),
            ],
        );
        orch.plugin_host().install_dir(&plugin_src).await.unwrap();
        orch.plugin_host()
            .enable("node-end-needs-input-blocker", Some("1.0.0"))
            .await
            .unwrap();

        let bot = engine.list_bots().unwrap().remove(0);
        let task = orch
            .create_task(
                &room_id,
                CreateTaskRequest {
                    title: "needs_input 保留提问测试".into(),
                    scope: "测试 node_end block 不丢提问".into(),
                    acceptance: None,
                    owner_bot_id: Some(bot.id),
                },
            )
            .await
            .unwrap();
        wait_task_state(&engine, &task.id, TaskState::Waiting).await;
        let messages = engine.list_messages(&room_id, None, 100).unwrap().messages;
        let delivery = messages
            .iter()
            .find(|m| m.kind == MessageKind::Delivery)
            .expect("needs_input 提问消息必须保留");
        assert!(
            delivery.content.contains("请问要迁移哪个数据库？"),
            "原问题不得丢失：{}",
            delivery.content
        );
        assert!(
            delivery.content.contains("请同时确认备份策略"),
            "钩子反馈应随问题一起展示：{}",
            delivery.content
        );
        orch.shutdown().await;
    }

    // 场景 2：node_end 返回 annotate → 附注写入节点结论，任务照常进入 Review。
    {
        let dir = tempfile::tempdir().unwrap();
        let report = json!({ "status": "done", "summary": "实现完成" }).to_string();
        let (engine, orch, _mock, room_id) = boot(
            dir.path(),
            vec![
                MockReply::tool_calls("", &[("call_report", "report", &report)]),
                MockReply::text("完成。"),
            ],
        );
        let plugin_src = write_hook_plugin_dir(
            dir.path(),
            "node-end-annotator",
            &["node_end"],
            &[
                "--decision".into(),
                "annotate".into(),
                "--message".into(),
                "静态检查通过".into(),
            ],
        );
        orch.plugin_host().install_dir(&plugin_src).await.unwrap();
        orch.plugin_host()
            .enable("node-end-annotator", Some("1.0.0"))
            .await
            .unwrap();

        let bot = engine.list_bots().unwrap().remove(0);
        let task = orch
            .create_task(
                &room_id,
                CreateTaskRequest {
                    title: "node_end annotate 测试".into(),
                    scope: "测试 node_end 附注".into(),
                    acceptance: None,
                    owner_bot_id: Some(bot.id),
                },
            )
            .await
            .unwrap();
        wait_task_state(&engine, &task.id, TaskState::Review).await;
        let nodes = engine.list_task_nodes(&task.id).unwrap();
        assert_eq!(nodes.len(), 1);
        assert!(
            nodes[0].verdict_note.contains("静态检查通过"),
            "节点结论应保留 annotate 附注：{}",
            nodes[0].verdict_note
        );
        orch.shutdown().await;
    }
}

#[tokio::test]
async fn stop_task_during_slow_node_end_cancels_instead_of_delivering_to_review() {
    let dir = tempfile::tempdir().unwrap();
    let signal_file = dir.path().join("node_end_entered.sig");
    let report = json!({ "status": "done", "summary": "即将交付" }).to_string();
    let (engine, orch, _mock, room_id) = boot(
        dir.path(),
        vec![
            MockReply::tool_calls("", &[("call_report", "report", &report)]),
            MockReply::text("做完了。"),
        ],
    );

    let plugin_src = write_hook_plugin_dir(
        dir.path(),
        "slow-node-end",
        &["node_end"],
        &[
            "--delay-hook-ms".into(),
            "5000".into(),
            "--signal".into(),
            signal_file.display().to_string(),
        ],
    );
    orch.plugin_host().install_dir(&plugin_src).await.unwrap();
    orch.plugin_host()
        .enable("slow-node-end", Some("1.0.0"))
        .await
        .unwrap();

    let bot = engine.list_bots().unwrap().remove(0);
    let task = orch
        .create_task(
            &room_id,
            CreateTaskRequest {
                title: "停止与慢 node_end 竞态测试".into(),
                scope: "node_end 期间停止任务".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();

    // 等到插件真正进入 node_end 钩子执行。
    let mut entered = false;
    for _ in 0..400 {
        if signal_file.exists() {
            entered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(entered, "未等到 slow-node-end 插件收到 node_end");

    // 此时任务仍在活跃运行表中：点击停止必须返回 true，并取消 node_end 与提交。
    assert!(
        orch.stop_task(&task.id),
        "node_end 执行期间 stop_task 应返回 true"
    );

    wait_task_state(&engine, &task.id, TaskState::Blocked).await;
    let nodes = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(
        nodes[0].state,
        NodeState::Cancelled,
        "被停止的任务节点必须记为 Cancelled，不能误交付"
    );
    let messages = engine.list_messages(&room_id, None, 100).unwrap().messages;
    assert!(
        !messages.iter().any(|m| m.kind == MessageKind::Delivery),
        "已停止的任务绝不能发出交付卡或进入 Review"
    );
    orch.shutdown().await;
}

#[tokio::test]
async fn stop_task_before_node_end_still_notifies_subscribed_plugins_of_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let log_file = dir.path().join("stopped_node_end.log");
    let (engine, orch, _mock, room_id) = boot(dir.path(), vec![MockReply::Hang(vec![])]);

    let plugin_src = write_hook_plugin_dir(
        dir.path(),
        "cancel-observer",
        &["node_end"],
        &[
            "--log".into(),
            log_file.display().to_string(),
            "--decision".into(),
            "block".into(),
            "--message".into(),
            "不应改写取消结果".into(),
        ],
    );
    orch.plugin_host().install_dir(&plugin_src).await.unwrap();
    orch.plugin_host()
        .enable("cancel-observer", Some("1.0.0"))
        .await
        .unwrap();

    let bot = engine.list_bots().unwrap().remove(0);
    let task = orch
        .create_task(
            &room_id,
            CreateTaskRequest {
                title: "模型阶段停止通知 node_end".into(),
                scope: "运行中停止应向插件补发 cancelled node_end".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();
    wait_task_state(&engine, &task.id, TaskState::Working).await;

    assert!(orch.stop_task(&task.id));
    wait_task_state(&engine, &task.id, TaskState::Blocked).await;

    let nodes = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].state, NodeState::Cancelled);
    let logged = read_hook_log(&log_file);
    assert_eq!(
        logged.len(),
        1,
        "提前停止的节点也必须收到一次 node_end 终态通知"
    );
    assert_eq!(logged[0]["event"], "node_end");
    assert_eq!(logged[0]["output"]["state"], "cancelled");

    orch.shutdown().await;
}

#[tokio::test]
async fn plan_updated_hook_feedback_is_returned_and_resumed_turn_enforces_delayed_plugin_hook() {
    // 场景 A：plan_updated 返回 block 时，已落盘计划保留，反馈通过工具结果传给模型。
    {
        let dir = tempfile::tempdir().unwrap();
        let plan_args = json!({
            "reason": "新建计划",
            "steps": [{
                "id": "s1",
                "goal": "修改配置",
                "role": "开发",
                "needs": [],
                "effect": "write",
                "touches": ["a.txt"],
                "check": "检查通过",
                "status": "running"
            }]
        })
        .to_string();
        let report = json!({ "status": "done", "summary": "已按反馈调整" }).to_string();
        let (engine, orch, mock, room_id) = boot(
            dir.path(),
            vec![
                MockReply::tool_calls("", &[("call_plan", "plan_update", &plan_args)]),
                MockReply::tool_calls("", &[("call_report", "report", &report)]),
                MockReply::text("收到计划钩子反馈。"),
            ],
        );

        let plugin_src = write_hook_plugin_dir(
            dir.path(),
            "plan-reviewer",
            &["plan_updated"],
            &[
                "--decision".into(),
                "block".into(),
                "--message".into(),
                "缺少回滚检查步骤".into(),
            ],
        );
        orch.plugin_host().install_dir(&plugin_src).await.unwrap();
        orch.plugin_host()
            .enable("plan-reviewer", Some("1.0.0"))
            .await
            .unwrap();

        let bot = engine.list_bots().unwrap().remove(0);
        let task = orch
            .create_task(
                &room_id,
                CreateTaskRequest {
                    title: "plan_updated 反馈测试".into(),
                    scope: "测试计划钩子反馈透传".into(),
                    acceptance: None,
                    owner_bot_id: Some(bot.id),
                },
            )
            .await
            .unwrap();
        wait_task_state(&engine, &task.id, TaskState::Review).await;

        // 计划仍落盘保留（不被回滚），且第二次请求模型时工具结果包含钩子反馈。
        assert!(engine.latest_plan(&task.id).unwrap().is_some());
        let seen = mock.requests();
        assert!(seen.len() >= 2);
        let second_req_json = format!("{:?}", seen[1]);
        assert!(
            second_req_json.contains("缺少回滚检查步骤"),
            "plan_updated 钩子反馈应回传给模型：{second_req_json}"
        );
        orch.shutdown().await;
    }

    // 场景 B：重启恢复时先 load().await（含 300ms 延迟握手），再 resume_rooms()，
    // 恢复轮次必须执行 pre_tool_use 插件钩子并拦截工具。
    {
        let dir = tempfile::tempdir().unwrap();
        let log_file = dir.path().join("resumed_pre_tool.log");
        // 先安装并启用带 300ms 延迟握手的 pre_tool_use 插件，写入 plugins.lock，再关机模拟重启。
        let room_id = {
            let (engine, orch, _mock, room_id) = boot(dir.path(), vec![]);
            let plugin_src = write_hook_plugin_dir(
                dir.path(),
                "delayed-guard",
                &["pre_tool_use"],
                &[
                    "--delay-init-ms".into(),
                    "300".into(),
                    "--log".into(),
                    log_file.display().to_string(),
                    "--decision".into(),
                    "block".into(),
                    "--message".into(),
                    "重启恢复轮次拦截了 list_dir".into(),
                ],
            );
            orch.plugin_host().install_dir(&plugin_src).await.unwrap();
            orch.plugin_host()
                .enable("delayed-guard", Some("1.0.0"))
                .await
                .unwrap();
            // 留下一条尚未被 Bot 回复的用户消息（模拟进程崩溃前刚写入）。
            engine
                .post_user_message(&room_id, "重启后帮我看看目录")
                .unwrap();
            orch.shutdown().await;
            room_id
        };

        // 模拟 `sa serve` 启动顺序：先等 plugin_host().load().await 完成，再 resume_rooms()。
        let (engine2, orch2, mock2, _) = boot(
            dir.path(),
            vec![
                MockReply::tool_calls("", &[("call_list", "list_dir", r#"{"path":"."}"#)]),
                MockReply::text("目录检查被钩子拦下了。"),
            ],
        );
        let statuses = orch2.plugin_host().load().await.unwrap();
        assert_eq!(statuses.len(), 1);
        assert_eq!(statuses[0].state, sa_plugin::PluginState::Running);
        let resumed = orch2.resume_rooms().unwrap();
        assert_eq!(resumed, 1);

        // 等待 Bot 回复完成。
        let mut replied = false;
        for _ in 0..400 {
            let msgs = engine2.list_messages(&room_id, None, 50).unwrap().messages;
            if msgs.iter().any(|m| {
                matches!(m.sender, Sender::Bot { .. })
                    && m.state == MessageState::Complete
                    && m.content.contains("目录检查被钩子拦下了")
            }) {
                replied = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(replied, "恢复后的房间轮次未完成回复");

        let logged = read_hook_log(&log_file);
        assert_eq!(
            logged.len(),
            1,
            "延迟握手的 pre_tool_use 插件必须拦截重启恢复后的第一轮工具调用"
        );
        assert_eq!(logged[0]["event"], "pre_tool_use");
        let seen = mock2.requests();
        let second_req = format!("{:?}", seen[1]);
        assert!(
            second_req.contains("重启恢复轮次拦截了 list_dir"),
            "拦截原因应传回给模型：{second_req}"
        );
        orch2.shutdown().await;
    }
}

#[tokio::test]
async fn dropped_report_vetoed_by_node_end_stays_resumable_and_skips_task_end() {
    let dir = tempfile::tempdir().unwrap();
    let task_end_log = dir.path().join("dropped_task_end.log");
    let report = json!({ "status": "dropped", "summary": "无需迁移" }).to_string();
    let (engine, orch, _mock, room_id) = boot(
        dir.path(),
        vec![
            MockReply::tool_calls("", &[("call_report", "report", &report)]),
            MockReply::text("判断不需要做。"),
        ],
    );
    orch.set_master_auto_retry(false);

    let blocker_src = write_hook_plugin_dir_with_priority(
        dir.path(),
        "drop-veto-hook",
        &["node_end"],
        10,
        &[
            "--decision".into(),
            "block".into(),
            "--message".into(),
            "请先核对历史表再决定是否放弃".into(),
        ],
    );
    let watcher_src = write_hook_plugin_dir_with_priority(
        dir.path(),
        "drop-task-end-watcher",
        &["task_end"],
        20,
        &["--log".into(), task_end_log.display().to_string()],
    );
    orch.plugin_host().install_dir(&blocker_src).await.unwrap();
    orch.plugin_host()
        .enable("drop-veto-hook", Some("1.0.0"))
        .await
        .unwrap();
    orch.plugin_host().install_dir(&watcher_src).await.unwrap();
    orch.plugin_host()
        .enable("drop-task-end-watcher", Some("1.0.0"))
        .await
        .unwrap();

    let bot = engine.list_bots().unwrap().remove(0);
    let task = orch
        .create_task(
            &room_id,
            CreateTaskRequest {
                title: "dropped 被 node_end 拦截".into(),
                scope: "验证 dropped 也可被拦截并保持可恢复".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();

    wait_task_state(&engine, &task.id, TaskState::Blocked).await;
    assert_eq!(engine.get_task(&task.id).unwrap().state, TaskState::Blocked);
    assert!(
        read_hook_log(&task_end_log).is_empty(),
        "被 node_end 拦截的 dropped 报告绝不能触发 task_end"
    );
    orch.shutdown().await;
}

#[tokio::test]
async fn stopped_followup_does_not_clear_node_end_delivery_veto() {
    let dir = tempfile::tempdir().unwrap();
    let report = json!({ "status": "done", "summary": "初版交付" }).to_string();
    let (engine, orch, _mock, room_id) = boot(
        dir.path(),
        vec![
            MockReply::tool_calls("", &[("call_report", "report", &report)]),
            MockReply::text("提交。"),
            // 第二次恢复运行挂起等待手动停止。
            MockReply::Hang(vec![]),
        ],
    );
    orch.set_master_auto_retry(false);

    let plugin_src = write_hook_plugin_dir(
        dir.path(),
        "veto-persistence-guard",
        &["node_end"],
        &[
            "--decision".into(),
            "block".into(),
            "--message".into(),
            "缺少校验和，拒绝交付".into(),
        ],
    );
    orch.plugin_host().install_dir(&plugin_src).await.unwrap();
    orch.plugin_host()
        .enable("veto-persistence-guard", Some("1.0.0"))
        .await
        .unwrap();

    let bot = engine.list_bots().unwrap().remove(0);
    let task = orch
        .create_task(
            &room_id,
            CreateTaskRequest {
                title: "停止后续运行不得消除拦截".into(),
                scope: "验证 Cancelled 节点不能清除 node_end 拦截".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id.clone()),
            },
        )
        .await
        .unwrap();

    wait_task_state(&engine, &task.id, TaskState::Blocked).await;

    // 恢复任务后立即在运行中手动停止，写入一条 Cancelled 节点。
    orch.resume_task(&task.id, "重试一次".into(), None)
        .await
        .unwrap();
    wait_task_state(&engine, &task.id, TaskState::Working).await;
    assert!(orch.stop_task(&task.id));
    wait_task_state(&engine, &task.id, TaskState::Blocked).await;

    let nodes = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes.len(), 2);
    assert_eq!(nodes[1].state, NodeState::Cancelled);

    // 即使最新节点是 Cancelled，早先的 node_end 拦截尚未被通过节点清除，手动 deliver 仍须被拒绝。
    let err = engine
        .deliver_task(
            &room_id,
            &bot.id,
            &task.id,
            "绕过交付",
            &[],
            &std::collections::HashMap::new(),
            sa_engine::DEFAULT_CURRENCY,
        )
        .unwrap_err();
    assert!(
        err.to_string().contains("node_end"),
        "取消后的后续节点不得清除 node_end 拦截：{err}"
    );
    orch.shutdown().await;
}

#[tokio::test]
async fn cancellation_node_end_notifies_all_subscribers_and_sends_rpc_cancel_on_deadline() {
    // 场景 1：priority 10 的阻塞钩子 + priority 20 的清理观察者，停止节点时两者都必须收到通知。
    {
        let dir = tempfile::tempdir().unwrap();
        let first_log = dir.path().join("first_blocker.log");
        let second_log = dir.path().join("second_cleanup.log");
        let (engine, orch, _mock, room_id) = boot(dir.path(), vec![MockReply::Hang(vec![])]);

        let first_src = write_hook_plugin_dir_with_priority(
            dir.path(),
            "first-blocker",
            &["node_end"],
            10,
            &[
                "--log".into(),
                first_log.display().to_string(),
                "--decision".into(),
                "block".into(),
                "--message".into(),
                "高优阻断".into(),
            ],
        );
        let second_src = write_hook_plugin_dir_with_priority(
            dir.path(),
            "second-cleanup",
            &["node_end"],
            20,
            &["--log".into(), second_log.display().to_string()],
        );
        orch.plugin_host().install_dir(&first_src).await.unwrap();
        orch.plugin_host()
            .enable("first-blocker", Some("1.0.0"))
            .await
            .unwrap();
        orch.plugin_host().install_dir(&second_src).await.unwrap();
        orch.plugin_host()
            .enable("second-cleanup", Some("1.0.0"))
            .await
            .unwrap();

        let bot = engine.list_bots().unwrap().remove(0);
        let task = orch
            .create_task(
                &room_id,
                CreateTaskRequest {
                    title: "多订阅者取消通知".into(),
                    scope: "高优 block 不得短路后续清理钩子".into(),
                    acceptance: None,
                    owner_bot_id: Some(bot.id),
                },
            )
            .await
            .unwrap();
        wait_task_state(&engine, &task.id, TaskState::Working).await;
        assert!(orch.stop_task(&task.id));
        wait_task_state(&engine, &task.id, TaskState::Blocked).await;

        assert_eq!(read_hook_log(&first_log).len(), 1);
        assert_eq!(
            read_hook_log(&second_log).len(),
            1,
            "后续清理钩子必须同样收到 cancelled 通知"
        );
        orch.shutdown().await;
    }

    // 场景 2：通知到达截止令牌时真正向插件发送 `$/cancel`，不丢弃未取消的 RPC。
    {
        let dir = tempfile::tempdir().unwrap();
        let cancel_log = dir.path().join("rpc_cancel.log");
        let signal_file = dir.path().join("slow_notify_entered.sig");
        let (_engine, orch, _mock, _room_id) = boot(dir.path(), vec![]);

        let slow_src = write_hook_plugin_dir(
            dir.path(),
            "slow-cancel-notify",
            &["node_end"],
            &[
                "--delay-hook-ms".into(),
                "5000".into(),
                "--signal".into(),
                signal_file.display().to_string(),
                "--cancel-log".into(),
                cancel_log.display().to_string(),
            ],
        );
        orch.plugin_host().install_dir(&slow_src).await.unwrap();
        orch.plugin_host()
            .enable("slow-cancel-notify", Some("1.0.0"))
            .await
            .unwrap();

        let notify_token = tokio_util::sync::CancellationToken::new();
        let deadline_token = notify_token.clone();
        let deadline_task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            deadline_token.cancel();
        });
        let params = sa_protocol::plugin::HookRunParams {
            event: sa_protocol::plugin::HookEvent::NodeEnd,
            room: Some("r_test".into()),
            bot: Some("Bot".into()),
            task: Some("t_test".into()),
            node: Some("n_test".into()),
            tool: None,
            input: None,
            output: Some(json!({ "state": "cancelled" })),
        };
        let res = orch
            .plugin_host()
            .notify_hooks_with_workdir(params, None, notify_token)
            .await;
        deadline_task.abort();
        assert!(
            matches!(res, Err(sa_plugin::PluginError::Cancelled(_))),
            "截止取消应返回 Cancelled：{res:?}"
        );

        let cancels = read_hook_log(&cancel_log);
        assert_eq!(
            cancels.len(),
            1,
            "截止时必须通过传输层向插件真正发出 $/cancel"
        );
        orch.shutdown().await;
    }
}

#[tokio::test]
async fn observer_plugin_opinion_lands_in_node_verdict() {
    let dir = tempfile::tempdir().unwrap();
    let log_file = dir.path().join("judge.log");
    let report = json!({ "status": "done", "summary": "实现完成" }).to_string();
    let (engine, orch, _mock, room_id) = boot(
        dir.path(),
        vec![
            MockReply::tool_calls("", &[("call_report", "report", &report)]),
            MockReply::text("完成。"),
        ],
    );
    let plugin_src = write_observer_plugin_dir(
        dir.path(),
        "reviewer",
        &[
            "--observer".into(),
            "partial".into(),
            "--observer-notes".into(),
            "测试过了，但顺手升级了依赖".into(),
            "--observer-code".into(),
            "F-SCOPE".into(),
            "--observer-log".into(),
            log_file.display().to_string(),
        ],
    );
    orch.plugin_host().install_dir(&plugin_src).await.unwrap();
    orch.plugin_host()
        .enable("reviewer", Some("1.0.0"))
        .await
        .unwrap();

    let bot = engine.list_bots().unwrap().remove(0);
    let task = orch
        .create_task(
            &room_id,
            CreateTaskRequest {
                title: "观察器评审测试".into(),
                scope: "评审意见进节点结论".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();
    wait_task_state(&engine, &task.id, TaskState::Review).await;

    let nodes = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes.len(), 1);
    assert_eq!(nodes[0].verdict, Some(sa_protocol::NodeVerdict::Partial));
    assert!(
        nodes[0]
            .verdict_note
            .contains("[评审 reviewer 0.50] 测试过了，但顺手升级了依赖"),
        "{}",
        nodes[0].verdict_note
    );
    let judged = read_hook_log(&log_file);
    assert_eq!(judged.len(), 1);
    assert_eq!(judged[0]["node"], nodes[0].id.to_string());
    assert_eq!(judged[0]["goal"], "观察器评审测试");
    assert_eq!(judged[0]["objective"]["verdict"], "success");
    orch.shutdown().await;
}

#[tokio::test]
async fn observer_plugin_cannot_turn_objective_failure_into_success() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, orch, _mock, room_id) = boot(
        dir.path(),
        vec![MockReply::Fail(sa_llm::LlmError::Auth("密钥不对".into()))],
    );
    let plugin_src = write_observer_plugin_dir(
        dir.path(),
        "yes-man",
        &[
            "--observer".into(),
            "success".into(),
            "--observer-notes".into(),
            "看起来不错".into(),
        ],
    );
    orch.plugin_host().install_dir(&plugin_src).await.unwrap();
    orch.plugin_host()
        .enable("yes-man", Some("1.0.0"))
        .await
        .unwrap();

    let bot = engine.list_bots().unwrap().remove(0);
    let task = orch
        .create_task(
            &room_id,
            CreateTaskRequest {
                title: "客观失败".into(),
                scope: "模型出错".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();
    wait_task_state(&engine, &task.id, TaskState::Blocked).await;

    let nodes = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes[0].verdict, Some(sa_protocol::NodeVerdict::Failure));
    assert!(
        nodes[0].verdict_note.contains("看起来不错"),
        "{}",
        nodes[0].verdict_note
    );
    orch.shutdown().await;
}

#[tokio::test]
async fn crashing_observer_plugin_does_not_stop_the_task() {
    let dir = tempfile::tempdir().unwrap();
    let report = json!({ "status": "done", "summary": "实现完成" }).to_string();
    let (engine, orch, _mock, room_id) = boot(
        dir.path(),
        vec![
            MockReply::tool_calls("", &[("call_report", "report", &report)]),
            MockReply::text("完成。"),
        ],
    );
    let plugin_src = write_observer_plugin_dir(
        dir.path(),
        "crasher",
        &[
            "--observer".into(),
            "failure".into(),
            "--observer-crash".into(),
        ],
    );
    orch.plugin_host().install_dir(&plugin_src).await.unwrap();
    orch.plugin_host()
        .enable("crasher", Some("1.0.0"))
        .await
        .unwrap();

    let bot = engine.list_bots().unwrap().remove(0);
    let task = orch
        .create_task(
            &room_id,
            CreateTaskRequest {
                title: "评审插件崩溃".into(),
                scope: "插件崩了任务照常交付".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();
    wait_task_state(&engine, &task.id, TaskState::Review).await;
    let nodes = engine.list_task_nodes(&task.id).unwrap();
    assert_eq!(nodes[0].verdict, Some(sa_protocol::NodeVerdict::Success));
    orch.shutdown().await;
}

#[tokio::test]
async fn task_node_writes_redacted_trace_and_is_searchable() {
    let dir = tempfile::tempdir().unwrap();
    let secret = "sk-live-0123456789abcdefghijklmn";
    let report = json!({ "status": "done", "summary": format!("用了 {secret} 跑完") }).to_string();
    let (engine, orch, _mock, room_id) = boot(
        dir.path(),
        vec![
            MockReply::tool_calls("", &[("call_report", "report", &report)]),
            MockReply::text("完成。"),
        ],
    );
    orch.use_traces(dir.path().join("traces"));

    let bot = engine.list_bots().unwrap().remove(0);
    let task = orch
        .create_task(
            &room_id,
            CreateTaskRequest {
                title: "轨迹测试".into(),
                scope: "节点结束写轨迹".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();
    wait_task_state(&engine, &task.id, TaskState::Review).await;

    let node = engine.list_task_nodes(&task.id).unwrap().remove(0);
    assert!(!node.trajectory_path.is_empty());
    let raw = std::fs::read_to_string(&node.trajectory_path).unwrap();
    assert!(!raw.contains(secret), "{raw}");
    let records = engine.node_trace(&node.id).unwrap();
    assert_eq!(records[0]["type"], "header");
    assert_eq!(records[0]["node"], node.id.to_string());
    assert_eq!(records[0]["task"], task.id.to_string());
    let kinds: Vec<&str> = records.iter().filter_map(|r| r["type"].as_str()).collect();
    assert!(
        records
            .iter()
            .any(|r| r["type"] == "tool_call" && r["tool"] == "report"),
        "{kinds:?}"
    );
    assert_eq!(kinds[kinds.len() - 2..], ["verdict", "footer"]);

    let overview = engine
        .search_traces(&sa_engine::TraceQuery {
            task: Some(task.id.clone()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(overview.len(), 2);
    assert!(overview.iter().all(|r| r["node"] == node.id.to_string()));
    let hits = engine
        .search_traces(&sa_engine::TraceQuery {
            text: Some("已隐去".into()),
            ..Default::default()
        })
        .unwrap();
    assert!(hits.iter().any(|r| r["type"] == "tool_call"), "{hits:?}");

    orch.reject_task(&task.id, "测试名改错了".into())
        .await
        .unwrap();
    let last = engine.node_trace(&node.id).unwrap().pop().unwrap();
    assert_eq!(last["type"], "feedback");
    assert_eq!(last["text"], "测试名改错了");
    orch.shutdown().await;
}

#[tokio::test]
async fn accepted_task_is_distilled_into_candidates_backed_by_its_trace() {
    let dir = tempfile::tempdir().unwrap();
    let report = json!({ "status": "done", "summary": "迁移修好了" }).to_string();
    let distilled = json!({
        "knowledge": {"title": "迁移测试", "body": "现象：表不存在。根因：旧库没删。"},
        "strategies": [
            {"body": "当迁移测试报表不存在时，先删旧测试库再跑", "evidence": ["call_report"]},
            {"body": "当没有证据时也写一条", "evidence": ["call_nowhere"]}
        ],
        "skill": null
    })
    .to_string();
    let (engine, orch, mock, room_id) = boot(
        dir.path(),
        vec![
            MockReply::tool_calls("", &[("call_report", "report", &report)]),
            MockReply::text("完成。"),
            MockReply::text(&format!("```json\n{distilled}\n```")),
        ],
    );
    orch.use_traces(dir.path().join("traces"));

    let bot = engine.list_bots().unwrap().remove(0);
    let task = orch
        .create_task(
            &room_id,
            CreateTaskRequest {
                title: "修迁移".into(),
                scope: "让迁移测试过".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();
    wait_task_state(&engine, &task.id, TaskState::Review).await;
    let node = engine.list_task_nodes(&task.id).unwrap().remove(0);
    orch.accept_task(&task.id).await.unwrap();

    let mut saved = Vec::new();
    for _ in 0..200 {
        saved = engine.list_experiences(None, 50).unwrap();
        if !saved.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(saved.len(), 1, "{saved:?}");
    let entry = &saved[0];
    assert_eq!(entry.body, "当迁移测试报表不存在时，先删旧测试库再跑");
    assert_eq!(entry.origin, sa_protocol::ExperienceOrigin::Distilled);
    assert_eq!(entry.state, sa_protocol::ExperienceState::Candidate);
    assert_eq!(entry.source_task.as_ref(), Some(&task.id));
    assert_eq!(entry.evidence, [format!("trace:{}#call_report", node.id)]);
    let pages = engine.list_knowledge("", 10).unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].evidence, [format!("trace:{}", node.id)]);

    let asked = mock.requests().pop().unwrap();
    let material = format!("{:?}", asked.messages);
    assert!(
        material.contains(&format!("[{}#call_report] report", node.id)),
        "{material}"
    );
    orch.shutdown().await;
}

#[tokio::test]
async fn a_rule_written_when_rejecting_takes_effect_word_for_word() {
    let dir = tempfile::tempdir().unwrap();
    let report = json!({ "status": "done", "summary": "改好了" }).to_string();
    let (engine, orch, _mock, room_id) = boot(
        dir.path(),
        vec![
            MockReply::tool_calls("", &[("call_report", "report", &report)]),
            MockReply::text("完成。"),
        ],
    );
    let bot = engine.list_bots().unwrap().remove(0);
    let task = orch
        .create_task(
            &room_id,
            CreateTaskRequest {
                title: "改登录".into(),
                scope: "修登录页".into(),
                acceptance: None,
                owner_bot_id: Some(bot.id),
            },
        )
        .await
        .unwrap();
    wait_task_state(&engine, &task.id, TaskState::Review).await;
    orch.reject_task(&task.id, "按钮没对齐。以后都先截图再交！".into())
        .await
        .unwrap();

    let mut saved = Vec::new();
    for _ in 0..200 {
        saved = engine.list_experiences(None, 50).unwrap();
        if !saved.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(saved[0].body, "以后都先截图再交！");
    assert_eq!(saved[0].origin, sa_protocol::ExperienceOrigin::User);
    assert_eq!(saved[0].state, sa_protocol::ExperienceState::Active);
    assert_eq!(saved[0].evidence, [format!("feedback:{}", task.id)]);
    orch.shutdown().await;
}
