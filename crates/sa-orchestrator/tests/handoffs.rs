//! 跨房间派活，端到端：真实的 Engine 和数据库文件，每个 Bot 一份脚本化的假模型。
//! 主控在自己的房间里，Coder 和 Reviewer 不在这个房间：派给它们的活在它们各自的房间里做。

use sa_engine::{Engine, HandoffFilter};
use sa_llm::{
    ChatRequest, EventStream, LlmError, MockProvider, MockReply, ModelCaps, Provider, StreamEvent,
};
use sa_orchestrator::{ModelRouter, Orchestrator, ResolvedModel, Settings};
use sa_protocol::{
    BotId, Handoff, HandoffState, Message, MessageKind, MessageState, ModelTier, RoomId, Sender,
};
use sa_store::Store;
use sa_tools::Fence;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// 每个 Bot 用自己的脚本，按系统提示词里的名字分。
#[derive(Default)]
struct ByBot {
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
                .map(|(_, provider)| provider.clone())
                .unwrap_or_else(|| panic!("没有给这个 Bot 写脚本：{system}"))
        };
        provider.stream(request, cancel).await
    }

    fn capabilities(&self, model: &str) -> ModelCaps {
        MockProvider::scripted(vec![]).capabilities(model)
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
    room: RoomId,
    lead: BotId,
    lead_name: String,
    coder: BotId,
    reviewer: BotId,
}

