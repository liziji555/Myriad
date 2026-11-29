//! 端到端：跨房间委派 `send_to_bot`。真实的 Engine（SQLite 文件）+ 每个 Bot 各自一份脚本的假模型。

use sa_engine::{Engine, HandoffFilter};
use sa_llm::{
    ChatRequest, EventStream, LlmError, MockProvider, MockReply, ModelCaps, Provider, StreamEvent,
};
use sa_orchestrator::{ModelRouter, Orchestrator, ResolvedModel, Settings};
use sa_protocol::{
    Bot, BotHandoff, HandoffState, Message, MessageKind, MessageState, ModelTier, RoomId, Sender,
    StepState,
};
use sa_store::Store;
use sa_tools::Fence;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// 按系统提示词里的名字挑脚本；没有单独脚本的 Bot 用一份空的（调用就失败）。
struct ByBot {
    fallback: Arc<MockProvider>,
    own: Mutex<Vec<(String, Arc<MockProvider>)>>,
}

#[async_trait::async_trait]
impl Provider for ByBot {
    async fn stream(
        &self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<EventStream, LlmError> {
        let system = request
            .messages
            .iter()
            .find(|m| m.role == sa_llm::Role::System)
            .map(|m| m.content.clone())
            .unwrap_or_default();
        let provider = {
            let own = self.own.lock().unwrap();
            own.iter()
                .find(|(name, _)| system.contains(&format!("名字叫「{name}」")))
                .map_or_else(|| self.fallback.clone(), |(_, p)| p.clone())
        };
        provider.stream(request, cancel).await
    }

    fn capabilities(&self, model: &str) -> ModelCaps {
        self.fallback.capabilities(model)
    }
}

struct Models(Arc<ByBot>);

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

struct Rig {
    engine: Arc<Engine>,
    orchestrator: Orchestrator,
    by_bot: Arc<ByBot>,
    /// 默认房间（主控的 1v1）。
    room: RoomId,
    master: Bot,
    coder: Bot,
    tester: Bot,
}

fn start(dir: &Path) -> Rig {
    let data = dir.join("data");
    let work = dir.join("work");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let engine = Arc::new(Engine::new(Store::open(&data.join("state.db")).unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    engine.recover_interrupted().unwrap();
    let room = engine.list_rooms().unwrap().pop().unwrap().id;
    let master = engine.list_bots().unwrap().pop().unwrap();
    let coder = engine
        .create_bot("Coder", ModelTier::Mid, "写代码")
        .unwrap();
    let tester = engine
        .create_bot("Tester", ModelTier::Mid, "写测试")
        .unwrap();
    let by_bot = Arc::new(ByBot {
        fallback: Arc::new(MockProvider::scripted([])),
        own: Mutex::default(),
    });
    let settings = Settings {
        sessions_dir: data.join("sessions"),
        fence: Fence::new(&work, std::slice::from_ref(&data)).unwrap(),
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
    Rig {
        orchestrator: Orchestrator::new(engine.clone(), Arc::new(Models(by_bot.clone())), settings),
        engine,
        by_bot,
        room,
        master,
        coder,
        tester,
    }
}

impl Rig {
    fn script(&self, name: &str, provider: MockProvider) -> Arc<MockProvider> {
        let provider = Arc::new(provider);
        self.by_bot
            .own
            .lock()
            .unwrap()
            .push((name.to_string(), provider.clone()));
        provider
    }

    fn messages(&self, room: &RoomId) -> Vec<Message> {
        self.engine.list_messages(room, None, 100).unwrap().messages
    }

    fn handoffs(&self) -> Vec<BotHandoff> {
        let mut all = self
            .engine
            .list_handoffs(&HandoffFilter::default())
            .unwrap();
        all.reverse();
        all
    }

    fn direct_room(&self, bot: &Bot) -> RoomId {
        self.engine
            .list_rooms()
            .unwrap()
            .into_iter()
            .find(|room| room.member_bot_ids == [bot.id.clone()])
            .expect("委派时建好了 1v1 房间")
            .id
    }

    async fn until(&self, what: &str, test: impl Fn(&Rig) -> bool) {
        for _ in 0..600 {
            if test(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!(
            "等不到：{what}。\n委派：{:#?}\n主控房间：{:#?}",
            self.handoffs(),
            self.messages(&self.room)
        );
    }
}

fn send(id: &str, bot: &str, message: &str) -> (String, String, String) {
    let arguments = serde_json::json!({ "target_bot": bot, "message": message }).to_string();
    (id.to_string(), "send_to_bot".to_string(), arguments)
}

fn calls(list: &[(String, String, String)]) -> MockReply {
    let refs: Vec<(&str, &str, &str)> = list
        .iter()
        .map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str()))
        .collect();
    MockReply::tool_calls("", &refs)
}

fn settled_bot_replies(messages: &[Message], bot: &Bot) -> Vec<Message> {
    messages
        .iter()
        .filter(|m| {
            m.kind == MessageKind::Chat
                && m.state != MessageState::Streaming
                && matches!(&m.sender, Sender::Bot { bot_id } if bot_id == &bot.id)
        })
        .cloned()
        .collect()
}

/// A 派给 B → B 在自己的 1v1 房间里做完 → 结果自动回到 A 的房间叫醒 A 汇总。
#[tokio::test]
async fn a_handoff_runs_in_the_targets_room_and_wakes_the_sender_with_the_result() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path());
    let master = rig.script(
        "助手",
        MockProvider::scripted([
            calls(&[send("s1", "Coder", "把登录页的 bug 修掉")]),
            MockReply::text("已经派给 Coder 了"),
            MockReply::text("汇总：Coder 已经修好了"),
        ]),
    );
    // Coder 慢一点：主控先说完这一轮，结果回来时它已经闲下来了。
    let coder = rig.script(
        "Coder",
        MockProvider::scripted([MockReply::text("修好了")])
            .with_chunk_delay(Duration::from_millis(30)),
    );
    rig.orchestrator
        .post_message(&rig.room, "让 Coder 修登录页".into())
        .await
        .unwrap();

    rig.until("主控汇总完", |r| {
        settled_bot_replies(&r.messages(&r.room), &r.master)
            .iter()
            .any(|m| m.content.contains("汇总"))
    })
    .await;

    let handoffs = rig.handoffs();
    assert_eq!(handoffs.len(), 1);
    let handoff = &handoffs[0];
    assert_eq!(handoff.state, HandoffState::Done);
    assert_eq!(handoff.result_summary, "修好了");
    assert_eq!(handoff.from_bot_id, rig.master.id);
    assert_eq!(handoff.to_bot_id, rig.coder.id);
    assert_eq!(handoff.origin_room_id, rig.room);

    // Coder 的 1v1 房间：委派单 + 它的回复。
    let coder_room = rig.direct_room(&rig.coder);
    assert_eq!(handoff.target_room_id, coder_room);
    let in_coder_room = rig.messages(&coder_room);
    assert_eq!(in_coder_room[0].kind, MessageKind::Handoff);
    assert_eq!(in_coder_room[0].mentions, vec![rig.coder.id.clone()]);
    assert_eq!(in_coder_room[1].content, "修好了");
    let heard = &coder.requests()[0];
    let asked = heard
        .messages
        .iter()
        .find(|m| m.role == sa_llm::Role::User)
        .unwrap();
    assert!(
        asked
            .content
            .contains("「助手」用 send_to_bot 委派给你的活"),
        "{}",
        asked.content
    );
    assert!(asked.content.contains("把登录页的 bug 修掉"));

    // 主控房间：人说的、主控派活的回复（带 send_to_bot 那一步）、协作回报、主控的汇总。
    let in_room = rig.messages(&rig.room);
    let first = &settled_bot_replies(&in_room, &rig.master)[0];
    assert_eq!(first.steps[0].tool, "send_to_bot");
    assert_eq!(first.steps[0].state, StepState::Ok);
    assert_eq!(handoff.origin_message_id.as_ref(), Some(&first.id));
    let report = in_room
        .iter()
        .find(|m| m.kind == MessageKind::Handoff)
        .expect("结果回到了主控房间");
    assert_eq!(report.mentions, vec![rig.master.id.clone()]);
    assert!(
        report.content.contains("结果：修好了"),
        "{}",
        report.content
    );
    let last = master.requests().pop().unwrap();
    assert!(last
        .messages
        .iter()
        .any(|m| m.role == sa_llm::Role::User && m.content.contains("【协作回报】")));
    rig.orchestrator.shutdown().await;
}

/// 一次派给两个：两个都做完才回报一次，主控只被叫醒一次。
#[tokio::test]
async fn fan_out_reports_once_after_every_branch_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path());
    let master = rig.script(
        "助手",
        MockProvider::scripted([
            calls(&[
                send("s1", "Coder", "写实现"),
                send("s2", "Tester", "写测试"),
            ]),
            MockReply::text("派出去了"),
            MockReply::text("两边都好了"),
        ]),
    );
    rig.script(
        "Coder",
        MockProvider::scripted([MockReply::text("实现好了")])
            .with_chunk_delay(Duration::from_millis(20)),
    );
    rig.script(
        "Tester",
        MockProvider::scripted([MockReply::text("测试也好了，覆盖率很高")])
            .with_chunk_delay(Duration::from_millis(20)),
    );
    rig.orchestrator
        .post_message(&rig.room, "分头做".into())
        .await
        .unwrap();
    rig.until("主控汇总完", |r| {
        settled_bot_replies(&r.messages(&r.room), &r.master)
            .iter()
            .any(|m| m.content == "两边都好了")
    })
    .await;
    // 再等一会儿：不该有第二次回报。
    tokio::time::sleep(Duration::from_millis(200)).await;
    let reports: Vec<Message> = rig
        .messages(&rig.room)
        .into_iter()
        .filter(|m| m.kind == MessageKind::Handoff)
        .collect();
    assert_eq!(reports.len(), 1);
    assert!(reports[0].content.contains("实现好了") && reports[0].content.contains("覆盖率"));
    assert_eq!(master.requests().len(), 3, "主控只被结果叫醒一次");
    assert!(rig.handoffs().iter().all(|h| h.state == HandoffState::Done));
    rig.orchestrator.shutdown().await;
}

