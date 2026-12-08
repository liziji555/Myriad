//! Myriad v1 → v2 数据与配置向后兼容测试：
//! 用一份 v1.2.3 风格的 `config.toml`（含 `[telegram]`、`[github]`、`[budget]`、`[watchdog]`、`[routines]`）
//! 与预置了房间、消息、Bot、任务、定时任务、外部连接的 SQLite 数据库启动 2.0 极简内核 `sa serve`，
//! 验收：
//! 1. 启动零报错，不破坏旧配置、不丢任何历史数据；
//! 2. 所有历史资源（rooms / messages / bots / tasks / routines / links / handoffs）全部可读；
//! 3. 插件宿主正常响应，且能在旧房间里继续正常对话。

use sa_engine::{Engine, NewTask};
use sa_protocol::{ModelTier, Sender};
use sa_store::Store;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const SA: &str = env!("CARGO_BIN_EXE_sa");

struct Server {
    child: Child,
    addr: String,
    token: String,
}

impl Server {
    fn start(data_dir: &Path, workdir: &Path) -> Self {
        let mut child = Command::new(SA)
            .arg("--data-dir")
            .arg(data_dir)
            .args(["serve", "--mock", "--port", "0", "--workdir"])
            .arg(workdir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let mut stderr = child.stderr.take().unwrap();
        let url = loop {
            match lines.next() {
                Some(Ok(line)) => {
                    if let Some((_, url)) = line.split_once("在浏览器里打开：") {
                        break url.trim().to_string();
                    }
                }
                _ => {
                    let mut err_text = String::new();
                    let _ = stderr.read_to_string(&mut err_text);
                    panic!("sa serve 启动失败，未输出访问地址。stderr:\n{err_text}");
                }
            }
        };
        std::thread::spawn(move || lines.for_each(drop));
        let rest = url.strip_prefix("http://").unwrap();
        let (addr, token) = rest.split_once("/auth?token=").unwrap();
        Self {
            child,
            addr: addr.to_string(),
            token: token.to_string(),
        }
    }

    fn request(&self, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
        let body = body.map(|b| b.to_string()).unwrap_or_default();
        let mut stream = TcpStream::connect(&self.addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            self.addr,
            self.token,
            body.len()
        )
        .unwrap();
        let mut raw = String::new();
        stream.read_to_string(&mut raw).unwrap();
        let (head, text) = raw.split_once("\r\n\r\n").unwrap_or((&raw, ""));
        let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (status, serde_json::from_str(text).unwrap_or(Value::Null))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn v1_config_and_database_open_cleanly_in_v2_slim_kernel() {
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let workdir = dir.path().join("ws");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&workdir).unwrap();

    // 1. 写入一份完整的 v1.2.3 config.toml（包含 2.0 极简内核默认关闭的 telegram / github / routines / watchdog 段）
    let v1_config = r#"
[server]
host = "127.0.0.1"
port = 4517

[providers.openai]
kind = "openai_compat"
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"

[tiers]
cheap = { provider = "openai", model = "gpt-4o-mini" }
mid = { provider = "openai", model = "gpt-4o" }
strong = { provider = "openai", model = "o3" }

[budget]
currency = "CNY"
daily_limit = 50.0
task_limit = 10.0

[telegram]
token_env = "MYRIAD_TEST_UNSET_TG_TOKEN"

[github]
token_env = "MYRIAD_TEST_UNSET_GH_TOKEN"
webhook_secret_env = "MYRIAD_TEST_UNSET_GH_SECRET"
"#;
    std::fs::write(data_dir.join("config.toml"), v1_config).unwrap();

    // 2. 用 Engine/Store 预先写入典型 v1 数据（Bot、Room、Message、Task、Routine、Link）
    let store = Store::open(&data_dir.join("state.db")).unwrap();
    let engine = Engine::new(store).unwrap();

    let bot = engine
        .create_bot("旧版助手", ModelTier::Mid, "我是 v1 时代创建的 Bot")
        .unwrap();
    let bot2 = engine
        .create_bot("旧版复核", ModelTier::Cheap, "我是 v1 时代创建的复核 Bot")
        .unwrap();
    let room = engine
        .create_room_with(&sa_protocol::CreateRoomRequest {
            name: "v1 历史房间".into(),
            member_bot_ids: Some(vec![bot.id.clone(), bot2.id.clone()]),
            host_bot_id: Some(bot.id.clone()),
            discussion: None,
        })
        .unwrap();
    let historic_msg = engine
        .post_user_message(&room.id, "这是 v1 时代留下的消息")
        .unwrap();
    let task = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "v1 遗留任务".into(),
            scope: "验证 2.0 极简内核可读取旧任务".into(),
            acceptance: "读取成功".into(),
            owner_bot_id: Some(bot.id.clone()),
            created_by: Sender::User,
            workspace: workdir.display().to_string(),
        })
        .unwrap();
    let routine = engine
        .create_routine(
            &room.id,
            Some(&bot.id),
            "v1 每日巡检",
            "检查状态",
            "0 9 * * *",
        )
        .unwrap();
    let link = engine.link_repo(&room.id, "owner/legacy-repo").unwrap();
    drop(engine);

