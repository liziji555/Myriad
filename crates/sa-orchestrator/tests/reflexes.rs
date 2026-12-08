//! Bot 自己建反射规则：先拿最近的记录试跑，会拦下以前的调用就先不存，确认了才存。

use sa_engine::{AuditFilter, Engine};
use sa_llm::{LlmError, MockProvider, MockReply};
use sa_orchestrator::{ModelRouter, Orchestrator, ResolvedModel, Settings};
use sa_protocol::{
    AuditActor, MessageState, ModelTier, ReflexEvent, ReflexKind, ReflexLifespan, SaveReflexRequest,
};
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

const GUARD: &str = r#"{"action":"create","name":"读前先想","kind":"guard","tool":"read","mode":"enforce","message":"读文件前先想清楚要找什么"}"#;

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

fn settings(data: &std::path::Path, workspace: &std::path::Path) -> Settings {
    Settings {
        sessions_dir: data.join("sessions"),
        fence: Fence::new(workspace, &[data.to_path_buf()]).unwrap(),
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
    }
}

#[tokio::test]
async fn a_new_guard_watches_before_it_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let (data, workspace) = (dir.path().join("data"), dir.path().join("ws"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::write(workspace.join("说明.md"), "项目代号海豚").unwrap();
    let engine = Arc::new(Engine::new(Store::open(&data.join("state.db")).unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    let room = engine.list_rooms().unwrap().pop().unwrap().id;
    let watching = GUARD.replace(r#""mode":"enforce","#, "");
    let read = r#"{"path":"说明.md"}"#;
    let mock = Arc::new(MockProvider::scripted(vec![
        MockReply::tool_calls("", &[("c1", "reflex", &watching)]),
        MockReply::tool_calls("", &[("c2", "read", read)]),
        MockReply::tool_calls("", &[("c3", "read", read)]),
        MockReply::tool_calls("", &[("c4", "read", read)]),
        MockReply::tool_calls("", &[("c5", "read", read)]),
        MockReply::text("好了。"),
    ]));
    let orchestrator = Orchestrator::new(
        engine.clone(),
        Arc::new(Models(mock.clone())),
        settings(&data, &workspace),
    );
    orchestrator
        .post_message(&room, "给自己定条规矩，再读说明".into())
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
    assert!(result("c1").contains("建好了规则「读前先想」"));
    // 观察期：照常读到，只提醒本来会拦。
    for id in ["c2", "c3"] {
        let seen = result(id);
        assert!(
            seen.contains("项目代号海豚") && seen.contains("观察中，这次没拦"),
            "{seen}"
        );
    }
    let last_watch = result("c4");
    assert!(
        last_watch.contains("项目代号海豚") && last_watch.contains("观察期满"),
        "{last_watch}"
    );
    let blocked = result("c5");
    assert!(
        blocked.contains("读文件前先想清楚要找什么") && !blocked.contains("项目代号海豚"),
        "{blocked}"
    );
    let promoted = engine
        .list_audit(
            &AuditFilter {
                action: Some("reflex.promoted".into()),
                ..Default::default()
            },
            10,
        )
        .unwrap();
    assert_eq!(promoted.entries.len(), 1);
}

/// 主 Bot 和判断模型各用各的假模型：便宜档给判断模型。
struct Split {
    main: Arc<MockProvider>,
    judge: Arc<MockProvider>,
}

impl ModelRouter for Split {
    fn resolve(&self, tier: ModelTier) -> Result<ResolvedModel, String> {
        let provider = match tier {
            ModelTier::Cheap => self.judge.clone(),
            _ => self.main.clone(),
        };
        Ok(ResolvedModel {
            provider,
            model: format!("mock-{}", tier.as_str()),
            thinking: None,
            context_window: None,
        })
    }
}

#[tokio::test]
async fn the_judge_only_sees_regex_hits_and_its_failure_falls_back_to_the_regex() {
    let dir = tempfile::tempdir().unwrap();
    let (data, workspace) = (dir.path().join("data"), dir.path().join("ws"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();
    let engine = Arc::new(Engine::new(Store::open(&data.join("state.db")).unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    let room = engine.list_rooms().unwrap().pop().unwrap().id;
    engine
        .create_reflex(SaveReflexRequest {
            name: "部署前".into(),
            kind: ReflexKind::Sensor,
            bot_id: None,
            room_id: None,
            event: Some(ReflexEvent::UserMessage),
            tool: None,
            pattern: Some("部署".into()),
            judge: Some("用户是在要求现在部署吗？".into()),
            op: None,
            inputs: None,
            inhibitors: None,
            message: Some("部署前先跑测试".into()),
            lifespan: Some(ReflexLifespan::Turn),
            enabled: None,
            mode: None,
        })
        .unwrap();
    let main = Arc::new(MockProvider::scripted(
        (0..4).map(|i| MockReply::text(&format!("回复{i}"))),
    ));
    let judge = Arc::new(MockProvider::scripted(vec![
        MockReply::text("1 否"),
        MockReply::text("1 是"),
        MockReply::Fail(LlmError::Auth("没钥匙".into())),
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
    let router = Split {
        main: main.clone(),
        judge: judge.clone(),
    };
    let orchestrator = Orchestrator::new(engine.clone(), Arc::new(router), settings);
    let said = ["“部署”这个词怎么写", "部署吧", "那就部署", "你好"];
    for (i, text) in said.iter().enumerate() {
        orchestrator
            .post_message(&room, (*text).into())
            .await
            .unwrap();
        let want = format!("回复{i}");
        for _ in 0..400 {
            let page = engine.list_messages(&room, None, 100).unwrap();
            if page
                .messages
                .last()
                .is_some_and(|m| m.state == MessageState::Complete && m.content == want)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    let reminders: Vec<usize> = main
        .requests()
        .iter()
        .map(|r| {
            r.messages
                .iter()
                .filter(|m| m.content.contains("部署前先跑测试"))
                .count()
        })
        .collect();
    // 判断模型否了第一句；第二句确认；第三句它出错，按正则提醒；第四句正则没中，不问它。
    assert_eq!(reminders, [0, 1, 2, 2]);
    let asked = judge.requests();
    assert_eq!(asked.len(), 3);
    let material = &asked[0].messages.last().unwrap().content;
    assert!(material.contains("“部署”这个词怎么写"), "{material}");
    assert!(
        material.contains("1 用户是在要求现在部署吗？"),
        "{material}"
    );
}