/// 多级：主控 → Coder → Tester。Tester 做完叫醒 Coder，Coder 汇总完再往上叫醒主控；
/// Coder 想再派回主控（A → B → A）被拦下。
#[tokio::test]
async fn nested_results_bubble_up_and_cycles_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path());
    rig.script(
        "助手",
        MockProvider::scripted([
            calls(&[send("s1", "Coder", "做功能并让人测")]),
            MockReply::text("交给 Coder 了"),
            MockReply::text("最终：功能和测试都完成"),
        ]),
    );
    let coder = rig.script(
        "Coder",
        MockProvider::scripted([
            calls(&[send("c1", "助手", "你来测吧")]),
            calls(&[send("c2", "Tester", "测一下新功能")]),
            MockReply::text("功能写好了，等测试"),
            MockReply::text("测试通过，功能完成"),
        ]),
    );
    rig.script(
        "Tester",
        MockProvider::scripted([MockReply::text("测过了，没问题")])
            .with_chunk_delay(Duration::from_millis(20)),
    );
    rig.orchestrator
        .post_message(&rig.room, "做个新功能".into())
        .await
        .unwrap();
    rig.until("主控拿到最终结果", |r| {
        settled_bot_replies(&r.messages(&r.room), &r.master)
            .iter()
            .any(|m| m.content.starts_with("最终"))
    })
    .await;

    let handoffs = rig.handoffs();
    assert_eq!(handoffs.len(), 2, "派回主控的那次没有建成");
    let (top, child) = (&handoffs[0], &handoffs[1]);
    assert_eq!(child.parent_handoff_id.as_ref(), Some(&top.id));
    assert_eq!(child.root_id, top.id);
    assert_eq!(child.depth, 2);
    assert_eq!(child.state, HandoffState::Done);
    assert_eq!(top.state, HandoffState::Done);
    assert_eq!(top.result_summary, "测试通过，功能完成");

    // 第一次派活被拒：工具结果里写着绕成圈。
    let second = &coder.requests()[1];
    let refused = second
        .messages
        .iter()
        .rev()
        .find(|m| m.role == sa_llm::Role::Tool)
        .unwrap();
    assert!(refused.content.contains("绕成圈"), "{}", refused.content);
    rig.orchestrator.shutdown().await;
}

