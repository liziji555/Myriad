use axum::body::Body;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, COOKIE, LOCATION, SET_COOKIE};
use axum::http::{Request, Response, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use sa_engine::Engine;
use sa_llm::MockProvider;
use sa_orchestrator::{Orchestrator, ResolvedModel, Settings, SingleModel};
use sa_protocol::{
    ApiError, Bot, Event, EventKind, Health, Message, MessageDelta, MessagePage, MessageState,
    PermissionRule, Reflex, Room, RoomActivity, Sender, StepState, StopResponse, StreamReady,
};
use sa_server::{router, AppState};
use sa_store::Store;
use sa_tools::Fence;
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

const TOKEN: &str = "test-token";

fn app() -> (Router, Arc<Engine>) {
    app_with(|state| state)
}

fn app_with(configure: impl FnOnce(AppState) -> AppState) -> (Router, Arc<Engine>) {
    let engine = Arc::new(Engine::new(Store::open_in_memory().unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    // 目录留在磁盘上，测试进程结束后由系统清理。
    let dir = tempfile::tempdir().unwrap().keep();
    std::fs::create_dir_all(dir.join("work")).unwrap();
    std::fs::write(dir.join("work/说明.md"), "项目代号：海豚\n").unwrap();
    let models = SingleModel(ResolvedModel {
        provider: Arc::new(MockProvider::demo().with_chunk_delay(Duration::from_millis(2))),
        model: "mock".into(),
        thinking: None,
        context_window: None,
    });
    let settings = Settings {
        sessions_dir: dir.join("sessions"),
        fence: Fence::new(&dir.join("work"), &[]).unwrap(),
        prompt: None,
        max_steps: 6,
        max_parallel_bots: 3,
        max_parallel_harness: sa_orchestrator::DEFAULT_MAX_PARALLEL_HARNESS,
        allow_private_network: false,
        approval_timeout: std::time::Duration::from_secs(600),
        work_dir: dir.join("tasks"),
        github: None,
        budget: Default::default(),
        watchdog: Default::default(),
        routines: Default::default(),
    };
    let orchestrator = Arc::new(Orchestrator::new(
        engine.clone(),
        Arc::new(models),
        settings,
    ));
    let state = configure(AppState::new(engine.clone(), orchestrator, TOKEN));
    (router(state), engine)
}

fn post(path: &str, body: &str) -> Request<Body> {
    Request::post(path)
        .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn messages(app: &Router, room: &Room, query: &str) -> MessagePage {
    let response = app
        .clone()
        .oneshot(get(&format!("/api/rooms/{}/messages{query}", room.id)))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    json(response).await
}

/// 等到房间里有 `count` 条消息，并且都写完了。
async fn settled(app: &Router, room: &Room, count: usize) -> Vec<Message> {
    for _ in 0..500 {
        let page = messages(app, room, "").await;
        let writing = page
            .messages
            .iter()
            .any(|m| m.state == MessageState::Streaming);
        if page.messages.len() >= count && !writing {
            return page.messages;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("等不到 {count} 条写完的消息");
}

fn get(path: &str) -> Request<Body> {
    Request::get(path)
        .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .unwrap()
}

async fn json<T: serde::de::DeserializeOwned>(response: Response<Body>) -> T {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

/// 读取 SSE 响应体，直到攒够 `count` 条消息（以空行分隔）。
async fn read_sse(response: Response<Body>, count: usize) -> Vec<String> {
    let mut body = response.into_body();
    let mut text = String::new();
    let read = async {
        while text.matches("\n\n").count() < count {
            let frame = body.frame().await.unwrap().unwrap();
            text.push_str(std::str::from_utf8(frame.data_ref().unwrap()).unwrap());
        }
    };
    tokio::time::timeout(Duration::from_secs(5), read)
        .await
        .expect("等待 SSE 消息超时");
    text.split("\n\n")
        .filter(|m| !m.is_empty())
        .map(str::to_string)
        .collect()
}

fn sse_data<T: serde::de::DeserializeOwned>(message: &str) -> T {
    let data = message
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .unwrap();
    serde_json::from_str(data).unwrap()
}

#[tokio::test]
async fn health_needs_no_token() {
    let (app, _) = app();
    let response = app
        .oneshot(Request::get("/api/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json::<Health>(response).await.status, "ok");
}

#[tokio::test]
async fn api_rejects_missing_or_wrong_token() {
    let (app, _) = app();
    for request in [
        Request::get("/api/rooms").body(Body::empty()).unwrap(),
        Request::get("/api/rooms")
            .header(AUTHORIZATION, "Bearer wrong")
            .body(Body::empty())
            .unwrap(),
        Request::get("/api/events").body(Body::empty()).unwrap(),
        Request::get("/api/nope").body(Body::empty()).unwrap(),
    ] {
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(json::<ApiError>(response).await.code, "unauthorized");
    }
}

#[tokio::test]
async fn auth_link_sets_cookie_that_the_api_accepts() {
    let (app, _) = app();
    let response = app
        .clone()
        .oneshot(
            Request::get(format!("/auth?token={TOKEN}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(response.headers()[LOCATION], "/");
    let set_cookie = response.headers()[SET_COOKIE].to_str().unwrap();
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Strict"));
    let cookie = set_cookie.split(';').next().unwrap().to_string();

    let response = app
        .clone()
        .oneshot(
            Request::get("/api/bots")
                .header(COOKIE, cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json::<Vec<Bot>>(response).await.len(), 1);

    let response = app
        .oneshot(
            Request::get("/auth?token=wrong")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(response.headers().get(SET_COOKIE).is_none());
}

#[tokio::test]
async fn create_room_then_list() {
    let (app, engine) = app();
    let bot1 = engine.list_bots().unwrap()[0].id.clone();
    let bot2 = engine
        .create_bot("助手二号", sa_protocol::ModelTier::Mid, "")
        .unwrap()
        .id;

    // 0 个成员直接拒绝，不再自动塞 Bot；1 个成员是和它的单聊，可以建。
    let resp = app
        .clone()
        .oneshot(post("/api/rooms", r#"{"name":"零成员"}"#))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let direct = format!(r#"{{"name":"单聊","member_bot_ids":["{}"]}}"#, bot1);
    let resp = app
        .clone()
        .oneshot(post("/api/rooms", &direct))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);

    let body = format!(
        r#"{{"name":"个人助理","member_bot_ids":["{}","{}"]}}"#,
        bot1, bot2
    );
    let response = app
        .clone()
        .oneshot(
            Request::post("/api/rooms")
                .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let created: Room = json(response).await;
    assert_eq!(created.name, "个人助理");
    assert_eq!(created.member_bot_ids, vec![bot1, bot2]);

    let rooms: Vec<Room> = json(app.oneshot(get("/api/rooms")).await.unwrap()).await;
    assert_eq!(rooms.len(), 3);
    assert!(rooms.contains(&created));
}

#[tokio::test]
async fn create_room_with_blank_name_is_a_400() {
    let (app, _) = app();
    let response = app
        .oneshot(
            Request::post("/api/rooms")
                .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"name":"  "}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json::<ApiError>(response).await.code, "invalid");
}

#[tokio::test]
async fn malformed_requests_get_a_structured_400() {
    let (app, _) = app();
    let response = app
        .clone()
        .oneshot(
            Request::post("/api/rooms")
                .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"name":3}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json::<ApiError>(response).await.code, "bad_request");

    let response = app.oneshot(get("/api/events?cursor=abc")).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json::<ApiError>(response).await.code, "bad_request");
}

#[tokio::test]
async fn unknown_api_path_is_a_json_404() {
    let (app, _) = app();
    let response = app.oneshot(get("/api/nope")).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(json::<ApiError>(response).await.code, "not_found");
}

#[tokio::test]
async fn events_replay_from_cursor() {
    let (app, engine) = app();
    let room = engine.create_room("回放").unwrap();

    let response = app.oneshot(get("/api/events?cursor=0")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[CONTENT_TYPE], "text/event-stream");

    let messages = read_sse(response, 4).await;
    assert!(messages[0].contains("event: ready"));
    assert_eq!(sse_data::<StreamReady>(&messages[0]).cursor, 0);
    let events: Vec<Event> = messages[1..].iter().map(|m| sse_data(m)).collect();
    assert_eq!(events.iter().map(|e| e.seq).collect::<Vec<_>>(), [1, 2, 3]);
    assert!(messages[3].contains("id: 3"));
    assert_eq!(events[2].kind, EventKind::RoomCreated);
    assert_eq!(events[2].room_id.as_ref(), Some(&room.id));
}

#[tokio::test]
async fn events_without_cursor_start_at_head_and_stream_live() {
    let (app, engine) = app();
    let head = engine.event_head();

    let response = app.oneshot(get("/api/events")).await.unwrap();
    let writer = engine.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        writer.create_room("直播").unwrap();
    });

    let messages = read_sse(response, 2).await;
    assert_eq!(sse_data::<StreamReady>(&messages[0]).cursor, head);
    let event: Event = sse_data(&messages[1]);
    assert_eq!(event.seq, head + 1);
    assert_eq!(event.kind, EventKind::RoomCreated);
}

#[tokio::test]
async fn events_resume_from_last_event_id_header() {
    let (app, engine) = app();
    engine.create_room("续传").unwrap();

    let request = Request::get("/api/events")
        .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header("Last-Event-ID", "2")
        .body(Body::empty())
        .unwrap();
    let messages = read_sse(app.oneshot(request).await.unwrap(), 2).await;
    assert_eq!(sse_data::<StreamReady>(&messages[0]).cursor, 2);
    assert_eq!(sse_data::<Event>(&messages[1]).seq, 3);
}

#[tokio::test]
async fn events_cursor_beyond_head_is_clamped() {
    let (app, engine) = app();
    let head = engine.event_head();
    let response = app.oneshot(get("/api/events?cursor=9999")).await.unwrap();
    let messages = read_sse(response, 1).await;
    assert_eq!(sse_data::<StreamReady>(&messages[0]).cursor, head);
}

#[tokio::test]
async fn missing_build_asset_is_a_404_not_the_index_page() {
    let (app, _) = app();
    let response = app.oneshot(get("/assets/missing.js")).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn post_message_streams_a_reply_over_sse() {
    let (app, engine) = app();
    let room = engine.list_rooms().unwrap().pop().unwrap();
    let stream = app.clone().oneshot(get("/api/events")).await.unwrap();

    let response = app
        .clone()
        .oneshot(post(
            &format!("/api/rooms/{}/messages", room.id),
            r#"{"content":"你好"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let sent: Message = json(response).await;
    assert_eq!(sent.sender, Sender::User);
    assert_eq!(sent.content, "你好");

    let all = settled(&app, &room, 2).await;
    let reply = &all[1];
    assert!(matches!(reply.sender, Sender::Bot { .. }));
    assert_eq!(reply.state, MessageState::Complete);
    assert!(!reply.content.is_empty());

    // 事件流里：ready、用户消息、Bot 消息创建、「它在说话」、定稿、「没人说话了」，外加每段文字一个片段。
    // 落库的事件之间保持顺序；片段和事件之间不保证先后，靠版本号对齐。
    let deltas = reply.rev as usize - 1;
    let frames = read_sse(stream, 6 + deltas).await;
    assert!(frames[0].contains("event: ready"));
    let (pieces, events): (Vec<_>, Vec<_>) = frames[1..]
        .iter()
        .partition(|frame| frame.contains("event: delta"));

    let events: Vec<Event> = events.iter().map(|f| sse_data(f)).collect();
    let kinds: Vec<_> = events.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [
            EventKind::MessageCreated,
            EventKind::MessageCreated,
            EventKind::RoomActivity,
            EventKind::MessageUpdated,
            EventKind::RoomActivity
        ]
    );
    let (activity, events): (Vec<_>, Vec<_>) = events
        .into_iter()
        .partition(|e| e.kind == EventKind::RoomActivity);
    let activity: Vec<RoomActivity> = activity
        .into_iter()
        .map(|e| serde_json::from_value(e.payload).unwrap())
        .collect();
    assert_eq!(activity[0].speaking, room.host_bot_id);
    assert_eq!(activity[1].speaking, None);
    assert!(activity[1].queued.is_empty());
    assert_eq!(activity[1].handled_seq, sent.seq);
    let payloads: Vec<Message> = events
        .into_iter()
        .map(|e| serde_json::from_value(e.payload).unwrap())
        .collect();
    assert_eq!(payloads[0].id, sent.id);
    assert_eq!(payloads[1].id, reply.id);
    assert_eq!(payloads[1].state, MessageState::Streaming);
    assert_eq!(payloads[2], *reply);

    let mut text = String::new();
    for (index, frame) in pieces.iter().enumerate() {
        // 片段不带 id：断线重连的起点只看落库的事件。
        assert!(
            !frame.lines().any(|line| line.starts_with("id:")),
            "{frame}"
        );
        let delta: MessageDelta = sse_data(frame);
        assert_eq!(delta.message_id, reply.id);
        assert_eq!(delta.rev, index as i64 + 1);
        text.push_str(&delta.text);
    }
    assert_eq!(text, reply.content);
}

#[tokio::test]
async fn reply_can_read_a_workspace_file_and_pages_are_cut_by_seq() {
    let (app, engine) = app();
    let room = engine.list_rooms().unwrap().pop().unwrap();
    let path = format!("/api/rooms/{}/messages", room.id);
    let response = app
        .clone()
        .oneshot(post(&path, r#"{"content":"读一下 `说明.md`"}"#))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let all = settled(&app, &room, 2).await;
    let reply = &all[1];
    assert_eq!(reply.state, MessageState::Complete, "{reply:?}");
    assert_eq!(reply.steps.len(), 1);
    assert_eq!(reply.steps[0].tool, "read");
    assert_eq!(reply.steps[0].state, StepState::Ok);
    assert!(
        reply.content.contains("项目代号：海豚"),
        "{}",
        reply.content
    );

    let newest = messages(&app, &room, "?limit=1").await;
    assert!(newest.has_more);
    assert_eq!(newest.messages[0].id, reply.id);
    let older = messages(&app, &room, &format!("?limit=1&before={}", reply.seq)).await;
    assert!(!older.has_more);
    assert_eq!(older.messages[0].id, all[0].id);
}

#[tokio::test]
async fn message_endpoints_validate_input() {
    let (app, engine) = app();
    let room = engine.list_rooms().unwrap().pop().unwrap();
    let path = format!("/api/rooms/{}/messages", room.id);
    let missing = "/api/rooms/room_00000000-0000-7000-8000-000000000000";

    for (request, status, code) in [
        (
            post(&path, r#"{"content":"  "}"#),
            StatusCode::BAD_REQUEST,
            "invalid",
        ),
        (post(&path, "{"), StatusCode::BAD_REQUEST, "bad_request"),
        (post(&path, "{}"), StatusCode::BAD_REQUEST, "bad_request"),
        (
            get(&format!("{path}?limit=abc")),
            StatusCode::BAD_REQUEST,
            "bad_request",
        ),
        (
            post(&format!("{missing}/messages"), r#"{"content":"在吗"}"#),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            get(&format!("{missing}/messages")),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            post(&format!("{missing}/stop"), ""),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            post(&format!("{missing}/bots/bot_nobody/stop"), ""),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            Request::post(&path)
                .header(CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"content":"没带令牌"}"#))
                .unwrap(),
            StatusCode::UNAUTHORIZED,
            "unauthorized",
        ),
    ] {
        let uri = request.uri().clone();
        let response = app.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), status, "{uri}");
        assert_eq!(json::<ApiError>(response).await.code, code, "{uri}");
    }
    assert!(messages(&app, &room, "").await.messages.is_empty());

    // 没有东西在写时，停止是空操作。
    let response = app
        .clone()
        .oneshot(post(&format!("/api/rooms/{}/stop", room.id), ""))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!json::<StopResponse>(response).await.stopped);
    // 单独停一个不在说话的 Bot 也是空操作。
    let response = app
        .clone()
        .oneshot(post(
            &format!("/api/rooms/{}/bots/bot_nobody/stop", room.id),
            "",
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!json::<StopResponse>(response).await.stopped);
}

#[tokio::test]
async fn slow_stream_readers_are_told_to_resync() {
    let (app, engine) = app();
    let room = engine.list_rooms().unwrap().pop().unwrap();
    let bot = engine.list_bots().unwrap().pop().unwrap();
    let stream = app.clone().oneshot(get("/api/events")).await.unwrap();

    // 没人读的时候塞进远超缓冲区的片段。
    let draft = engine.begin_bot_message(&room.id, &bot.id, 0).unwrap();
    for _ in 0..5000 {
        engine.append_delta(&draft.id, "字");
    }
    let frames = read_sse(stream, 3).await;
    assert!(frames[0].contains("event: ready"));
    assert_eq!(
        sse_data::<Event>(&frames[1]).kind,
        EventKind::MessageCreated
    );
    assert!(frames[2].contains("event: resync"), "{}", frames[2]);

    // 重新拉取能拿到完整内容。
    let page = messages(&app, &room, "").await;
    assert_eq!(page.messages[0].content.chars().count(), 5000);
    assert_eq!(page.messages[0].rev, 5000);
}

fn delete(path: &str) -> Request<Body> {
    Request::delete(path)
        .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .unwrap()
}

/// 等到最后一条消息里有一步在等批准，返回审批卡的 id。
async fn waiting_approval(app: &Router, room: &Room) -> String {
    for _ in 0..500 {
        let page = messages(app, room, "").await;
        let waiting = page.messages.last().and_then(|m| {
            m.steps
                .iter()
                .find(|s| s.state == StepState::Waiting)
                .and_then(|s| s.approval.clone())
        });
        if let Some(approval) = waiting {
            return approval.id.to_string();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("等不到审批卡");
}

/// 命令先出审批卡；「总是允许」之后同样的命令直接跑；许可可以查、可以撤销。
#[tokio::test]
async fn approval_card_is_decided_over_http_and_rules_can_be_revoked() {
    let (app, engine) = app();
    let room = engine.list_rooms().unwrap().pop().unwrap();
    let path = format!("/api/rooms/{}/messages", room.id);
    let rules_path = format!("/api/rooms/{}/rules", room.id);
    let say = |text: &str| post(&path, &serde_json::json!({ "content": text }).to_string());
    let status = |request: Request<Body>| {
        let app = app.clone();
        async move { app.oneshot(request).await.unwrap().status() }
    };

    assert_eq!(status(say("运行 `echo ok`")).await, StatusCode::CREATED);
    let id = waiting_approval(&app, &room).await;
    let decide = format!("/api/approvals/{id}/decide");
    // 答复的格式不对：400，卡片还在等。
    let response = app
        .clone()
        .oneshot(post(&decide, r#"{"decision":"maybe"}"#))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    // 没带令牌：401。
    let anonymous = Request::post(&decide)
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(r#"{"decision":"once"}"#))
        .unwrap();
    assert_eq!(status(anonymous).await, StatusCode::UNAUTHORIZED);

    assert_eq!(
        status(post(&decide, r#"{"decision":"always"}"#)).await,
        StatusCode::NO_CONTENT
    );
    // 同一张卡再答一次：409。
    let again = app
        .clone()
        .oneshot(post(&decide, r#"{"decision":"deny"}"#))
        .await
        .unwrap();
    assert_eq!(again.status(), StatusCode::CONFLICT);
    assert_eq!(json::<ApiError>(again).await.code, "approval_closed");
    assert_eq!(
        status(post(
            "/api/approvals/apr_none/decide",
            r#"{"decision":"once"}"#
        ))
        .await,
        StatusCode::CONFLICT
    );

    let all = settled(&app, &room, 2).await;
    assert_eq!(all[1].state, MessageState::Complete, "{:?}", all[1]);
    assert_eq!(all[1].steps[0].state, StepState::Ok);
    assert!(all[1].content.contains("退出码 0"), "{}", all[1].content);

    // 许可记下来了，同样的命令不再问。
    let rules: Vec<PermissionRule> =
        json(app.clone().oneshot(get(&rules_path)).await.unwrap()).await;
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].tool, "shell");
    assert!(
        rules[0].pattern.ends_with("\necho ok"),
        "{}",
        rules[0].pattern
    );
    assert_eq!(status(say("运行 `echo ok`")).await, StatusCode::CREATED);
    let all = settled(&app, &room, 4).await;
    assert_eq!(all[3].steps[0].state, StepState::Ok);
    assert_eq!(all[3].steps[0].approval, None);

    // 撤销之后又要问了。
    let rule_path = format!("/api/rules/{}", rules[0].id);
    assert_eq!(status(delete(&rule_path)).await, StatusCode::NO_CONTENT);
    assert_eq!(status(delete(&rule_path)).await, StatusCode::NOT_FOUND);
    let rules: Vec<PermissionRule> =
        json(app.clone().oneshot(get(&rules_path)).await.unwrap()).await;
    assert!(rules.is_empty());
    assert_eq!(status(say("运行 `echo ok`")).await, StatusCode::CREATED);
    let id = waiting_approval(&app, &room).await;
    assert_eq!(
        status(post(
            &format!("/api/approvals/{id}/decide"),
            r#"{"decision":"deny"}"#
        ))
        .await,
        StatusCode::NO_CONTENT
    );
    let all = settled(&app, &room, 6).await;
    assert_eq!(all[5].steps[0].state, StepState::Denied);

    assert_eq!(
        status(get("/api/rooms/room_none/rules")).await,
        StatusCode::NOT_FOUND
    );
}

fn send(method: &str, path: &str, body: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

/// Bot 的增删改、房间成员和入口 Bot 都走接口；点名另一个 Bot 时由它来回复。
#[tokio::test]
async fn bots_and_room_members_are_managed_over_http() {
    let (app, engine) = app();
    let room = engine.list_rooms().unwrap().pop().unwrap();
    let call = |request: Request<Body>| {
        let app = app.clone();
        async move { app.oneshot(request).await.unwrap() }
    };

    let response = call(post("/api/bots", r#"{"name":"Coder","persona":"写代码"}"#)).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let coder: Bot = json(response).await;
    assert_eq!(
        (coder.name.as_str(), coder.persona.as_str()),
        ("Coder", "写代码")
    );
    assert_eq!(coder.tier, sa_protocol::ModelTier::Mid);
    // 重名、名字里有空格：400，说明原因。
    for body in [
        r#"{"name":"coder"}"#,
        r#"{"name":"a b"}"#,
        r#"{"tier":"mid"}"#,
    ] {
        let response = call(post("/api/bots", body)).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{body}");
    }

    let bot_path = format!("/api/bots/{}", coder.id);
    let response = call(send(
        "PATCH",
        &bot_path,
        r#"{"tier":"strong","enabled":false}"#,
    ))
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let updated: Bot = json(response).await;
    assert_eq!(
        (updated.tier, updated.enabled),
        (sa_protocol::ModelTier::Strong, false)
    );
    assert_eq!(updated.persona, "写代码", "没给的字段不变");
    let response = call(send("PATCH", &bot_path, r#"{"enabled":true}"#)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let missing = call(send("PATCH", "/api/bots/bot_none", "{}")).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);

    // 拉进房间、设成入口、改房间名。
    let member_path = format!("/api/rooms/{}/members/{}", room.id, coder.id);
    let room_path = format!("/api/rooms/{}", room.id);
    let not_member = format!(r#"{{"host_bot_id":"{}"}}"#, coder.id);
    let response = call(send("PATCH", &room_path, &not_member)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let joined: Room = json(call(send("PUT", &member_path, "")).await).await;
    assert_eq!(joined.member_bot_ids.len(), 2);
    let body = format!(r#"{{"name":"新名字","host_bot_id":"{}"}}"#, coder.id);
    let changed: Room = json(call(send("PATCH", &room_path, &body)).await).await;
    assert_eq!(changed.name, "新名字");
    assert_eq!(changed.host_bot_id, Some(coder.id.clone()));

    // 点名原来的 Bot：由它回复，不是入口。
    let original = room.host_bot_id.clone().unwrap();
    let messages_path = format!("/api/rooms/{}/messages", room.id);
    let response = call(post(&messages_path, r#"{"content":"@助手 你好"}"#)).await;
    let sent: Message = json(response).await;
    assert_eq!(sent.mentions, std::slice::from_ref(&original));
    let all = settled(&app, &room, 2).await;
    assert_eq!(all[1].sender, Sender::Bot { bot_id: original });

    // 仅剩 2 个成员时不能再请出（硬性要求 2–6）。
    assert_eq!(
        call(delete(&member_path)).await.status(),
        StatusCode::BAD_REQUEST
    );

    // 拉进第 3 个 Bot 后，再请出 Coder 成功并保持 2 个成员。
    let third: Bot =
        json(call(post("/api/bots", r#"{"name":"Reviewer","persona":"复核"}"#)).await).await;
    let third_member_path = format!("/api/rooms/{}/members/{}", room.id, third.id);
    let joined3: Room = json(call(send("PUT", &third_member_path, "")).await).await;
    assert_eq!(joined3.member_bot_ids.len(), 3);

    let left: Room = json(call(delete(&member_path)).await).await;
    assert_eq!(left.member_bot_ids.len(), 2);
    assert_eq!(left.host_bot_id, left.member_bot_ids.first().cloned());
    assert_eq!(
        call(delete(&member_path)).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(delete(&bot_path)).await.status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        call(delete(&bot_path)).await.status(),
        StatusCode::NOT_FOUND
    );
    let bots: Vec<Bot> = json(call(get("/api/bots")).await).await;
    assert_eq!(bots.len(), 2);
}

#[tokio::test]
async fn delete_room_cascades_preserves_events_audit_usage_and_emits_room_deleted() {
    let (app, engine) = app();
    let bot1 = engine.list_bots().unwrap()[0].id.clone();
    let bot2 = engine
        .create_bot("二号", sa_protocol::ModelTier::Mid, "")
        .unwrap()
        .id;

    // 新建 2 成员房间并写入消息与用量记录
    let create_body = format!(
        r#"{{"name":"待删房间","member_bot_ids":["{}","{}"]}}"#,
        bot1, bot2
    );
    let created: Room = json(
        app.clone()
            .oneshot(post("/api/rooms", &create_body))
            .await
            .unwrap(),
    )
    .await;
    let _msg = engine
        .post_user_message(&created.id, "删除前的消息")
        .unwrap();
    engine
        .record_usage(sa_engine::UsageRecord {
            room_id: created.id.clone(),
            bot_id: Some(bot1.clone()),
            session_id: None,
            model: "mock-model".into(),
            in_tokens: 10,
            out_tokens: 5,
            cached_tokens: 0,
            cost_micros: 100,
        })
        .unwrap();

    let head_before = engine.event_head();

    // DELETE /api/rooms/{room_id} 返回 204
    let resp = app
        .clone()
        .oneshot(delete(&format!("/api/rooms/{}", created.id)))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);

    // 房间已消失，再次删除返回 404
    assert!(engine.get_room(&created.id).is_err());
    let again = app
        .clone()
        .oneshot(delete(&format!("/api/rooms/{}", created.id)))
        .await
        .unwrap();
    assert_eq!(again.status(), StatusCode::NOT_FOUND);

    // 落库 events 中包含 room.deleted，payload 为 {"id": room_id}
    let new_events = engine.events_after(head_before, 20).unwrap();
    let deleted_ev = new_events
        .iter()
        .find(|ev| ev.kind == sa_protocol::EventKind::RoomDeleted)
        .expect("应落库 room.deleted 事件");
    assert_eq!(deleted_ev.room_id.as_ref(), Some(&created.id));
    assert_eq!(deleted_ev.payload, serde_json::json!({ "id": created.id }));

    // audit 与 usage 均保留
    let audit = engine
        .list_audit(
            &sa_engine::AuditFilter {
                room_id: Some(created.id.clone()),
                ..Default::default()
            },
            20,
        )
        .unwrap();
    assert!(
        audit.entries.iter().any(|e| e.action == "room.deleted"),
        "审计日志应保留 room.deleted 记录"
    );
    let usage: sa_protocol::UsageSummary =
        json(app.clone().oneshot(get("/api/usage")).await.unwrap()).await;
    assert_eq!(usage.today.input_tokens, 10, "用量记录应保留");
    assert_eq!(usage.today.output_tokens, 5, "用量记录应保留");
}

/// 等任务走到某个状态。
#[cfg(feature = "team-orchestration")]
async fn task_in(
    app: &Router,
    id: &sa_protocol::TaskId,
    state: sa_protocol::TaskState,
) -> sa_protocol::TaskDetail {
    for _ in 0..1000 {
        let response = app
            .clone()
            .oneshot(get(&format!("/api/tasks/{id}")))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let detail: sa_protocol::TaskDetail = json(response).await;
        let running = detail
            .runs
            .iter()
            .any(|run| run.state == sa_protocol::RunState::Running);
        if detail.task.state == state && !running {
            return detail;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("任务没有变成 {state:?}");
}

#[cfg(feature = "team-orchestration")]
#[tokio::test]
async fn a_task_runs_is_rejected_then_accepted_over_http() {
    use sa_protocol::{EventKind, Task, TaskState};
    let (app, engine) = app();
    let room = engine.list_rooms().unwrap().remove(0);
    let bot = room.host_bot_id.clone().unwrap();
    let tasks_path = format!("/api/rooms/{}/tasks", room.id);

    // 没写做什么：400。没有负责人：草稿，不会开工。
    let response = app
        .clone()
        .oneshot(post(&tasks_path, r#"{"title":"空的","scope":" "}"#))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = app
        .clone()
        .oneshot(post(
            &tasks_path,
            r#"{"title":"先放着","scope":"以后再说"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let draft: Task = json(response).await;
    assert_eq!(draft.state, TaskState::Draft);

    let body = serde_json::json!({
        "title": "写笔记",
        "scope": "写入 `笔记.md`：第一版",
        "owner_bot_id": bot,
    });
    let response = app
        .clone()
        .oneshot(post(&tasks_path, &body.to_string()))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let task: Task = json(response).await;
    assert_eq!(task.state, TaskState::Open);

    let detail = task_in(&app, &task.id, TaskState::Review).await;
    assert_eq!(detail.runs.len(), 1);
    assert_eq!(detail.task.artifacts[0].reference, "笔记.md");

    // 等验收的任务：不能「继续」，打回要写意见，可以不带请求体的不带。
    let action = |name: &str| format!("/api/tasks/{}/{name}", task.id);
    let response = app
        .clone()
        .oneshot(post(&action("resume"), ""))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = app
        .clone()
        .oneshot(post(&action("reject"), ""))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = app
        .clone()
        .oneshot(post(&action("reject"), "{oops"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = app
        .clone()
        .oneshot(post(
            &action("reject"),
            r#"{"note":"写入 `笔记.md`：第二版"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let detail = task_in(&app, &task.id, TaskState::Review).await;
    assert_eq!(detail.runs.len(), 2);

    // 没有运行在进行时点停止：成功，但什么都没停。
    let response = app
        .clone()
        .oneshot(post(&action("stop"), ""))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let stopped: sa_protocol::StopResponse = json(response).await;
    assert!(!stopped.stopped);

    let response = app
        .clone()
        .oneshot(post(&action("accept"), ""))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let done: Task = json(response).await;
    assert_eq!(done.state, TaskState::Done);
    // 验收过的不能再验收、也不能取消。
    let response = app
        .clone()
        .oneshot(post(&action("accept"), ""))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let response = app
        .clone()
        .oneshot(post(&action("cancel"), ""))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    // 草稿可以取消；列表里两个任务都在。
    let response = app
        .clone()
        .oneshot(post(
            &format!("/api/tasks/{}/cancel", draft.id),
            r#"{"note":"不做了"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let listed: Vec<Task> = json(app.clone().oneshot(get(&tasks_path)).await.unwrap()).await;
    let states: Vec<_> = listed.iter().map(|t| t.state).collect();
    assert_eq!(states, [TaskState::Cancelled, TaskState::Done]);
    let response = app
        .clone()
        .oneshot(get("/api/tasks/task_nope"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    // 任务和运行的变化都走事件流。
    let kinds: Vec<_> = engine
        .events_after(0, 10_000)
        .unwrap()
        .into_iter()
        .map(|e| e.kind)
        .collect();
    for kind in [
        EventKind::TaskCreated,
        EventKind::TaskUpdated,
        EventKind::RunUpdated,
    ] {
        assert!(kinds.contains(&kind), "{kind:?}");
    }
}

#[tokio::test]
async fn a_team_is_exported_and_imported_over_the_api() {
    let (app, engine) = app();
    let room = engine.list_rooms().unwrap().remove(0);
    let coder = engine
        .create_bot("Coder", sa_protocol::ModelTier::Strong, "写代码")
        .unwrap();
    engine.add_room_member(&room.id, &coder.id).unwrap();
    engine.update_room(&room.id, None, Some(&coder.id)).unwrap();
    let import = |text: &str| {
        let body = serde_json::json!({ "text": text }).to_string();
        app.clone().oneshot(post("/api/templates/import", &body))
    };

    let path = format!("/api/templates/rooms/{}", room.id);
    let file: sa_protocol::TemplateFile =
        json(app.clone().oneshot(get(&path)).await.unwrap()).await;
    assert!(file.name.starts_with("superagent-") && file.name.ends_with(".toml"));
    let team = sa_engine::parse_template(&file.text).unwrap();
    assert_eq!(team.bots.len(), 2);
    assert_eq!(team.room.clone().unwrap().host.as_deref(), Some("Coder"));
    let everyone: sa_protocol::TemplateFile = json(
        app.clone()
            .oneshot(get("/api/templates/bots"))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(everyone.name, "superagent-bots.toml");
    let everyone = sa_engine::parse_template(&everyone.text).unwrap();
    assert_eq!((everyone.bots.len(), everyone.room), (2, None));

    // 导回同一个地方：Bot 都在，只多一个房间。
    let response = import(&file.text).await.unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let report: sa_protocol::ImportReport = json(response).await;
    assert!(report.created.is_empty());
    assert_eq!(report.skipped.len(), 2);
    let made = report.room.unwrap();
    assert_eq!(made.host_bot_id.as_ref(), Some(&coder.id));
    assert_eq!(engine.list_rooms().unwrap().len(), 2);

    // 已有的同名 Bot 默认不动；明说了才照模板改。
    let stronger =
        "version = 1\n[[bots]]\nname = \"Coder\"\ntier = \"cheap\"\npersona = \"改过的\"\n";
    let report: sa_protocol::ImportReport = json(import(stronger).await.unwrap()).await;
    assert!(report.updated.is_empty());
    assert_eq!(engine.get_bot(&coder.id).unwrap().persona, "写代码");
    let body = serde_json::json!({ "text": stronger, "update_existing": true }).to_string();
    let response = app
        .clone()
        .oneshot(post("/api/templates/import", &body))
        .await
        .unwrap();
    let report: sa_protocol::ImportReport = json(response).await;
    assert_eq!(report.updated.len(), 1);
    assert!(report.skipped.is_empty());
    let changed = engine.get_bot(&coder.id).unwrap();
    assert_eq!(changed.persona, "改过的");
    assert_eq!(changed.tier, sa_protocol::ModelTier::Cheap);

    // 加一个新的 Bot 再导：只建这一个。
    let more = "version = 1\n[[bots]]\nname = \"Tester\"\ntier = \"cheap\"\n";
    let report: sa_protocol::ImportReport = json(import(more).await.unwrap()).await;
    assert_eq!(report.created.len(), 1);
    assert!(report.created[0].enabled && report.created[0].persona.is_empty());

    // 版本不对、读不懂、成员对不上：都是 400，什么都不建。
    for bad in [
        "version = 2\n",
        "这不是模板",
        "version = 1\n[room]\nname = \"x\"\nmembers = [\"没有这个\"]\n",
    ] {
        let response = import(bad).await.unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{bad}");
    }
    let response = app
        .clone()
        .oneshot(post("/api/templates/import", "{}"))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(engine.list_bots().unwrap().len(), 3);
    assert_eq!(engine.list_rooms().unwrap().len(), 2);
    let missing = format!("/api/templates/rooms/{}", sa_protocol::RoomId::new());
    let response = app.clone().oneshot(get(&missing)).await.unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let response = app
        .oneshot(
            Request::get("/api/templates/bots")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_audit_log_is_served_filtered_and_paged() {
    let (app, engine) = app();
    let room = engine.list_rooms().unwrap().remove(0);
    let created = app
        .clone()
        .oneshot(post("/api/bots", r#"{"name":"Coder","persona":"写代码"}"#))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let other = engine.create_room("另一个").unwrap();
    engine.link_repo(&room.id, "acme/web").unwrap();

    let all: sa_protocol::AuditPage =
        json(app.clone().oneshot(get("/api/audit")).await.unwrap()).await;
    let actions: Vec<&str> = all.entries.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(actions, ["link.created", "room.created", "bot.created"]);
    assert!(!all.has_more);

    let in_room = format!("/api/audit?room={}", room.id);
    let page: sa_protocol::AuditPage =
        json(app.clone().oneshot(get(&in_room)).await.unwrap()).await;
    assert_eq!(page.entries.len(), 1);
    assert_eq!(
        page.entries[0].summary,
        "把 GitHub 仓库 acme/web 连到了房间"
    );
    let elsewhere = format!("/api/audit?room={}&action=link.", other.id);
    let page: sa_protocol::AuditPage =
        json(app.clone().oneshot(get(&elsewhere)).await.unwrap()).await;
    assert!(page.entries.is_empty());

    // 翻页：一次一条，接着上一页最后一条往前。
    let first: sa_protocol::AuditPage = json(
        app.clone()
            .oneshot(get("/api/audit?limit=1"))
            .await
            .unwrap(),
    )
    .await;
    assert!(first.has_more);
    let next = format!(
        "/api/audit?limit=1&before={}&action=bot.",
        first.entries[0].id
    );
    let second: sa_protocol::AuditPage = json(app.clone().oneshot(get(&next)).await.unwrap()).await;
    assert_eq!(second.entries[0].action, "bot.created");
    assert!(!second.has_more);

    let bad = app
        .clone()
        .oneshot(get("/api/audit?limit=abc"))
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    // 没带令牌的看不了。
    let anonymous = Request::get("/api/audit").body(Body::empty()).unwrap();
    let refused = app.clone().oneshot(anonymous).await.unwrap();
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn usage_and_notices_are_served_and_a_notice_can_be_dismissed() {
    let (app, engine) = app();
    let response = app.clone().oneshot(get("/api/usage")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let usage: sa_protocol::UsageSummary = json(response).await;
    assert_eq!(usage.today.calls, 0);
    assert_eq!(usage.days.len(), 7);

    let notice = engine
        .notify(
            "test:1",
            sa_engine::NewNotice {
                kind: sa_protocol::NoticeKind::Budget,
                level: sa_protocol::NoticeLevel::Warning,
                room_id: None,
                task_id: None,
                text: "今天的花费到上限了".into(),
            },
        )
        .unwrap()
        .unwrap();
    // 同一个 key 只记一次。
    let again = sa_engine::NewNotice {
        kind: sa_protocol::NoticeKind::Budget,
        level: sa_protocol::NoticeLevel::Info,
        room_id: None,
        task_id: None,
        text: "重复的".into(),
    };
    assert!(engine.notify("test:1", again).unwrap().is_none());

    let response = app.clone().oneshot(get("/api/notices")).await.unwrap();
    let notices: Vec<sa_protocol::Notice> = json(response).await;
    assert_eq!(notices, std::slice::from_ref(&notice));

    let path = format!("/api/notices/{}/dismiss", notice.id);
    let response = app.clone().oneshot(post(&path, "")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let dismissed: sa_protocol::Notice = json(response).await;
    assert!(dismissed.dismissed_at.is_some());
    let response = app.clone().oneshot(get("/api/notices")).await.unwrap();
    assert!(json::<Vec<sa_protocol::Notice>>(response).await.is_empty());

    let response = app
        .oneshot(post("/api/notices/ntc_nope/dismiss", ""))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(json::<ApiError>(response).await.code, "not_found");
}

#[cfg(feature = "routines")]
#[tokio::test]
async fn routines_are_created_changed_and_deleted() {
    let (app, engine) = app();
    let call = |request: Request<Body>| {
        let app = app.clone();
        async move { app.oneshot(request).await.unwrap() }
    };
    let room = engine.list_rooms().unwrap().remove(0);
    let body = serde_json::json!({
        "room_id": room.id, "title": "早报", "prompt": "看看新消息", "schedule": "0 9 * * *"
    })
    .to_string();
    let response = call(post("/api/routines", &body)).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let routine: sa_protocol::Routine = json(response).await;
    assert_eq!(Some(&routine.bot_id), room.host_bot_id.as_ref());
    assert!(routine.enabled && routine.next_at.is_some());

    // 时间写错：400，说明原因。
    let bad = body.replace("0 9 * * *", "每天九点");
    let response = call(post("/api/routines", &bad)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let listed: Vec<sa_protocol::Routine> = json(call(get("/api/routines")).await).await;
    assert_eq!(listed, std::slice::from_ref(&routine));

    let path = format!("/api/routines/{}", routine.id);
    let response = call(send("PATCH", &path, r#"{"enabled":false}"#)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let stopped: sa_protocol::Routine = json(response).await;
    assert!(!stopped.enabled && stopped.next_at.is_none());

    let response = call(send("PATCH", "/api/routines/rtn_none", "{}")).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let response = call(post("/api/routines/rtn_none/run", "")).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);

    assert_eq!(call(delete(&path)).await.status(), StatusCode::NO_CONTENT);
    assert_eq!(call(delete(&path)).await.status(), StatusCode::NOT_FOUND);
    assert!(engine.list_routines().unwrap().is_empty());
}

/// 一次 GitHub 投递：不带访问令牌，带签名。
#[cfg(feature = "adapters")]
fn delivery(event: &str, id: &str, secret: &str, body: &str) -> Request<Body> {
    Request::post("/hooks/github")
        .header(CONTENT_TYPE, "application/json")
        .header("X-GitHub-Event", event)
        .header("X-GitHub-Delivery", id)
        .header(
            "X-Hub-Signature-256",
            sa_adapters::github_events::sign(secret.as_bytes(), body.as_bytes()),
        )
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[cfg(feature = "adapters")]
#[tokio::test]
async fn github_deliveries_are_verified_and_taken_once() {
    let issue = serde_json::json!({
        "action": "opened",
        "repository": { "full_name": "Me/App" },
        "sender": { "login": "alice", "type": "User" },
        "issue": { "number": 12, "title": "登录报错", "body": "点登录就 500", "labels": [] },
    })
    .to_string();

    // 没配密钥：什么都不收。
    let (closed, _) = app();
    let response = closed
        .oneshot(delivery("issues", "d-1", "s3cret", &issue))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);

    let (app, engine) = app_with(|state| state.with_github_hook("s3cret", Default::default()));
    let call = |request: Request<Body>| {
        let app = app.clone();
        async move { app.oneshot(request).await.unwrap() }
    };
    let outcome = |response: Response<Body>| async move {
        assert_eq!(response.status(), StatusCode::OK);
        let answer: serde_json::Value = json(response).await;
        answer["outcome"].as_str().unwrap().to_string()
    };
    let room = engine.list_rooms().unwrap().remove(0);

    // 签名不对（密钥不对、内容被改过）：401，什么都不记。
    let response = call(delivery("issues", "d-1", "wrong", &issue)).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let mut tampered = delivery("issues", "d-1", "s3cret", &issue);
    *tampered.body_mut() = Body::from(issue.replace("alice", "mallory"));
    assert_eq!(call(tampered).await.status(), StatusCode::UNAUTHORIZED);

    assert_eq!(
        outcome(call(delivery("ping", "d-0", "s3cret", "{}")).await).await,
        "pong"
    );
    let push = r#"{"repository":{"full_name":"Me/App"}}"#;
    assert_eq!(
        outcome(call(delivery("push", "d-p", "s3cret", push)).await).await,
        "ignored"
    );

    // 仓库还没连到房间：送到了，但是不收。
    assert_eq!(
        outcome(call(delivery("issues", "d-1", "s3cret", &issue)).await).await,
        "filtered"
    );

    let body = serde_json::json!({ "room_id": room.id, "repo": "Me/App" }).to_string();
    let response = call(post("/api/links", &body)).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let link: sa_protocol::Link = json(response).await;
    assert_eq!(link.external, "me/app");
    assert_eq!(
        call(post("/api/links", &body)).await.status(),
        StatusCode::BAD_REQUEST
    );
    let listed: Vec<sa_protocol::Link> = json(call(get("/api/links")).await).await;
    assert_eq!(listed, std::slice::from_ref(&link));

    assert_eq!(
        outcome(call(delivery("issues", "d-2", "s3cret", &issue)).await).await,
        "stored"
    );
    // GitHub 重试同一次投递：不会变成第二条消息。
    assert_eq!(
        outcome(call(delivery("issues", "d-2", "s3cret", &issue)).await).await,
        "duplicate"
    );
    let events: Vec<Message> = engine
        .list_messages(&room.id, None, 50)
        .unwrap()
        .messages
        .into_iter()
        .filter(|message| message.kind == sa_protocol::MessageKind::Event)
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].origin.as_ref().unwrap().label, "Me/App#12");
    assert_eq!(
        events[0].mentions,
        room.host_bot_id.clone().into_iter().collect::<Vec<_>>()
    );

    let path = format!("/api/links/{}", link.id);
    assert_eq!(call(delete(&path)).await.status(), StatusCode::NO_CONTENT);
    assert_eq!(call(delete(&path)).await.status(), StatusCode::NOT_FOUND);

    // 配对码：只给一次，十分钟内有效。
    let response = call(post(&format!("/api/rooms/{}/pairing", room.id), "")).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let pairing: sa_protocol::Pairing = json(response).await;
    assert_eq!(pairing.code.len(), 6);
    assert_eq!(pairing.bot_username, None);
    let linked = engine.redeem_pairing(&pairing.code, "42", "张三").unwrap();
    assert_eq!(linked.unwrap().room_id, room.id);
}

#[tokio::test]
async fn extensions_list_skills_from_disk_each_time() {
    let dir = tempfile::tempdir().unwrap();
    let skills = dir.path().join("skills");
    let orchestrator = Arc::new(std::sync::Mutex::new(None));
    let slot = orchestrator.clone();
    let (app, _) = app_with(move |state| {
        *slot.lock().unwrap() = Some(state.orchestrator());
        state
    });
    let found: sa_protocol::Extensions =
        json(app.clone().oneshot(get("/api/extensions")).await.unwrap()).await;
    assert_eq!(found, sa_protocol::Extensions::default());

    let orchestrator = orchestrator.lock().unwrap().clone().unwrap();
    orchestrator.use_skills(skills.clone());
    std::fs::create_dir_all(&skills).unwrap();
    std::fs::write(skills.join("review.md"), "# 代码评审\n先看测试。\n").unwrap();
    std::fs::write(skills.join("bad name.md"), "正文").unwrap();
    let found: sa_protocol::Extensions =
        json(app.clone().oneshot(get("/api/extensions")).await.unwrap()).await;
    assert_eq!(found.skills.len(), 1);
    assert_eq!(found.skills[0].name, "review");
    assert_eq!(found.skills[0].description, "代码评审");
    assert_eq!(found.skill_problems.len(), 1);
    assert!(found.mcp.is_empty());

    // 没带访问令牌的看不到。
    let anonymous = Request::get("/api/extensions").body(Body::empty()).unwrap();
    let response = app.oneshot(anonymous).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn context_usage_grows_with_the_conversation() {
    let (app, engine) = app();
    let room = engine.list_rooms().unwrap().pop().unwrap();
    let path = format!("/api/rooms/{}/context", room.id);

    let host = room.host_bot_id.as_ref().expect("默认房间有入口 Bot");
    let before: Option<sa_protocol::ContextUsage> =
        json(app.clone().oneshot(get(&path)).await.unwrap()).await;
    let before = before.expect("默认房间有内置的入口 Bot");
    assert_eq!(before.used, 0);
    assert!(before.compact_at > 0 && before.compact_at < before.window);
    assert!(
        engine.front_session(&room.id, host).unwrap().is_none(),
        "只读 GET 不应新建会话"
    );

    let said = post(
        &format!("/api/rooms/{}/messages", room.id),
        r#"{"content":"你好"}"#,
    );
    app.clone().oneshot(said).await.unwrap();
    settled(&app, &room, 2).await;
    let after: Option<sa_protocol::ContextUsage> =
        json(app.clone().oneshot(get(&path)).await.unwrap()).await;
    assert!(after.unwrap().used > 0);

    // 停用入口 Bot 后不再显示上下文用量。
    engine
        .update_bot(
            host,
            sa_engine::BotPatch {
                enabled: Some(false),
                ..Default::default()
            },
        )
        .unwrap();
    let disabled: Option<sa_protocol::ContextUsage> =
        json(app.clone().oneshot(get(&path)).await.unwrap()).await;
    assert!(disabled.is_none());

    let missing = app
        .clone()
        .oneshot(get("/api/rooms/nope/context"))
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn cross_origin_mutations_are_rejected() {
    let (app, engine) = app();
    let bot1 = engine.list_bots().unwrap()[0].id.clone();
    let bot2 = engine
        .create_bot("跨端口二号", sa_protocol::ModelTier::Mid, "")
        .unwrap()
        .id;
    let valid_body = format!(
        r#"{{"name":"ok-room","member_bot_ids":["{}","{}"]}}"#,
        bot1, bot2
    );

    // 外部跨源必须拒绝（防 CSRF）。
    let external_origin = Request::post("/api/rooms")
        .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header("host", "127.0.0.1:4517")
        .header("origin", "https://evil.example")
        .header("sec-fetch-site", "cross-site")
        .header("content-type", "application/json")
        .body(Body::from(valid_body.clone()))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(external_origin).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    // 不带 Origin 的 Sec-Fetch-Site: same-site 仍然拒绝。
    let same_site = Request::post("/api/rooms")
        .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header("host", "127.0.0.1:4517")
        .header("sec-fetch-site", "same-site")
        .header("content-type", "application/json")
        .body(Body::from(valid_body.clone()))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(same_site).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    // 回环地址之间跨端口写请求放行（如 localhost:5173 -> 127.0.0.1:4517）。
    let loopback_cross_port = Request::post("/api/rooms")
        .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header("host", "127.0.0.1:4517")
        .header("origin", "http://localhost:5173")
        .header("sec-fetch-site", "cross-site")
        .header("content-type", "application/json")
        .body(Body::from(valid_body.clone()))
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(loopback_cross_port)
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );

    // 同源请求放行。
    let same_origin = Request::post("/api/rooms")
        .header(AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header("host", "127.0.0.1:4517")
        .header("origin", "http://127.0.0.1:4517")
        .header("sec-fetch-site", "same-origin")
        .header("content-type", "application/json")
        .body(Body::from(valid_body))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(same_origin).await.unwrap().status(),
        StatusCode::CREATED
    );
}

/// 派出去的活能按房间、按是否还在做来查；取消之后不再算在做的，再取消一次什么也不动。
#[cfg(feature = "team-orchestration")]
#[tokio::test]
async fn handoffs_are_listed_and_cancelled_over_http() {
    let (app, engine) = app();
    let room = engine.list_rooms().unwrap().pop().unwrap();
    let lead = room.host_bot_id.clone().unwrap();
    let coder = engine
        .create_bot("Coder", sa_protocol::ModelTier::Mid, "写代码")
        .unwrap();
    let target = engine.solo_room(&coder.id).unwrap();
    let handoff = engine
        .create_handoff(sa_engine::NewHandoff {
            parent: None,
            origin_room_id: room.id.clone(),
            target_room_id: target.id.clone(),
            from_bot_id: lead,
            to_bot_id: coder.id.clone(),
            origin_message_id: None,
            prompt: "修 bug".into(),
            mode: sa_protocol::HandoffMode::FireAndForget,
        })
        .unwrap();

    let path = format!("/api/handoffs?room_id={}&active_only=true", room.id);
    let listed: Vec<sa_protocol::Handoff> =
        json(app.clone().oneshot(get(&path)).await.unwrap()).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, handoff.id);
    let other = engine.create_room("别的房间").unwrap();
    let elsewhere: Vec<sa_protocol::Handoff> = json(
        app.clone()
            .oneshot(get(&format!("/api/handoffs?room_id={}", other.id)))
            .await
            .unwrap(),
    )
    .await;
    assert!(elsewhere.is_empty());

    let cancel = format!("/api/handoffs/{}/cancel", handoff.id);
    let response = app.clone().oneshot(post(&cancel, "")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cancelled: Vec<sa_protocol::Handoff> = json(response).await;
    assert_eq!(cancelled.len(), 1);
    assert_eq!(cancelled[0].state, sa_protocol::HandoffState::Cancelled);
    let active: Vec<sa_protocol::Handoff> =
        json(app.clone().oneshot(get(&path)).await.unwrap()).await;
    assert!(active.is_empty());
    let all: Vec<sa_protocol::Handoff> =
        json(app.clone().oneshot(get("/api/handoffs")).await.unwrap()).await;
    assert_eq!(all.len(), 1);

    let again = app.clone().oneshot(post(&cancel, "")).await.unwrap();
    assert_eq!(again.status(), StatusCode::OK);
    assert!(json::<Vec<sa_protocol::Handoff>>(again).await.is_empty());
    let missing = app
        .oneshot(post("/api/handoffs/hnd_nope/cancel", ""))
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn task_plan_endpoint_returns_revisions_and_404_for_missing_task() {
    let (app, engine) = app();
    let room = engine.list_rooms().unwrap().remove(0);
    let bot = engine.list_bots().unwrap().remove(0);
    let task = engine
        .create_task(sa_engine::NewTask {
            room_id: room.id,
            title: "计划接口测试".into(),
            scope: "测试 /api/tasks/{id}/plan".into(),
            acceptance: String::new(),
            owner_bot_id: Some(bot.id),
            created_by: sa_protocol::Sender::User,
            workspace: String::new(),
        })
        .unwrap();

    let path = format!("/api/tasks/{}/plan", task.id);
    let empty: sa_protocol::TaskPlan = json(app.clone().oneshot(get(&path)).await.unwrap()).await;
    assert_eq!(empty.task_id, task.id);
    assert!(empty.current.is_none());
    assert!(empty.revisions.is_empty());

    engine
        .update_plan(
            &task.id,
            vec![sa_protocol::PlanStep {
                id: "s1".into(),
                goal: "完成第一步".into(),
                role: "开发".into(),
                needs: vec![],
                effect: sa_protocol::StepEffect::Write,
                touches: vec!["src/".into()],
                check: "cargo test".into(),
                budget: None,
                fallback: String::new(),
                status: sa_protocol::StepStatus::Pending,
                outcome: String::new(),
            }],
            "建立计划",
        )
        .unwrap();

    let filled: sa_protocol::TaskPlan = json(app.clone().oneshot(get(&path)).await.unwrap()).await;
    assert_eq!(filled.revisions.len(), 1);
    assert_eq!(filled.current.as_ref().unwrap().revision, 1);
    assert_eq!(filled.current.as_ref().unwrap().steps[0].id, "s1");

    // 房间级批量接口包含所有已建计划任务的最新一版计划。
    let room_plans_path = format!("/api/rooms/{}/plans", task.room_id);
    let listed: Vec<sa_protocol::PlanRevision> =
        json(app.clone().oneshot(get(&room_plans_path)).await.unwrap()).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].task_id, task.id);
    assert_eq!(listed[0].revision, 1);

    let missing = app.oneshot(get("/api/tasks/tsk_nope/plan")).await.unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn task_nodes_and_node_detail_endpoints_work_over_http() {
    let (app, engine) = app();
    let room = engine.list_rooms().unwrap().remove(0);
    let bot = engine.list_bots().unwrap().remove(0);
    let task = engine
        .create_task(sa_engine::NewTask {
            room_id: room.id.clone(),
            title: "节点接口测试".into(),
            scope: "测试 /api/tasks/{id}/nodes 与 /api/nodes/{id}".into(),
            acceptance: String::new(),
            owner_bot_id: Some(bot.id.clone()),
            created_by: sa_protocol::Sender::User,
            workspace: String::new(),
        })
        .unwrap();

    let created = engine
        .create_node(sa_engine::NewNode {
            source_kind: sa_protocol::NodeSourceKind::TaskRun,
            source_id: "run_test".into(),
            room_id: room.id,
            task_id: Some(task.id.clone()),
            step_id: Some("s1".into()),
            bot_id: bot.id,
            version_id: String::new(),
            model_tier: None,
            retry_of: None,
            state: sa_protocol::NodeState::Running,
        })
        .unwrap();
    let sig = sa_engine::make_failure_signature(sa_protocol::FailureCode::Test, "assert_eq failed");
    let finished = engine
        .finish_node(
            &created.id,
            sa_engine::NodeFinish {
                state: sa_protocol::NodeState::Failed,
                verdict: sa_protocol::NodeVerdict::Failure,
                verdict_note: "执行失败（F-TEST）".into(),
                signatures: vec![sig],
                cost: 0.05,
                trajectory_path: String::new(),
            },
        )
        .unwrap();

    let listed: Vec<sa_protocol::Node> = json(
        app.clone()
            .oneshot(get(&format!("/api/tasks/{}/nodes", task.id)))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(listed, vec![finished.clone()]);

    let single: sa_protocol::Node = json(
        app.clone()
            .oneshot(get(&format!("/api/nodes/{}", created.id)))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(single, finished);

    assert_eq!(
        app.clone()
            .oneshot(get("/api/tasks/tsk_nope/nodes"))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.oneshot(get("/api/nodes/nod_nope"))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn task_result_and_diff_endpoints_expose_result_card_and_errors() {
    let (app, engine) = app();
    let room = engine.list_rooms().unwrap().remove(0);
    let bot = engine.list_bots().unwrap().remove(0);
    let task = engine
        .create_task(sa_engine::NewTask {
            room_id: room.id.clone(),
            title: "结果卡接口测试".into(),
            scope: "测试 /api/tasks/{id}/result 与 /api/tasks/{id}/diff".into(),
            acceptance: String::new(),
            owner_bot_id: Some(bot.id.clone()),
            created_by: sa_protocol::Sender::User,
            workspace: String::new(),
        })
        .unwrap();

    // 交付前返回 null
    let before: Option<sa_protocol::ResultCard> = json(
        app.clone()
            .oneshot(get(&format!("/api/tasks/{}/result", task.id)))
            .await
            .unwrap(),
    )
    .await;
    assert!(before.is_none());

    // 通过 deliver_task 生成结果卡
    engine
        .deliver_task(
            &room.id,
            &bot.id,
            &task.id,
            "接口交付完毕，检查全部通过",
            &[sa_protocol::ResultCardCheck {
                command: "cargo test".into(),
                passed: Some(10),
                failed: Some(0),
                status: "passed".into(),
                detail: "10 passed; 0 failed".into(),
            }],
            &std::collections::HashMap::new(),
            "CNY",
        )
        .unwrap();

    let after: Option<sa_protocol::ResultCard> = json(
        app.clone()
            .oneshot(get(&format!("/api/tasks/{}/result", task.id)))
            .await
            .unwrap(),
    )
    .await;
    let card = after.expect("交付后 /api/tasks/{id}/result 应返回结果卡");
    assert_eq!(card.conclusion, "接口交付完毕，检查全部通过");
    assert_eq!(card.checks.len(), 1);
    assert_eq!(card.checks[0].passed, Some(10));

    // 未建独立目录的任务查 diff 返回 409 Conflict
    assert_eq!(
        app.clone()
            .oneshot(get(&format!("/api/tasks/{}/diff?path=README.md", task.id)))
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );

    // 不存在的任务返回 404
    assert_eq!(
        app.clone()
            .oneshot(get("/api/tasks/tsk_nope/result"))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.oneshot(get("/api/tasks/tsk_nope/diff?path=README.md"))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
}

/// 反射规则：建、查、改、删；拦截在工具执行前拦下，工具结果上的提醒跟着结果给 Bot。
#[tokio::test]
async fn reflexes_guard_tools_and_remind_on_results() {
    let (app, engine) = app();
    let room = engine.list_rooms().unwrap().pop().unwrap();
    let path = format!("/api/rooms/{}/messages", room.id);
    let say = |text: &str| post(&path, &serde_json::json!({ "content": text }).to_string());
    let status = |request: Request<Body>| {
        let app = app.clone();
        async move { app.oneshot(request).await.unwrap().status() }
    };

    assert_eq!(
        status(post(
            "/api/reflexes",
            r#"{"name":"空","kind":"guard","message":"x"}"#
        ))
        .await,
        StatusCode::BAD_REQUEST
    );
    let created = app
        .clone()
        .oneshot(post(
            "/api/reflexes",
            r#"{"name":"别删","kind":"guard","mode":"enforce","tool":"shell","pattern":"rm -rf","message":"不许删"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let guard: Reflex = json(created).await;
    let sensor: Reflex = json(
        app.clone()
            .oneshot(post(
                "/api/reflexes",
                r#"{"name":"读完","kind":"sensor","event":"tool_result","tool":"read","pattern":".","message":"读完记得核对路径"}"#,
            ))
            .await
            .unwrap(),
    )
    .await;
    let all: Vec<Reflex> = json(app.clone().oneshot(get("/api/reflexes")).await.unwrap()).await;
    assert_eq!(all.len(), 2);

    assert_eq!(
        status(say("运行 `rm -rf build`")).await,
        StatusCode::CREATED
    );
    let messages = settled(&app, &room, 2).await;
    let step = &messages[1].steps[0];
    assert_ne!(step.state, StepState::Ok, "{step:?}");
    assert_eq!(step.approval, None);
    assert!(
        step.output.as_deref().unwrap_or("").contains("不许删"),
        "{step:?}"
    );

    assert_eq!(status(say("读一下 `README.md`")).await, StatusCode::CREATED);
    let messages = settled(&app, &room, 4).await;
    let step = &messages[3].steps[0];
    assert!(
        step.output
            .as_deref()
            .unwrap_or("")
            .contains("【提醒 · 读完】读完记得核对路径"),
        "{step:?}"
    );

    let stats: Vec<sa_protocol::ReflexStats> = json(
        app.clone()
            .oneshot(get("/api/reflexes/stats"))
            .await
            .unwrap(),
    )
    .await;
    let links: Vec<sa_protocol::MemoryLink> =
        json(app.clone().oneshot(get("/api/memory/links")).await.unwrap()).await;
    assert!(links.is_empty(), "没开记忆目录时没有关联");
    let of_guard = stats.iter().find(|s| s.reflex_id == guard.id).unwrap();
    assert_eq!(of_guard.blocked, 1, "{stats:?}");
    assert!(of_guard.last_hit_at.is_some());
    let wrong = format!("/api/reflexes/{}/override", guard.id);
    for round in 1..=3 {
        let res = app.clone().oneshot(post(&wrong, "")).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(json::<Reflex>(res).await.enabled, round < 3);
    }
    let not_guard = format!("/api/reflexes/{}/override", sensor.id);
    assert_eq!(status(post(&not_guard, "")).await, StatusCode::BAD_REQUEST);
    let toggle = format!("/api/reflexes/{}/enabled", guard.id);
    let back = app
        .clone()
        .oneshot(post(&toggle, r#"{"enabled":true}"#))
        .await
        .unwrap();
    let back: Reflex = json(back).await;
    assert!(back.enabled);
    assert_eq!(back.pattern.as_deref(), Some("rm -rf"));

    let updated = app
        .clone()
        .oneshot(send(
            "PUT",
            &format!("/api/reflexes/{}", guard.id),
            r#"{"name":"别删","kind":"guard","tool":"shell","pattern":"rm -rf","enabled":false}"#,
        ))
        .await
        .unwrap();
    assert_eq!(updated.status(), StatusCode::OK);
    assert!(!json::<Reflex>(updated).await.enabled);
    let one: Reflex = json(
        app.clone()
            .oneshot(get(&format!("/api/reflexes/{}", sensor.id)))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(one.name, "读完");

    let gone = format!("/api/reflexes/{}", sensor.id);
    assert_eq!(status(delete(&gone)).await, StatusCode::NO_CONTENT);
    assert_eq!(status(delete(&gone)).await, StatusCode::NOT_FOUND);
    assert_eq!(status(get(&gone)).await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn artifacts_are_read_in_pages_over_http() {
    let dir = tempfile::tempdir().unwrap();
    let artifacts = dir.path().join("artifacts");
    let (app, _) = app_with(|state| {
        state.orchestrator().use_artifacts(artifacts.clone());
        state
    });
    let stored = sa_tools::ArtifactStore::new(&artifacts)
        .put("0123456789".as_bytes())
        .unwrap();

    let page: serde_json::Value = json(
        app.clone()
            .oneshot(get(&format!(
                "/api/artifacts/{}?offset=3&limit=4",
                stored.id
            )))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(page["content"], "3456");
    assert_eq!(page["total_size"], 10);
    assert_eq!(page["eof"], false);

    let bad = app
        .clone()
        .oneshot(get("/api/artifacts/..%2Fsecret"))
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    let missing = app
        .oneshot(get(&format!("/api/artifacts/a_{}", "0".repeat(64))))
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[cfg(feature = "evolution")]
#[tokio::test]
async fn node_trace_and_trace_search_endpoints_work_over_http() {
    let (app, engine) = app();
    let dir = tempfile::tempdir().unwrap();
    let room = engine.list_rooms().unwrap().remove(0);
    let bot = engine.list_bots().unwrap().remove(0);
    let task = engine
        .create_task(sa_engine::NewTask {
            room_id: room.id.clone(),
            title: "轨迹接口测试".into(),
            scope: "测试 /api/nodes/{id}/trace 与 /api/trace/search".into(),
            acceptance: String::new(),
            owner_bot_id: Some(bot.id.clone()),
            created_by: sa_protocol::Sender::User,
            workspace: String::new(),
        })
        .unwrap();
    let node = engine
        .create_node(sa_engine::NewNode {
            source_kind: sa_protocol::NodeSourceKind::TaskRun,
            source_id: "run_trace".into(),
            room_id: room.id,
            task_id: Some(task.id.clone()),
            step_id: None,
            bot_id: bot.id,
            version_id: String::new(),
            model_tier: None,
            retry_of: None,
            state: sa_protocol::NodeState::Running,
        })
        .unwrap();
    let path = dir.path().join("n.jsonl");
    let trace = sa_engine::TraceRecorder::new(serde_json::json!({ "node": node.id.to_string() }));
    trace.tool_started("c1", "shell", r#"{"command":"cargo test"}"#);
    trace.tool_finished("c1", "error", "handoffs::restart_marks_failed 失败");
    trace.push("verdict", serde_json::json!({ "verdict": "failure" }));
    trace.write(&path).unwrap();
    let sig = sa_engine::make_failure_signature(sa_protocol::FailureCode::Test, "x");
    engine
        .finish_node(
            &node.id,
            sa_engine::NodeFinish {
                state: sa_protocol::NodeState::Failed,
                verdict: sa_protocol::NodeVerdict::Failure,
                verdict_note: String::new(),
                signatures: vec![sig],
                cost: 0.0,
                trajectory_path: path.display().to_string(),
            },
        )
        .unwrap();

    let page: serde_json::Value = json(
        app.clone()
            .oneshot(get(&format!(
                "/api/nodes/{}/trace?offset=1&limit=1",
                node.id
            )))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(page["total"], 3);
    assert_eq!(page["items"][0]["tool"], "shell");

    let found: serde_json::Value = json(
        app.clone()
            .oneshot(get(
                "/api/trace/search?code=F-TEST&text=restart_marks_failed",
            ))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(found["items"].as_array().unwrap().len(), 1);
    assert_eq!(found["items"][0]["node"], node.id.to_string());

    let none: serde_json::Value = json(
        app.clone()
            .oneshot(get("/api/trace/search?code=F-SCOPE"))
            .await
            .unwrap(),
    )
    .await;
    assert!(none["items"].as_array().unwrap().is_empty());
    assert_eq!(
        app.clone()
            .oneshot(get("/api/trace/search?code=F-NOPE"))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    let by_harness: serde_json::Value = json(
        app.clone()
            .oneshot(get("/api/trace/search?harness=builtin&room=r_nope"))
            .await
            .unwrap(),
    )
    .await;
    assert!(by_harness["items"].as_array().unwrap().is_empty());
    assert_eq!(
        app.clone()
            .oneshot(get("/api/trace/search?harness=nope"))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        app.oneshot(get("/api/nodes/nod_nope/trace"))
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn editing_a_prompt_creates_a_version_that_can_be_rolled_back() {
    let (app, engine) = app();
    let call = |request: Request<Body>| {
        let app = app.clone();
        async move { app.oneshot(request).await.unwrap() }
    };
    let master = engine.list_bots().unwrap().remove(0);
    let response = call(send(
        "PATCH",
        &format!("/api/bots/{}", master.id),
        r#"{"persona":"先跑测试"}"#,
    ))
    .await;
    assert_eq!(response.status(), StatusCode::OK);

    let list: serde_json::Value = json(call(get("/api/versions")).await).await;
    let ids: Vec<&str> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["v2", "v1"]);
    assert_eq!(list["items"][0]["created_by"], "you");
    assert_eq!(list["items"][0]["active"], true);

    let diff: serde_json::Value = json(call(get("/api/versions/v1/diff/v2")).await).await;
    assert_eq!(diff["items"][0]["item"], "prompts");
    assert_eq!(
        diff["items"][0]["entries"][0]["after"]["persona"],
        "先跑测试"
    );

    let response = call(post("/api/versions/v1/activate", "")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let active: serde_json::Value = json(response).await;
    assert_eq!(
        (active["id"].as_str(), active["active"].as_bool()),
        (Some("v1"), Some(true))
    );
    assert_eq!(engine.get_bot(&master.id).unwrap().persona, "");

    let missing = call(get("/api/versions/v9")).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[cfg(feature = "evolution")]
#[tokio::test]
async fn the_self_profile_starts_empty() {
    let (app, _engine) = app();
    let response = app.oneshot(get("/api/profile")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let profile: serde_json::Value = json(response).await;
    assert_eq!(profile["entries"], serde_json::json!([]));
    assert_eq!(profile["calibration"], serde_json::json!([]));
}

#[tokio::test]
async fn a_rule_said_in_chat_is_suggested_saved_and_undone_over_http() {
    let (app, engine) = app();
    let call = |request| app.clone().oneshot(request);
    let room = engine.list_rooms().unwrap().pop().unwrap();

    let sent = call(post(
        &format!("/api/rooms/{}/messages", room.id),
        r#"{"content":"以后都用 pnpm 装依赖"}"#,
    ))
    .await
    .unwrap();
    assert_eq!(sent.status(), StatusCode::CREATED);
    let sent: Message = json(sent).await;
    settled(&app, &room, 2).await;

    let mut suggestion = None;
    for _ in 0..100 {
        suggestion = engine
            .events_after(0, 10_000)
            .unwrap()
            .into_iter()
            .find(|e| e.kind == EventKind::ExperienceSuggested);
        if suggestion.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let suggestion = suggestion.expect("没有发出规矩建议");
    assert_eq!(suggestion.room_id.as_ref(), Some(&room.id));
    assert_eq!(suggestion.payload["message_id"], sent.id.as_str());
    assert_eq!(suggestion.payload["body"], "以后都用 pnpm 装依赖");
    let scope = suggestion.payload["scope"].as_str().unwrap().to_string();
    assert!(scope.starts_with("dir:"), "{scope}");
    // 没点「记住」之前什么都不存。
    assert_eq!(engine.user_rules_block(Some(&scope)).unwrap(), "");

    let saved = call(post(
        "/api/experiences/quick-save",
        &serde_json::json!({
            "body": suggestion.payload["body"],
            "scope": scope,
            "message_id": sent.id,
        })
        .to_string(),
    ))
    .await
    .unwrap();
    assert_eq!(saved.status(), StatusCode::CREATED);
    let saved: serde_json::Value = json(saved).await;
    assert_eq!(
        (saved["origin"].as_str(), saved["state"].as_str()),
        (Some("user"), Some("active"))
    );
    assert!(engine
        .user_rules_block(Some(&scope))
        .unwrap()
        .contains("以后都用 pnpm 装依赖"));
    assert_eq!(engine.user_rules_block(Some("dir:/别的项目")).unwrap(), "");

    let id = saved["id"].as_str().unwrap();
    let undone = call(delete(&format!("/api/experiences/{id}")))
        .await
        .unwrap();
    assert_eq!(undone.status(), StatusCode::NO_CONTENT);
    assert_eq!(engine.user_rules_block(Some(&scope)).unwrap(), "");
    let again = call(delete(&format!("/api/experiences/{id}")))
        .await
        .unwrap();
    assert_eq!(again.status(), StatusCode::NOT_FOUND);

    let empty = call(post("/api/experiences/quick-save", r#"{"body":"  "}"#))
        .await
        .unwrap();
    assert_eq!(empty.status(), StatusCode::BAD_REQUEST);
}

#[cfg(feature = "evolution")]
#[tokio::test]
async fn experiences_and_knowledge_pages_round_trip_over_http() {
    let (app, _engine) = app();
    let call = |request| app.clone().oneshot(request);

    let created = call(post(
        "/api/experiences",
        r#"{"kind":"strategy","body":"测试失败时，先单独跑失败的用例","code":"F-TEST"}"#,
    ))
    .await
    .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created: serde_json::Value = json(created).await;
    assert_eq!(
        (created["origin"].as_str(), created["state"].as_str()),
        (Some("user"), Some("active"))
    );
    let id = created["id"].as_str().unwrap().to_string();

    let by_sig: Vec<serde_json::Value> = json(
        call(get("/api/experiences?code=F-TEST&detail_hash=x"))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(by_sig.len(), 1);
    let by_text: Vec<serde_json::Value> = json(
        call(get("/api/experiences?q=%E5%8D%95%E7%8B%AC%E8%B7%91"))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(by_text.len(), 1);

    let retired = call(post(
        &format!("/api/experiences/{id}/state"),
        r#"{"state":"retired"}"#,
    ))
    .await
    .unwrap();
    assert_eq!(retired.status(), StatusCode::OK);
    let active: Vec<serde_json::Value> =
        json(call(get("/api/experiences?state=active")).await.unwrap()).await;
    assert!(active.is_empty());

    let bad = call(get("/api/experiences?code=F-NOPE")).await.unwrap();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    let too_long = call(post(
        "/api/experiences",
        &format!(r#"{{"kind":"strategy","body":"{}"}}"#, "长".repeat(201)),
    ))
    .await
    .unwrap();
    assert_eq!(too_long.status(), StatusCode::BAD_REQUEST);

    let page = call(post(
        "/api/knowledge",
        r#"{"title":"回放没命中","body":"根因：路径前缀不同","evidence":["trace:nod_1"]}"#,
    ))
    .await
    .unwrap();
    assert_eq!(page.status(), StatusCode::CREATED);
    let page: serde_json::Value = json(page).await;
    let fetched = call(get(&format!(
        "/api/knowledge/{}",
        page["id"].as_str().unwrap()
    )))
    .await
    .unwrap();
    assert_eq!(fetched.status(), StatusCode::OK);
    let pages: Vec<serde_json::Value> =
        json(call(get("/api/knowledge?q=路径前缀")).await.unwrap()).await;
    assert_eq!(pages.len(), 1);
    let missing = call(get("/api/experiences/exp_none")).await.unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[cfg(feature = "evolution")]
#[tokio::test]
async fn evolve_candidates_are_listed_submitted_and_rejected_over_http() {
    let (app, engine) = app();
    let master = engine.list_bots().unwrap().remove(0);

    let unauthorized = app
        .clone()
        .oneshot(
            Request::get("/api/evolve/candidates")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let empty: Vec<sa_engine::Candidate> = json(
        app.clone()
            .oneshot(get("/api/evolve/candidates"))
            .await
            .unwrap(),
    )
    .await;
    assert!(empty.is_empty());

    let body = serde_json::json!({
        "method": "文本梯度",
        "item": "prompts",
        "entry": master.id.to_string(),
        "value": { "persona": "改完先跑测试。" },
        "note": "失败轨迹里它总忘了先跑测试，人设里加一句",
    })
    .to_string();
    let created = app
        .clone()
        .oneshot(post("/api/evolve/candidates", &body))
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let candidate: sa_engine::Candidate = json(created).await;
    assert_eq!(candidate.created_by, "you");
    assert_ne!(engine.list_bots().unwrap()[0].persona, "改完先跑测试。");

    let duplicate = app
        .clone()
        .oneshot(post("/api/evolve/candidates", &body))
        .await
        .unwrap();
    assert!(duplicate.status().is_client_error());

    let neither = serde_json::json!({
        "method": "文本梯度",
        "item": "prompts",
        "entry": master.id.to_string(),
        "note": "没给改成什么",
    })
    .to_string();
    let neither = app
        .clone()
        .oneshot(post("/api/evolve/candidates", &neither))
        .await
        .unwrap();
    assert_eq!(neither.status(), StatusCode::BAD_REQUEST);
    let both = serde_json::json!({
        "method": "文本梯度",
        "item": "prompts",
        "entry": master.id.to_string(),
        "value": { "persona": "两个都给" },
        "remove": true,
        "note": "既改又删",
    })
    .to_string();
    let both = app
        .clone()
        .oneshot(post("/api/evolve/candidates", &both))
        .await
        .unwrap();
    assert_eq!(both.status(), StatusCode::BAD_REQUEST);

    let detail: sa_server::CandidateDetail = json(
        app.clone()
            .oneshot(get(&format!("/api/evolve/candidates/{}", candidate.id)))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(detail.candidate.id, candidate.id);
    assert!(!detail.diff.items.is_empty());

    let rejected = app
        .clone()
        .oneshot(post(
            &format!("/api/evolve/candidates/{}/reject", candidate.id),
            r#"{"reason":"没用"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(rejected.status(), StatusCode::OK);
    let rejected: sa_engine::Candidate = json(rejected).await;
    assert_eq!(rejected.reason, "没用");
    assert_ne!(rejected.state, candidate.state);

    let missing = app
        .clone()
        .oneshot(get("/api/evolve/candidates/no-such-candidate"))
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[cfg(feature = "evolution")]
#[tokio::test]
async fn replay_tasks_runs_and_comparisons_are_read_over_http() {
    let (app, engine) = app();

    let unauthorized = app
        .clone()
        .oneshot(
            Request::get("/api/replay/tasks")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let tasks: Vec<sa_engine::ReplayTask> =
        json(app.clone().oneshot(get("/api/replay/tasks")).await.unwrap()).await;
    assert!(tasks.is_empty());
    let baseline: Vec<sa_engine::ReplayTask> = json(
        app.clone()
            .oneshot(get("/api/replay/tasks?suite=baseline"))
            .await
            .unwrap(),
    )
    .await;
    assert!(baseline.is_empty());
    let holdout = app
        .clone()
        .oneshot(get("/api/replay/tasks?suite=holdout"))
        .await
        .unwrap();
    assert_eq!(holdout.status(), StatusCode::BAD_REQUEST);

    let runs: Vec<sa_engine::ReplayRun> =
        json(app.clone().oneshot(get("/api/replay/runs")).await.unwrap()).await;
    assert!(runs.is_empty());

    let missing_task = app
        .clone()
        .oneshot(post("/api/replay/save", r#"{"task":"no-such-task"}"#))
        .await
        .unwrap();
    assert!(missing_task.status().is_client_error());

    let room = engine.list_rooms().unwrap().remove(0);
    let task = engine
        .create_task(sa_engine::NewTask {
            room_id: room.id.clone(),
            title: "还没验收".into(),
            scope: "没验收的任务存不成回放任务".into(),
            acceptance: String::new(),
            owner_bot_id: None,
            created_by: sa_protocol::Sender::User,
            workspace: String::new(),
        })
        .unwrap();
    let save = serde_json::json!({ "task": task.id.to_string() }).to_string();
    let not_done = app
        .clone()
        .oneshot(post("/api/replay/save", &save))
        .await
        .unwrap();
    assert_eq!(not_done.status(), StatusCode::BAD_REQUEST);
    for state in [
        sa_protocol::TaskState::Open,
        sa_protocol::TaskState::Working,
        sa_protocol::TaskState::Review,
        sa_protocol::TaskState::Done,
    ] {
        engine.move_task(&task.id, state, "").unwrap();
    }
    let not_saved = app
        .clone()
        .oneshot(post("/api/replay/save", &save))
        .await
        .unwrap();
    assert_eq!(not_saved.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let error: ApiError = json(not_saved).await;
    assert!(error.message.starts_with("存不了："), "{}", error.message);

    let head = engine.head_version().unwrap().unwrap();
    let no_pairs = app
        .clone()
        .oneshot(get(&format!("/api/replay/compare?a={head}&b={head}")))
        .await
        .unwrap();
    assert!(no_pairs.status().is_client_error());
    let missing_query = app
        .clone()
        .oneshot(get("/api/replay/compare"))
        .await
        .unwrap();
    assert_eq!(missing_query.status(), StatusCode::BAD_REQUEST);
    let holdout_without_dir = app
        .clone()
        .oneshot(get(&format!(
            "/api/replay/compare?a={head}&b={head}&suite=holdout"
        )))
        .await
        .unwrap();
    assert_eq!(holdout_without_dir.status(), StatusCode::BAD_REQUEST);
}