/// 启动一次。同一个目录再开一次就是重启。
fn boot(dir: &Path) -> Rig {
    let data = dir.join("data");
    let work = dir.join("work");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let engine = Arc::new(Engine::new(Store::open(&data.join("state.db")).unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    engine.recover_interrupted().unwrap();
    let lead = engine
        .list_bots()
        .unwrap()
        .into_iter()
        .find(|bot| bot.name != "Coder" && bot.name != "Reviewer")
        .unwrap();
    let room = engine.solo_room(&lead.id).unwrap();
    let bot = |name: &str, persona: &str| {
        let existing = engine
            .list_bots()
            .unwrap()
            .into_iter()
            .find(|b| b.name == name);
        existing
            .unwrap_or_else(|| engine.create_bot(name, ModelTier::Mid, persona).unwrap())
            .id
    };
    let coder = bot("Coder", "写代码");
    let reviewer = bot("Reviewer", "审查代码");
    let by_bot = Arc::new(ByBot::default());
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
        room: room.id,
        lead: lead.id,
        lead_name: lead.name,
        coder,
        reviewer,
    }
}

impl Rig {
    fn script(&self, name: &str, replies: Vec<MockReply>) -> Arc<MockProvider> {
        let provider = Arc::new(MockProvider::scripted(replies));
        let mut own = self.by_bot.own.lock().unwrap();
        own.push((name.to_string(), provider.clone()));
        provider
    }

    fn script_lead(&self, replies: Vec<MockReply>) -> Arc<MockProvider> {
        self.script(&self.lead_name.clone(), replies)
    }

    fn messages(&self, room: &RoomId) -> Vec<Message> {
        self.engine.list_messages(room, None, 100).unwrap().messages
    }

    fn handoffs(&self) -> Vec<Handoff> {
        self.engine
            .list_handoffs(&HandoffFilter {
                room_id: None,
                active_only: false,
                limit: None,
            })
            .unwrap()
    }

    /// 派给这个 Bot 的那件活。
    fn handoff_to(&self, bot: &BotId) -> Option<Handoff> {
        self.handoffs().into_iter().find(|h| &h.to_bot_id == bot)
    }

    async fn say(&self, text: &str) {
        self.orchestrator
            .post_message(&self.room, text.into())
            .await
            .unwrap();
    }

    async fn until(&self, what: &str, ready: impl Fn() -> bool) {
        for _ in 0..400 {
            if ready() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!(
            "等了 10 秒也没等到：{what}。派活：{:#?}\n主控房间：{:#?}",
            self.handoffs(),
            self.messages(&self.room)
        );
    }

    /// 主控的房间里出现了这句写完的回复。
    async fn lead_said(&self, text: &str) {
        self.until(text, || {
            self.messages(&self.room)
                .iter()
                .any(|m| m.content == text && m.state == MessageState::Complete)
        })
        .await;
    }

    async fn state_is(&self, bot: &BotId, state: HandoffState) {
        self.until(&format!("派给 {bot} 的活变成 {state:?}"), || {
            self.handoff_to(bot).is_some_and(|h| h.state == state)
        })
        .await;
    }

    /// 主控房间里的回报（派活的话里交给主控的那些）。
    fn reports(&self) -> Vec<Message> {
        self.messages(&self.room)
            .into_iter()
            .filter(|m| m.kind == MessageKind::Handoff)
            .collect()
    }
}

fn send(calls: &[(&str, &str, &str, bool)]) -> MockReply {
    let arguments: Vec<String> = calls
        .iter()
        .map(|(_, bot, message, wait)| {
            serde_json::json!({ "bot": bot, "message": message, "wait": wait }).to_string()
        })
        .collect();
    let calls: Vec<(&str, &str, &str)> = calls
        .iter()
        .zip(&arguments)
        .map(|((id, ..), arguments)| (*id, "send_to_bot", arguments.as_str()))
        .collect();
    MockReply::tool_calls("", &calls)
}

/// 模型最后一次收到的请求里，不是它自己说的那些话。
fn heard(provider: &MockProvider) -> Vec<String> {
    let requests = provider.requests();
    requests
        .last()
        .unwrap()
        .messages
        .iter()
        .filter(|m| m.role == sa_llm::Role::User)
        .map(|m| m.content.clone())
        .collect()
}

/// 主控派给不在房间里的 Coder：Coder 在自己的房间里做，做完结果送回主控的房间，主控被叫起来接着答。
#[tokio::test]
async fn a_handoff_runs_in_the_other_room_and_the_result_wakes_the_sender() {
    let dir = tempfile::tempdir().unwrap();
    let rig = boot(dir.path());
    let lead = rig.script_lead(vec![
        send(&[("c1", "Coder", "把登录页的 bug 修了", true)]),
        MockReply::text("已经派给 Coder。"),
        MockReply::text("Coder 修好了，改了 login.rs。"),
    ]);
    let coder = rig.script("Coder", vec![MockReply::text("修好了：login.rs 第 3 行。")]);
    rig.say("登录页有 bug").await;
    rig.lead_said("Coder 修好了，改了 login.rs。").await;

    let handoff = rig.handoff_to(&rig.coder).unwrap();
    assert_eq!(handoff.state, HandoffState::Done);
    assert_eq!(handoff.result_summary, "修好了：login.rs 第 3 行。");
    assert_eq!(handoff.origin_room_id, rig.room);
    assert_ne!(handoff.target_room_id, rig.room);
    assert_eq!(
        (handoff.from_bot_id.clone(), handoff.depth),
        (rig.lead.clone(), 1)
    );

    // Coder 的房间：派来的活、它的回复。
    let there = rig.messages(&handoff.target_room_id);
    assert_eq!(there.len(), 2);
    assert_eq!(there[0].kind, MessageKind::Handoff);
    assert_eq!(Some(&there[0].id), handoff.target_message_id.as_ref());
    assert_eq!(there[0].mentions, vec![rig.coder.clone()]);
    assert_eq!(
        there[1].sender,
        Sender::Bot {
            bot_id: rig.coder.clone()
        }
    );
    let coder_heard = heard(&coder);
    assert_eq!(coder_heard.len(), 1);
    assert!(
        coder_heard[0].contains("把登录页的 bug 修了"),
        "{coder_heard:?}"
    );
    assert!(coder_heard[0].contains("派来的活"), "{coder_heard:?}");
    assert!(!coder_heard[0].contains("【用户】"), "{coder_heard:?}");

    // 主控的房间：一份回报，主控只多说了一轮。
    let reports = rig.reports();
    assert_eq!(reports.len(), 1);
    assert_eq!(reports[0].mentions, vec![rig.lead.clone()]);
    assert!(reports[0].content.contains("修好了：login.rs 第 3 行。"));
    assert_eq!(lead.requests().len(), 3);
    assert!(heard(&lead).last().unwrap().contains("Coder（做完了）"));
    rig.orchestrator.shutdown().await;
}

/// 一条回复里派给两个 Bot：都有结果了才送一份回报，主控只被叫起来一次。
#[tokio::test]
async fn two_handoffs_from_one_reply_report_together_once() {
    let dir = tempfile::tempdir().unwrap();
    let rig = boot(dir.path());
    let lead = rig.script_lead(vec![
        send(&[
            ("c1", "Coder", "写实现", true),
            ("c2", "Reviewer", "写评审清单", true),
        ]),
        MockReply::text("两边都派了。"),
        MockReply::text("都齐了。"),
    ]);
    rig.script("Coder", vec![MockReply::text("实现写完了")]);
    // Reviewer 慢一点：Coder 先有结果时不能回报。
    rig.script(
        "Reviewer",
        vec![MockReply::Hang(vec![StreamEvent::TextDelta("清单".into())])],
    );
    rig.say("做个功能").await;
    rig.state_is(&rig.coder, HandoffState::Done).await;
    rig.lead_said("两边都派了。").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(rig.reports().is_empty(), "还差一个没结果，不该回报");
    assert_eq!(lead.requests().len(), 2);

    // Reviewer 那边被停下：算被取消，这一批齐了。
    let review_room = rig.handoff_to(&rig.reviewer).unwrap().target_room_id;
    assert!(rig.orchestrator.stop_bot(&review_room, &rig.reviewer));
    rig.lead_said("都齐了。").await;
    let reports = rig.reports();
    assert_eq!(reports.len(), 1);
    assert!(reports[0].content.contains("Coder（做完了）：\n实现写完了"));
    assert!(reports[0].content.contains("Reviewer（被取消了）"));
    assert_eq!(lead.requests().len(), 3);
    rig.orchestrator.shutdown().await;
}

/// 活可以再往下派：主控 → Coder → Reviewer，结果一级一级送回主控。往回派（绕圈）不让。
#[tokio::test]
async fn results_bubble_up_through_levels_and_loops_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let rig = boot(dir.path());
    rig.script_lead(vec![
        send(&[("c1", "Coder", "做功能并找人审", true)]),
        MockReply::text("派了。"),
        MockReply::text("全部完成。"),
    ]);
    let coder = rig.script(
        "Coder",
        vec![
            send(&[("c2", "Reviewer", "审一下我的改动", true)]),
            MockReply::text("等 Reviewer。"),
            MockReply::text("做完了，Reviewer 也过了。"),
        ],
    );
    let lead_name = rig.lead_name.clone();
    let reviewer = rig.script(
        "Reviewer",
        vec![
            send(&[("c3", &lead_name, "你再看看", true)]),
            MockReply::text("审过了，没问题。"),
        ],
    );
    rig.say("做个功能").await;
    rig.lead_said("全部完成。").await;

    let (first, second) = (
        rig.handoff_to(&rig.coder).unwrap(),
        rig.handoff_to(&rig.reviewer).unwrap(),
    );
    assert_eq!(rig.handoffs().len(), 2, "绕回主控的那一件不该记下来");
    assert_eq!(second.parent_handoff_id, Some(first.id.clone()));
    assert_eq!(
        (second.root_id.clone(), second.depth),
        (first.id.clone(), 2)
    );
    assert_eq!(second.result_summary, "审过了，没问题。");
    // Coder 第一轮说「等 Reviewer」时不算做完；回报到了之后那一轮才算。
    assert_eq!(first.state, HandoffState::Done);
    assert_eq!(first.result_summary, "做完了，Reviewer 也过了。");
    assert!(heard(&coder).last().unwrap().contains("Reviewer（做完了）"));
    // Reviewer 想派回给主控，被拦下，原因说给了它。
    let refused = format!("{:?}", reviewer.requests().last().unwrap());
    assert!(
        refused.contains("绕") || refused.contains("环"),
        "{refused}"
    );
    assert_eq!(rig.reports().len(), 1);
    rig.orchestrator.shutdown().await;
}

/// wait=false：对方照做，但不回报，主控不会被叫起来。
#[tokio::test]
async fn fire_and_forget_does_not_report_back() {
    let dir = tempfile::tempdir().unwrap();
    let rig = boot(dir.path());
    let lead = rig.script_lead(vec![
        send(&[("c1", "Coder", "顺手把日志清一下", false)]),
        MockReply::text("通知 Coder 了。"),
    ]);
    rig.script("Coder", vec![MockReply::text("清完了")]);
    rig.say("清日志").await;
    rig.state_is(&rig.coder, HandoffState::Done).await;
    rig.lead_said("通知 Coder 了。").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(rig.reports().is_empty());
    assert_eq!(lead.requests().len(), 2);
    rig.orchestrator.shutdown().await;
}

/// 取消一件活：下面的一起取消，在做的 Bot 停下，派活的收到「被取消了」。
#[tokio::test]
async fn cancelling_stops_the_branch_and_tells_the_sender() {
    let dir = tempfile::tempdir().unwrap();
    let rig = boot(dir.path());
    rig.script_lead(vec![
        send(&[("c1", "Coder", "做功能并找人审", true)]),
        MockReply::text("派了。"),
        MockReply::text("知道了，已取消。"),
    ]);
    rig.script(
        "Coder",
        vec![
            send(&[("c2", "Reviewer", "审一下", true)]),
            MockReply::text("等 Reviewer。"),
        ],
    );
    rig.script(
        "Reviewer",
        vec![MockReply::Hang(vec![StreamEvent::TextDelta("在看".into())])],
    );
    rig.say("做个功能").await;
    rig.state_is(&rig.coder, HandoffState::Waiting).await;
    rig.state_is(&rig.reviewer, HandoffState::Running).await;
    let review = rig.handoff_to(&rig.reviewer).unwrap();
    rig.until("Reviewer 开始说话", || {
        rig.messages(&review.target_room_id).len() == 2
    })
    .await;

    let top = rig.handoff_to(&rig.coder).unwrap();
    let cancelled = rig.orchestrator.cancel_handoff(&top.id).await.unwrap();
    assert_eq!(cancelled.len(), 2);
    rig.lead_said("知道了，已取消。").await;
    assert!(rig
        .handoffs()
        .iter()
        .all(|h| h.state == HandoffState::Cancelled));
    rig.until("Reviewer 停下", || {
        rig.messages(&review.target_room_id)[1].state == MessageState::Cancelled
    })
    .await;
    let reports = rig.reports();
    assert_eq!(reports.len(), 1);
    assert!(reports[0]
        .content
        .contains("Coder（被取消了）：\n用户取消了这件活"));
    rig.orchestrator.shutdown().await;
}

/// 对方没做成（模型出错）：记成没做成，原因送回派活的。
#[tokio::test]
async fn a_failed_turn_is_reported_as_failed() {
    let dir = tempfile::tempdir().unwrap();
    let rig = boot(dir.path());
    rig.script_lead(vec![
        send(&[("c1", "Coder", "修 bug", true)]),
        MockReply::text("派了。"),
        MockReply::text("Coder 没做成。"),
    ]);
    rig.script(
        "Coder",
        vec![MockReply::Fail(LlmError::Auth("密钥不对".into()))],
    );
    rig.say("修 bug").await;
    rig.lead_said("Coder 没做成。").await;
    let handoff = rig.handoff_to(&rig.coder).unwrap();
    assert_eq!(handoff.state, HandoffState::Failed);
    assert!(!handoff.error.is_empty());
    assert!(rig.reports()[0].content.contains("Coder（没做成）"));
    rig.orchestrator.shutdown().await;
}

/// 重启：话送到了、对方还没开始的，重启后照常做完并回报。
#[tokio::test]
async fn a_delivered_handoff_nobody_started_is_done_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let rig = boot(dir.path());
    rig.script_lead(vec![
        send(&[("c1", "Coder", "修 bug", true)]),
        MockReply::text("派了。"),
    ]);
    // Coder 的模型一直不出字，然后进程退出。
    rig.script("Coder", vec![MockReply::Hang(vec![])]);
    rig.say("修 bug").await;
    rig.lead_said("派了。").await;
    rig.state_is(&rig.coder, HandoffState::Running).await;
    let target = rig.handoff_to(&rig.coder).unwrap().target_room_id;
    rig.until("Coder 开始", || rig.messages(&target).len() == 2)
        .await;
    rig.orchestrator.shutdown().await;
    drop(rig);

    // 重启：Coder 那一轮断在半路，不重做，记成没做成，主控收到回报。
    let rig = boot(dir.path());
    rig.script_lead(vec![MockReply::text("重启打断了 Coder，要不要重派？")]);
    rig.script("Coder", vec![]);
    rig.orchestrator.resume_rooms().unwrap();
    rig.lead_said("重启打断了 Coder，要不要重派？").await;
    let handoff = rig.handoff_to(&rig.coder).unwrap();
    assert_eq!(handoff.state, HandoffState::Failed);
    assert!(handoff.error.contains("重启"), "{}", handoff.error);
    rig.orchestrator.shutdown().await;
    drop(rig);

    // 另一种：话送到了，对方的房间还没来得及动。
    let dir = tempfile::tempdir().unwrap();
    let rig = boot(dir.path());
    let room = rig.engine.solo_room(&rig.coder).unwrap();
    let handoff = rig
        .engine
        .create_handoff(sa_engine::NewHandoff {
            parent: None,
            origin_room_id: rig.room.clone(),
            target_room_id: room.id.clone(),
            from_bot_id: rig.lead.clone(),
            to_bot_id: rig.coder.clone(),
            origin_message_id: None,
            prompt: "修 bug".into(),
            mode: sa_protocol::HandoffMode::Wait,
        })
        .unwrap();
    let posted = rig
        .engine
        .post_handoff_message(&room.id, &rig.coder, "主控 派来的活", "修 bug")
        .unwrap();
    rig.engine
        .update_handoff(
            &handoff.id,
            sa_engine::HandoffPatch {
                target_message_id: Some(posted.id),
                ..Default::default()
            },
        )
        .unwrap();
    rig.script("Coder", vec![MockReply::text("修好了")]);
    rig.script_lead(vec![MockReply::text("Coder 修好了。")]);
    rig.orchestrator.resume_rooms().unwrap();
    rig.lead_said("Coder 修好了。").await;
    assert_eq!(
        rig.handoff_to(&rig.coder).unwrap().state,
        HandoffState::Done
    );
    rig.orchestrator.shutdown().await;
}