/// 人取消顶层委派：子委派跟着取消，正在做的 Coder 和 Tester 都停下，主控不会被叫醒。
#[tokio::test]
async fn cancelling_a_handoff_stops_the_whole_branch() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path());
    let master = rig.script(
        "助手",
        MockProvider::scripted([
            calls(&[send("s1", "Coder", "做一件很久的事")]),
            MockReply::text("派出去了"),
        ]),
    );
    rig.script(
        "Coder",
        MockProvider::scripted([
            calls(&[send("c1", "Tester", "帮我跑测试")]),
            MockReply::Hang(vec![StreamEvent::TextDelta("我在等测试……".into())]),
        ]),
    );
    rig.script(
        "Tester",
        MockProvider::scripted([MockReply::Hang(vec![StreamEvent::TextDelta(
            "跑测试中".into(),
        )])]),
    );
    rig.orchestrator
        .post_message(&rig.room, "做件大事".into())
        .await
        .unwrap();
    rig.until("Tester 开始做", |r| {
        r.handoffs().len() == 2
            && r.engine
                .list_rooms()
                .unwrap()
                .iter()
                .find(|room| room.member_bot_ids == [r.tester.id.clone()])
                .is_some_and(|room| {
                    r.messages(&room.id)
                        .iter()
                        .any(|m| m.state == MessageState::Streaming && !m.content.is_empty())
                })
    })
    .await;
    let top = rig.handoffs()[0].clone();
    assert_eq!(top.state, HandoffState::Waiting);

    let cancelled = rig.orchestrator.cancel_handoff(&top.id).await.unwrap();
    assert_eq!(cancelled.state, HandoffState::Cancelled);
    rig.until("整条分支都停下", |r| {
        let stopped = |bot: &Bot| {
            r.messages(&r.direct_room(bot))
                .iter()
                .filter(|m| m.sender != Sender::User && m.kind == MessageKind::Chat)
                .all(|m| m.state == MessageState::Cancelled)
        };
        r.handoffs()
            .iter()
            .all(|h| h.state == HandoffState::Cancelled)
            && stopped(&r.coder)
            && stopped(&r.tester)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        rig.messages(&rig.room)
            .iter()
            .all(|m| m.kind != MessageKind::Handoff),
        "人取消的不用回报主控"
    );
    assert_eq!(master.requests().len(), 2);
    rig.orchestrator.shutdown().await;
}