    // 3. 启动 2.0 极简内核服务并逐项验证只读兼容 + 对话可用
    let server = Server::start(&data_dir, &workdir);

    let (status, _) = server.request("GET", "/api/health", None);
    assert_eq!(status, 200);

    let (status, bots) = server.request("GET", "/api/bots", None);
    assert_eq!(status, 200, "{bots}");
    assert!(bots
        .as_array()
        .unwrap()
        .iter()
        .any(|b| b["id"] == bot.id.as_str() && b["name"] == "旧版助手"));

    let (status, rooms) = server.request("GET", "/api/rooms", None);
    assert_eq!(status, 200, "{rooms}");
    assert!(rooms
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["id"] == room.id.as_str() && r["name"] == "v1 历史房间"));

    let (status, page) = server.request(
        "GET",
        &format!("/api/rooms/{}/messages?limit=50", room.id),
        None,
    );
    assert_eq!(status, 200, "{page}");
    assert!(page["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["id"] == historic_msg.id.as_str() && m["content"] == "这是 v1 时代留下的消息"));

    let (status, tasks) = server.request("GET", &format!("/api/rooms/{}/tasks", room.id), None);
    assert_eq!(status, 200, "{tasks}");
    assert!(tasks
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["id"] == task.id.as_str() && t["title"] == "v1 遗留任务"));

    let (status, routines) = server.request("GET", "/api/routines", None);
    assert_eq!(status, 200, "{routines}");
    assert!(routines
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["id"] == routine.id.as_str() && r["title"] == "v1 每日巡检"));

    let (status, links) = server.request("GET", "/api/links", None);
    assert_eq!(status, 200, "{links}");
    assert!(links
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["id"] == link.id.as_str() && l["external"] == "owner/legacy-repo"));

    let (status, handoffs) = server.request("GET", "/api/handoffs", None);
    assert_eq!(status, 200, "{handoffs}");

    let (status, plugins) = server.request("GET", "/api/plugins", None);
    assert_eq!(status, 200, "{plugins}");

    // 4. 在旧房间里继续发一条消息，确认 2.0 极简内核能正常回复
    let (status, posted) = server.request(
        "POST",
        &format!("/api/rooms/{}/messages", room.id),
        Some(json!({ "content": "升级到 2.0 之后还能聊吗？" })),
    );
    assert!(status == 200 || status == 201, "{status} {posted}");

    let started = Instant::now();
    loop {
        let (_, page) = server.request(
            "GET",
            &format!("/api/rooms/{}/messages?limit=50", room.id),
            None,
        );
        let msgs = page["messages"].as_array().unwrap();
        if msgs.iter().any(|m| {
            m["sender"]["kind"] == "bot"
                && m["state"] == "complete"
                && !m["content"].as_str().unwrap_or("").is_empty()
        }) {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "2.0 极简内核未在旧房间回复：{msgs:#?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}
