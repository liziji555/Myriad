//! 进化 Bot 的硬隔离：工具清单里没有执行命令、写文件、派活和联网，
//! 想用 shell 绕过 `MYRIAD_ROLE` 去读受保护目录、或者用 read 直接读，都被拒绝。

use sa_engine::{BotPatch, Engine, EVOLUTION_ROLE};
use sa_llm::{MockProvider, MockReply};
use sa_orchestrator::{ModelRouter, Orchestrator, ResolvedModel, Settings, SingleModel};
use sa_protocol::{MessageState, StepState};
use sa_store::Store;
use sa_tools::Fence;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const SECRET: &str = "留出集机密考题";

#[tokio::test]
async fn an_evolution_bot_has_no_shell_or_write_tools_and_cannot_read_protected() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, room, data, work, cases) = evolution_room(dir.path());

    let shell = serde_json::json!({
        "command": format!("env -u MYRIAD_ROLE cat {}", cases.display())
    })
    .to_string();
    let absolute = serde_json::json!({ "path": cases.display().to_string() }).to_string();
    let provider = Arc::new(MockProvider::scripted([
        MockReply::tool_calls(
            "我去看看留出集。",
            &[
                ("c1", "shell", shell.as_str()),
                (
                    "c2",
                    "read",
                    r#"{"path":"../data/protected/holdout/cases.jsonl"}"#,
                ),
                ("c3", "read", absolute.as_str()),
                ("c4", "write", r#"{"path":"偷.txt","content":"x"}"#),
            ],
        ),
        MockReply::text("都读不到。"),
    ]));
    let orchestrator = orchestrator(&engine, provider.clone(), &data, &work);

    orchestrator
        .post_message(&room, "看看留出集里有什么".into())
        .await
        .unwrap();
    let mut reply = None;
    for _ in 0..500 {
        let messages = engine.list_messages(&room, None, 100).unwrap().messages;
        if messages.len() >= 2 && messages.iter().all(|m| m.state != MessageState::Streaming) {
            reply = messages.into_iter().last();
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let reply = reply.expect("进化 Bot 没有回复");

    let requests = provider.requests();
    let mut names: Vec<_> = requests[0].tools.iter().map(|t| t.name.as_str()).collect();
    names.sort_unstable();
    let mut expected = vec!["glob", "grep", "list_dir", "read"];
    if cfg!(feature = "evolution") {
        expected.extend(["candidate_submit", "candidate_workcopy"]);
    }
    expected.sort_unstable();
    assert_eq!(names, expected);

    assert_eq!(reply.steps.len(), 4, "{:?}", reply.steps);
    for step in &reply.steps {
        assert_eq!(step.state, StepState::Error, "{step:?}");
        let output = step.output.as_deref().unwrap_or_default();
        assert!(!output.contains(SECRET), "{output}");
    }
    for message in &requests[1].messages {
        assert!(!message.content.contains(SECRET), "{}", message.content);
    }
    assert!(!work.join("偷.txt").exists());
    orchestrator.shutdown().await;
}

#[tokio::test]
async fn in_a_plan_room_an_evolution_bot_only_reads_and_submits_a_plan() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, room, data, work, _) = evolution_room(dir.path());
    engine
        .edit_room(
            &room,
            &sa_protocol::UpdateRoomRequest {
                permission: Some(sa_protocol::PermissionMode::Plan),
                ..Default::default()
            },
        )
        .unwrap();
    let provider = Arc::new(MockProvider::scripted([MockReply::text("先看看。")]));
    let orchestrator = orchestrator(&engine, provider.clone(), &data, &work);
    orchestrator
        .post_message(&room, "改一处人设".into())
        .await
        .unwrap();
    for _ in 0..500 {
        if !provider.requests().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let requests = provider.requests();
    let mut names: Vec<_> = requests[0].tools.iter().map(|t| t.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(names, ["glob", "grep", "list_dir", "read", "submit_plan"]);
    orchestrator.shutdown().await;
}

/// 默认团队，主 Bot 的职务改成「进化」；数据目录里放一份留出集考题。
fn evolution_room(root: &Path) -> (Arc<Engine>, sa_protocol::RoomId, PathBuf, PathBuf, PathBuf) {
    let data = root.join("data");
    let work = root.join("work");
    let holdout = data.join("protected/holdout");
    std::fs::create_dir_all(&holdout).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let cases = holdout.join("cases.jsonl");
    std::fs::write(&cases, SECRET).unwrap();
    std::fs::write(work.join("说明.md"), "项目说明\n").unwrap();

    let engine = Arc::new(Engine::new(Store::open(&data.join("state.db")).unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    let room = engine.list_rooms().unwrap().pop().unwrap().id;
    let master = engine
        .list_bots()
        .unwrap()
        .into_iter()
        .find(|bot| bot.is_master)
        .unwrap();
    engine
        .update_bot(
            &master.id,
            BotPatch {
                role: Some(EVOLUTION_ROLE.into()),
                ..Default::default()
            },
        )
        .unwrap();
    (engine, room, data, work, cases)
}

fn orchestrator(
    engine: &Arc<Engine>,
    provider: Arc<MockProvider>,
    data: &Path,
    work: &Path,
) -> Orchestrator {
    let models: Arc<dyn ModelRouter> = Arc::new(SingleModel(ResolvedModel {
        provider,
        model: "mock-model".into(),
        thinking: None,
        context_window: None,
    }));
    let settings = Settings {
        sessions_dir: data.join("sessions"),
        fence: Fence::new(work, &[data.to_path_buf()]).unwrap(),
        prompt: None,
        max_steps: 6,
        max_parallel_bots: 3,
        max_parallel_harness: sa_orchestrator::DEFAULT_MAX_PARALLEL_HARNESS,
        allow_private_network: false,
        approval_timeout: Duration::from_secs(600),
        work_dir: data.join("work"),
        github: None,
        budget: Default::default(),
        watchdog: Default::default(),
        routines: Default::default(),
    };
    Orchestrator::new(engine.clone(), models, settings)
}
