//! Bot 自己建反射规则：先拿最近的记录试跑，会拦下以前的调用就先不存，确认了才存。

use sa_engine::{AuditFilter, Engine};
use sa_llm::{MockProvider, MockReply};
use sa_orchestrator::{ModelRouter, Orchestrator, ResolvedModel, Settings};
use sa_protocol::{AuditActor, MessageState, ModelTier};
use sa_store::Store;
use sa_tools::Fence;
use std::sync::Arc;
use std::time::Duration;

struct Models(Arc<MockProvider>);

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

const GUARD: &str = r#"{"action":"create","name":"读前先想","kind":"guard","tool":"read","message":"读文件前先想清楚要找什么"}"#;

#[tokio::test]
async fn a_bot_builds_a_guard_only_after_seeing_what_it_would_have_blocked() {
    let dir = tempfile::tempdir().unwrap();
    let (data, workspace) = (dir.path().join("data"), dir.path().join("ws"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("说明.md"), "项目代号海豚").unwrap();
    let engine = Arc::new(Engine::new(Store::open(&data.join("state.db")).unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    let room = engine.list_rooms().unwrap().pop().unwrap().id;
    let confirmed = GUARD.replace("\"action\"", "\"confirm\":true,\"action\"");
    let mock = Arc::new(MockProvider::scripted(vec![
        MockReply::tool_calls("", &[("c1", "read", r#"{"path":"说明.md"}"#)]),
        MockReply::tool_calls("", &[("c2", "reflex", GUARD)]),
        MockReply::tool_calls("", &[("c3", "reflex", &confirmed)]),
        MockReply::tool_calls("", &[("c4", "read", r#"{"path":"说明.md"}"#)]),
        MockReply::tool_calls("", &[("c5", "reflex", r#"{"action":"list"}"#)]),
        MockReply::tool_calls(
            "",
            &[("c6", "reflex", r#"{"action":"delete","id":"读前先想"}"#)],
        ),
        MockReply::text("好了。"),
    ]));
    let settings = Settings {
        sessions_dir: data.join("sessions"),
        fence: Fence::new(&workspace, std::slice::from_ref(&data)).unwrap(),
        prompt: None,
        max_steps: 10,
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
    let orchestrator = Orchestrator::new(engine.clone(), Arc::new(Models(mock.clone())), settings);
    orchestrator
        .post_message(&room, "读一下说明，再给自己定条规矩".into())
        .await
        .unwrap();
    for _ in 0..400 {
        let page = engine.list_messages(&room, None, 100).unwrap();
        if page
            .messages
            .last()
            .is_some_and(|m| m.state == MessageState::Complete && m.content == "好了。")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let requests = mock.requests();
    let result = |id: &str| {
        requests
            .last()
            .unwrap()
            .messages
            .iter()
            .find(|m| m.tool_call_id.as_deref() == Some(id))
            .map(|m| m.content.clone())
            .unwrap_or_else(|| panic!("没有 {id} 的结果"))
    };
    // 第一次：试跑发现会拦下刚才那次读，先不存。
    let first = result("c2");
    assert!(
        first.contains("先没存") && first.contains("会拦下 1 次"),
        "{first}"
    );
    assert!(first.contains("read"), "{first}");
    // 确认后存下，接着真的拦。
    let second = result("c3");
    assert!(second.contains("建好了规则「读前先想」"), "{second}");
    let blocked = result("c4");
    assert!(blocked.contains("读文件前先想清楚要找什么"), "{blocked}");
    let listed = result("c5");
    assert!(
        listed.contains("读前先想") && listed.contains("guard"),
        "{listed}"
    );
    // 拦截规则管不住管规则的工具，删得掉。
    assert!(result("c6").contains("删掉了规则「读前先想」"));
    assert!(engine.list_reflexes().unwrap().is_empty());

    let bot = engine.list_bots().unwrap().remove(0);
    let page = engine
        .list_audit(
            &AuditFilter {
                action: Some("reflex.".into()),
                ..Default::default()
            },
            50,
        )
        .unwrap();
    assert_eq!(page.entries.len(), 2, "{:?}", page.entries);
    assert!(page
        .entries
        .iter()
        .all(|e| e.actor == AuditActor::Bot && e.actor_name == bot.name));
}