/// 对方还没看到就取消了：那句话撤掉，对方的房间醒来也不会去做。
#[tokio::test]
async fn a_handoff_cancelled_before_it_was_read_is_never_run() {
    let dir = tempfile::tempdir().unwrap();
    let rig = boot(dir.path());
    let room = rig.engine.solo_room(&rig.coder).unwrap();
    let handoff = rig
        .engine
        .create_handoff(sa_engine::NewHandoff {
            parent: None,
            origin_room_id: rig.room.clone(),
            target_room_id: room.id.clone(),
            from_bot_id: rig.lead.clone(),
            to_bot_id: rig.coder.clone(),
            origin_message_id: None,
            prompt: "修 bug".into(),
            mode: sa_protocol::HandoffMode::Wait,
        })
        .unwrap();
    let posted = rig
        .engine
        .post_handoff_message(&room.id, &rig.coder, "主控 派来的活", "修 bug")
        .unwrap();
    rig.engine
        .update_handoff(
            &handoff.id,
            sa_engine::HandoffPatch {
                target_message_id: Some(posted.id),
                ..Default::default()
            },
        )
        .unwrap();
    let coder = rig.script("Coder", vec![MockReply::text("修好了")]);
    rig.script_lead(vec![MockReply::text("取消了。")]);

    rig.orchestrator.cancel_handoff(&handoff.id).await.unwrap();
    rig.orchestrator.resume_rooms().unwrap();
    rig.lead_said("取消了。").await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(coder.requests().is_empty(), "取消了的活不该再做");
    let there = rig.messages(&room.id);
    assert_eq!(there.len(), 1);
    assert_eq!(there[0].state, MessageState::Cancelled);
    rig.orchestrator.shutdown().await;
}

