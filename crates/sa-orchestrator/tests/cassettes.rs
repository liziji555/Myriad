//! 端到端：同样的对话第二次回放直接用录下的响应，模型不被调用，花费为 0。

use sa_engine::Engine;
use sa_llm::{CassetteMode, Cassettes, MockProvider, MockReply, Provider};
use sa_orchestrator::{Budget, ModelRouter, Orchestrator, Price, ResolvedModel, Settings};
use sa_protocol::{MessageState, ModelTier, Sender};
use sa_store::Store;
use sa_tools::Fence;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

struct Models(Arc<dyn Provider>);

impl ModelRouter for Models {
    fn resolve(&self, tier: ModelTier) -> Result<ResolvedModel, String> {
        Ok(ResolvedModel {
            provider: self.0.clone(),
            model: format!("mock-{}", tier.as_str()),
            thinking: None,
            context_window: None,
        })
    }
}

fn pricey() -> Budget {
    Budget {
        currency: "CNY".into(),
        default_price: Price {
            input: 1_000_000.0,
            cached_input: 1_000_000.0,
            cache_write: 1_250_000.0,
            output: 1_000_000.0,
        },
        ..Budget::default()
    }
}

fn start(dir: &Path, provider: Arc<dyn Provider>, tapes: &Path) -> (Arc<Engine>, Orchestrator) {
    let data = dir.join("data");
    let workspace = dir.join("ws");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();
    let engine = Arc::new(Engine::new(Store::open(&data.join("state.db")).unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    let settings = Settings {
        sessions_dir: data.join("sessions"),
        fence: Fence::new(&workspace, std::slice::from_ref(&data)).unwrap(),
        prompt: None,
        max_steps: 8,
        max_parallel_bots: 3,
        max_parallel_harness: sa_orchestrator::DEFAULT_MAX_PARALLEL_HARNESS,
        allow_private_network: false,
        approval_timeout: Duration::from_secs(600),
        work_dir: data.join("work"),
        github: None,
        budget: pricey(),
        watchdog: Default::default(),
        routines: Default::default(),
    };
    let orchestrator = Orchestrator::new(engine.clone(), Arc::new(Models(provider)), settings);
    orchestrator.use_cassettes(Cassettes::new(tapes, CassetteMode::Replay));
    (engine, orchestrator)
}

async fn say(engine: &Engine, orchestrator: &Orchestrator, text: &str) -> String {
    let room = engine.list_rooms().unwrap().pop().unwrap().id;
    let sent = orchestrator.post_message(&room, text.into()).await.unwrap();
    for _ in 0..1000 {
        let reply = engine
            .list_messages(&room, None, 100)
            .unwrap()
            .messages
            .into_iter()
            .find(|m| {
                m.seq > sent.seq && m.sender != Sender::User && m.state != MessageState::Streaming
            });
        if let Some(reply) = reply {
            assert_eq!(reply.state, MessageState::Complete, "{reply:?}");
            return reply.content;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("Bot 没有回应「{text}」");
}

#[tokio::test]
async fn the_same_conversation_replayed_a_second_time_costs_nothing() {
    let tapes = tempfile::tempdir().unwrap();

    let first_dir = tempfile::tempdir().unwrap();
    let first_model = Arc::new(MockProvider::scripted([MockReply::text("你好")]));
    let (engine, orchestrator) = start(first_dir.path(), first_model.clone(), tapes.path());
    assert_eq!(say(&engine, &orchestrator, "在吗").await, "你好");
    assert!(orchestrator.usage_summary().await.unwrap().today.cost > 0.0);
    orchestrator.shutdown().await;

    // 换一个全新的数据目录再跑一遍：模型一次都没被调用，花费为 0。
    let second_dir = tempfile::tempdir().unwrap();
    let second_model = Arc::new(MockProvider::scripted([MockReply::text("不该出现")]));
    let (engine, orchestrator) = start(second_dir.path(), second_model.clone(), tapes.path());
    assert_eq!(say(&engine, &orchestrator, "在吗").await, "你好");
    assert_eq!(second_model.requests().len(), 0);
    assert_eq!(orchestrator.usage_summary().await.unwrap().today.cost, 0.0);
    orchestrator.shutdown().await;

    let stats = Cassettes::stats(tapes.path()).unwrap();
    assert_eq!((stats.hits, stats.misses), (1, 1));
}

#[cfg(feature = "team-orchestration")]
#[tokio::test]
async fn the_same_task_replayed_a_second_time_costs_nothing() {
    use sa_protocol::{CreateTaskRequest, TaskState};

    async fn run(engine: &Engine, orchestrator: &Orchestrator) -> TaskState {
        let room = engine.list_rooms().unwrap().pop().unwrap();
        let task = orchestrator
            .create_task(
                &room.id,
                CreateTaskRequest {
                    title: "看目录".into(),
                    scope: "看一眼工作目录".into(),
                    acceptance: None,
                    owner_bot_id: room.host_bot_id.clone(),
                },
            )
            .await
            .unwrap();
        for _ in 0..1000 {
            let state = engine.get_task(&task.id).unwrap().state;
            if !matches!(
                state,
                TaskState::Draft | TaskState::Open | TaskState::Working
            ) {
                return state;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("任务没有做完：{:#?}", engine.get_task(&task.id).unwrap());
    }

    let tapes = tempfile::tempdir().unwrap();
    let list = MockReply::tool_calls("", &[("l1", "list_dir", r#"{"path":"."}"#)]);
    let report = MockReply::tool_calls(
        "",
        &[("r1", "report", r#"{"status":"done","summary":"看完了"}"#)],
    );

    let first_dir = tempfile::tempdir().unwrap();
    let first_model = Arc::new(MockProvider::scripted([
        list,
        report,
        MockReply::text("看完了"),
    ]));
    let (engine, orchestrator) = start(first_dir.path(), first_model.clone(), tapes.path());
    assert_eq!(run(&engine, &orchestrator).await, TaskState::Review);
    let spent = orchestrator.usage_summary().await.unwrap().today.cost;
    assert!(spent > 0.0);
    let calls = first_model.requests().len();
    orchestrator.shutdown().await;

    let second_dir = tempfile::tempdir().unwrap();
    let second_model = Arc::new(MockProvider::scripted([]));
    let (engine, orchestrator) = start(second_dir.path(), second_model.clone(), tapes.path());
    assert_eq!(run(&engine, &orchestrator).await, TaskState::Review);
    assert_eq!(second_model.requests().len(), 0);
    assert_eq!(orchestrator.usage_summary().await.unwrap().today.cost, 0.0);
    orchestrator.shutdown().await;

    let stats = Cassettes::stats(tapes.path()).unwrap();
    assert_eq!(stats.hits as usize, calls);
}