/// 人在 Coder 的房间里点停止：交给它的委派取消，上级（主控）不用一直等。
#[tokio::test]
async fn stopping_the_target_bot_cancels_its_handoff() {
    let dir = tempfile::tempdir().unwrap();
    let rig = start(dir.path());
    rig.script(
        "助手",
        MockProvider::scripted([
            calls(&[send("s1", "Coder", "慢慢做")]),
            MockReply::text("派出去了"),
        ]),
    );
    rig.script(
        "Coder",
        MockProvider::scripted([MockReply::Hang(vec![StreamEvent::TextDelta(
            "做着呢".into(),
        )])]),
    );
    rig.orchestrator
        .post_message(&rig.room, "派个活".into())
        .await
        .unwrap();
    rig.until("Coder 开始做", |r| {
        r.handoffs().len() == 1
            && r.messages(&r.direct_room(&r.coder))
                .iter()
                .any(|m| m.state == MessageState::Streaming && !m.content.is_empty())
    })
    .await;
    let coder_room = rig.direct_room(&rig.coder);
    assert!(rig.orchestrator.stop_bot(&coder_room, &rig.coder.id));
    rig.until("委派被取消", |r| {
        r.handoffs()[0].state == HandoffState::Cancelled
    })
    .await;
    assert!(rig.handoffs()[0].error.contains("停下"));
    rig.orchestrator.shutdown().await;
}