/// 对方在等它自己派出去的活时被人停下：它和下级一起取消，下级不会再回来把它叫醒。
#[tokio::test]
async fn stopping_a_bot_also_cancels_what_it_passed_on() {
    let dir = tempfile::tempdir().unwrap();
    let rig = boot(dir.path());
    rig.script_lead(vec![
        send(&[("c1", "Coder", "做功能并找人审", true)]),
        MockReply::text("派了。"),
        MockReply::text("Coder 被停了。"),
    ]);
    // Coder 派完之后还在接着说，这时被人停下。
    let coder = rig.script(
        "Coder",
        vec![
            send(&[("c2", "Reviewer", "审一下", true)]),
            MockReply::Hang(vec![StreamEvent::TextDelta("我接着".into())]),
        ],
    );
    rig.script(
        "Reviewer",
        vec![MockReply::Hang(vec![StreamEvent::TextDelta("在看".into())])],
    );
    rig.say("做个功能").await;
    rig.state_is(&rig.coder, HandoffState::Waiting).await;
    rig.state_is(&rig.reviewer, HandoffState::Running).await;
    let top = rig.handoff_to(&rig.coder).unwrap();
    rig.until("Coder 说到第二步", || coder.requests().len() == 2)
        .await;

    assert!(rig.orchestrator.stop_bot(&top.target_room_id, &rig.coder));
    rig.lead_said("Coder 被停了。").await;
    assert!(rig
        .handoffs()
        .iter()
        .all(|h| h.state == HandoffState::Cancelled));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(coder.requests().len(), 2, "Coder 不该再被叫起来");
    rig.orchestrator.shutdown().await;
}
