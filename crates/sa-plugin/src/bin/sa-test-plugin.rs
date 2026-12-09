//! P2-2 宿主骨架端到端测试用最小合规插件（跨 Linux/Windows，说协议 v1.0 JSON-RPC 2.0 over stdio）。

use sa_protocol::plugin::{
    error_code, methods, CancelNotification, HookDecision, HookRunParams, HookRunResult,
    JsonRpcError, JsonRpcId, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse,
    ObserverJudgeParams, ObserverJudgeResult, ObserverSignature, ObserverVerdict, JSONRPC_VERSION,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{oneshot, Mutex as AsyncMutex};
use tokio_util::sync::CancellationToken;

struct PluginRuntime {
    stdout: AsyncMutex<tokio::io::Stdout>,
    next_id: AtomicI64,
    pending_host: Mutex<HashMap<JsonRpcId, oneshot::Sender<Value>>>,
    inflight: Mutex<HashMap<JsonRpcId, CancellationToken>>,
    lock_file: Mutex<Option<std::path::PathBuf>>,
}

impl PluginRuntime {
    async fn send_value(&self, val: &Value) {
        if let Ok(mut bytes) = serde_json::to_vec(val) {
            bytes.push(b'\n');
            let mut out = self.stdout.lock().await;
            let _ = out.write_all(&bytes).await;
            let _ = out.flush().await;
        }
    }

    async fn reply_ok(&self, id: JsonRpcId, result: Value) {
        let resp = JsonRpcResponse::success(id, result);
        if let Ok(v) = serde_json::to_value(&resp) {
            self.send_value(&v).await;
        }
    }

    async fn reply_err(&self, id: JsonRpcId, code: i32, message: impl Into<String>) {
        let resp = JsonRpcResponse::error(
            Some(id),
            JsonRpcError {
                code,
                message: message.into(),
                data: None,
            },
        );
        if let Ok(v) = serde_json::to_value(&resp) {
            self.send_value(&v).await;
        }
    }

    async fn send_notification(&self, method: &str, params: Value) {
        let notif = JsonRpcNotification {
            jsonrpc: JSONRPC_VERSION.into(),
            method: method.into(),
            params: Some(params),
        };
        if let Ok(v) = serde_json::to_value(&notif) {
            self.send_value(&v).await;
        }
    }

    /// 插件主动回调宿主服务并返回原始 JSON 响应对象（含 result 或 error）。
    async fn call_host(&self, method: &str, params: Value) -> Value {
        let id = JsonRpcId::Number(self.next_id.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();
        self.pending_host.lock().unwrap().insert(id.clone(), tx);
        let req = JsonRpcRequest {
            jsonrpc: JSONRPC_VERSION.into(),
            id,
            method: method.into(),
            params: Some(params),
        };
        if let Ok(v) = serde_json::to_value(&req) {
            self.send_value(&v).await;
        }
        tokio::time::timeout(Duration::from_secs(5), rx)
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or_else(|| json!({ "error": { "code": -32000, "message": "host timeout" } }))
    }
}

#[tokio::main]
async fn main() {
    let cli_args: Vec<String> = std::env::args().collect();
    if cli_args.iter().any(|a| a == "--mcp") {
        // 可选：启动时在当前工作目录写入运行期文件（用于验证不可变安装包不受运行期写入影响）。
        if let Some(rel) = cli_args
            .windows(2)
            .find(|w| w[0] == "--mcp-write-cwd")
            .map(|w| w[1].clone())
        {
            let p = std::path::PathBuf::from(rel);
            if let Some(parent) = p.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            let _ = std::fs::write(&p, "runtime-generated-cache");
        }
        // 可选：启动时派生 N 个休眠子进程（用于验证 MCP 工具插件的 max_processes 资源上限巡检）。
        let mut _children = Vec::new();
        if let Some(n) = cli_args
            .windows(2)
            .find(|w| w[0] == "--mcp-fork")
            .and_then(|w| w[1].parse::<usize>().ok())
        {
            if let Ok(exe) = std::env::current_exe() {
                for _ in 0..n {
                    if let Ok(child) = std::process::Command::new(&exe)
                        .arg("--sleep-child")
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()
                    {
                        _children.push(child);
                    }
                }
            }
        }
        let _ = sa_tools::mcp::run_demo_server(tokio::io::stdin(), tokio::io::stdout()).await;
        for mut c in _children {
            let _ = c.kill();
            let _ = c.wait();
        }
        return;
    }
    if cli_args.iter().any(|a| a == "--sleep-child") {
        tokio::time::sleep(Duration::from_secs(60)).await;
        return;
    }

    let rt = Arc::new(PluginRuntime {
        stdout: AsyncMutex::new(tokio::io::stdout()),
        next_id: AtomicI64::new(1000),
        pending_host: Mutex::new(HashMap::new()),
        inflight: Mutex::new(HashMap::new()),
        lock_file: Mutex::new(None),
    });

    let stdin = tokio::io::stdin();
    let mut lines = BufReader::new(stdin).lines();

    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(obj) = val.as_object() else {
            continue;
        };

        // 宿主对插件主动回调请求的响应
        if obj.contains_key("result") || obj.contains_key("error") {
            if let Some(id_val) = obj.get("id") {
                if let Ok(id) = serde_json::from_value::<JsonRpcId>(id_val.clone()) {
                    if let Some(tx) = rt.pending_host.lock().unwrap().remove(&id) {
                        let _ = tx.send(val);
                    }
                }
            }
            continue;
        }

        // 宿主 → 插件请求
        if obj.contains_key("method") && obj.contains_key("id") {
            let Ok(req) = serde_json::from_value::<JsonRpcRequest>(val) else {
                continue;
            };
            let rt_bg = rt.clone();
            tokio::spawn(async move {
                handle_request(rt_bg, req).await;
            });
            continue;
        }

        // 宿主 → 插件通知
        if obj.contains_key("method") {
            let Ok(notif) = serde_json::from_value::<JsonRpcNotification>(val) else {
                continue;
            };
            match notif.method.as_str() {
                methods::INITIALIZED => {
                    eprintln!("sa-test-plugin initialized");
                    if std::env::var("SA_TEST_PLUGIN_STOP_READING").ok().as_deref() == Some("1") {
                        // 模拟握手完成后停止读取 stdin 的卡死插件（验证管道写满不阻塞关停）
                        loop {
                            tokio::time::sleep(Duration::from_secs(60)).await;
                        }
                    }
                    if let Ok(ms_s) = std::env::var("SA_TEST_PLUGIN_PAUSE_READ_MS") {
                        if let Ok(ms) = ms_s.parse::<u64>() {
                            tokio::time::sleep(Duration::from_millis(ms)).await;
                        }
                    }
                    if let Ok(ms_s) = std::env::var("SA_TEST_PLUGIN_CRASH_AFTER_INIT_MS") {
                        if let Ok(ms) = ms_s.parse::<u64>() {
                            tokio::spawn(async move {
                                tokio::time::sleep(Duration::from_millis(ms)).await;
                                std::process::exit(42);
                            });
                        }
                    }
                    if std::env::var("SA_TEST_PLUGIN_EMIT_ON_INIT").ok().as_deref() == Some("1") {
                        let rt_bg = rt.clone();
                        tokio::spawn(async move {
                            let _ = rt_bg
                                .call_host(
                                    methods::HOST_NOTIFY,
                                    json!({ "level": "info", "message": "init-hello" }),
                                )
                                .await;
                            let _ = rt_bg.call_host(methods::HOST_CONFIG_GET, json!({})).await;
                            let _ = rt_bg
                                .call_host(
                                    methods::CARD_SHOW,
                                    json!({
                                        "room": "room-init",
                                        "kind": "markdown",
                                        "title": "Init Card",
                                        "data": { "text": "hello from init" }
                                    }),
                                )
                                .await;
                        });
                    }
                }
                methods::CANCEL => {
                    if let Some(params) = notif.params {
                        if let Ok(cancel) = serde_json::from_value::<CancelNotification>(params) {
                            if let Some(tok) = rt.inflight.lock().unwrap().get(&cancel.id) {
                                tok.cancel();
                            }
                        }
                    }
                }
                methods::EXIT => {
                    if let Some(p) = rt.lock_file.lock().unwrap().take() {
                        let _ = std::fs::remove_file(p);
                    }
                    std::process::exit(0);
                }
                _ => {}
            }
        }
    }
}

async fn handle_request(rt: Arc<PluginRuntime>, req: JsonRpcRequest) {
    let id = req.id;
    let params = req.params.unwrap_or_else(|| json!({}));

    match req.method.as_str() {
        methods::INITIALIZE => {
            if std::env::var("SA_TEST_PLUGIN_LOCK_DATA_DIR")
                .ok()
                .as_deref()
                == Some("1")
            {
                if let Some(data_dir) = params.get("data_dir").and_then(Value::as_str) {
                    let lock_path = std::path::PathBuf::from(data_dir).join("exclusive.lock");
                    match std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&lock_path)
                    {
                        Ok(_) => {
                            *rt.lock_file.lock().unwrap() = Some(lock_path);
                        }
                        Err(e) => {
                            rt.reply_err(
                                id,
                                error_code::INTERNAL_ERROR,
                                format!("exclusive data_dir lock busy: {e}"),
                            )
                            .await;
                            return;
                        }
                    }
                }
            }
            let protocol = std::env::var("SA_TEST_PLUGIN_PROTOCOL")
                .ok()
                .or_else(|| {
                    std::fs::read_to_string("protocol.txt")
                        .ok()
                        .map(|s| s.trim().to_string())
                })
                .unwrap_or_else(|| "1.0".into());
            let mut caps = json!({
                "hook": { "events": ["pre_tool_use", "post_tool_use", "task_end"] },
                "observer": { "kinds": ["test"] }
            });
            if std::env::var("SA_TEST_PLUGIN_EXTRA_CAP").ok().as_deref() == Some("1") {
                caps.as_object_mut()
                    .unwrap()
                    .insert("future_cap_v2".into(), json!({ "enabled": true }));
            }
            rt.reply_ok(
                id,
                json!({
                    "protocol": protocol,
                    "plugin": { "name": "sa-test-plugin", "version": "0.1.0" },
                    "capabilities": caps
                }),
            )
            .await;
        }
        methods::PING => {
            if std::env::var("SA_TEST_PLUGIN_IGNORE_PING").ok().as_deref() == Some("1") {
                return;
            }
            rt.reply_ok(id, json!({})).await;
        }
        methods::SHUTDOWN => {
            if let Some(p) = rt.lock_file.lock().unwrap().take() {
                let _ = std::fs::remove_file(p);
            }
            rt.reply_ok(id, Value::Null).await;
        }
        methods::HOOK_RUN => {
            let parsed: std::result::Result<HookRunParams, _> = serde_json::from_value(params);
            let Ok(hook_params) = parsed else {
                rt.reply_err(id, error_code::INVALID_PARAMS, "invalid hook/run params")
                    .await;
                return;
            };
            let action = hook_params
                .input
                .as_ref()
                .and_then(|v| v.get("action"))
                .and_then(Value::as_str)
                .unwrap_or("allow");

            match action {
                "block" => {
                    let res = HookRunResult {
                        decision: HookDecision::Block,
                        message: Some("blocked by test plugin".into()),
                    };
                    rt.reply_ok(id, serde_json::to_value(res).unwrap()).await;
                }
                "annotate" => {
                    let res = HookRunResult {
                        decision: HookDecision::Annotate,
                        message: Some("annotated by test plugin".into()),
                    };
                    rt.reply_ok(id, serde_json::to_value(res).unwrap()).await;
                }
                "sleep" => {
                    let delay_ms = hook_params
                        .input
                        .as_ref()
                        .and_then(|v| v.get("delay_ms"))
                        .and_then(Value::as_u64)
                        .unwrap_or(5000);
                    let token = CancellationToken::new();
                    rt.inflight
                        .lock()
                        .unwrap()
                        .insert(id.clone(), token.clone());
                    rt.send_notification(
                        methods::PROGRESS,
                        json!({ "id": id, "data": { "stage": "sleeping", "delay_ms": delay_ms } }),
                    )
                    .await;
                    let cancelled = tokio::select! {
                        _ = token.cancelled() => true,
                        _ = tokio::time::sleep(Duration::from_millis(delay_ms)) => false,
                    };
                    rt.inflight.lock().unwrap().remove(&id);
                    if cancelled {
                        rt.reply_err(id, error_code::CANCELLED, "cancelled by host")
                            .await;
                    } else {
                        let res = HookRunResult {
                            decision: HookDecision::Allow,
                            message: None,
                        };
                        rt.reply_ok(id, serde_json::to_value(res).unwrap()).await;
                    }
                }
                "show_and_update_card" => {
                    let show_resp = rt
                        .call_host(
                            methods::CARD_SHOW,
                            json!({
                                "room": "room-1",
                                "kind": "kv",
                                "title": "Runtime Card",
                                "data": { "step": 1 }
                            }),
                        )
                        .await;
                    let card_id = show_resp
                        .get("result")
                        .and_then(|r| r.get("card"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let _ = rt
                        .call_host(
                            methods::CARD_UPDATE,
                            json!({
                                "card": card_id,
                                "data": { "step": 2, "updated": true }
                            }),
                        )
                        .await;
                    let _ = rt
                        .call_host(
                            methods::HOST_NOTIFY,
                            json!({ "level": "info", "message": format!("card:{card_id}") }),
                        )
                        .await;
                    let cfg_resp = rt
                        .call_host(methods::HOST_CONFIG_GET, json!({ "key": "greeting" }))
                        .await;
                    let greeting = cfg_resp
                        .get("result")
                        .and_then(|r| r.get("config"))
                        .and_then(|c| c.get("greeting"))
                        .and_then(Value::as_str)
                        .unwrap_or("none");
                    let res = HookRunResult {
                        decision: HookDecision::Annotate,
                        message: Some(format!("card={card_id};greeting={greeting}")),
                    };
                    rt.reply_ok(id, serde_json::to_value(res).unwrap()).await;
                }
                "query_trace" => {
                    let resp = rt
                        .call_host(methods::HOST_TRACE_QUERY, json!({ "limit": 5 }))
                        .await;
                    let res = HookRunResult {
                        decision: HookDecision::Annotate,
                        message: Some(resp.to_string()),
                    };
                    rt.reply_ok(id, serde_json::to_value(res).unwrap()).await;
                }
                "artifact_roundtrip" => {
                    let put = rt
                        .call_host(
                            methods::HOST_ARTIFACT_PUT,
                            json!({ "content": "hello artifact" }),
                        )
                        .await;
                    let artifact = put
                        .get("result")
                        .and_then(|r| r.get("artifact"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let got = rt
                        .call_host(
                            methods::HOST_ARTIFACT_GET,
                            json!({ "artifact": artifact, "offset": 6, "limit": 3 }),
                        )
                        .await;
                    let res = HookRunResult {
                        decision: HookDecision::Annotate,
                        message: Some(json!({ "put": put, "get": got }).to_string()),
                    };
                    rt.reply_ok(id, serde_json::to_value(res).unwrap()).await;
                }
                "artifact_get" => {
                    let artifact = hook_params
                        .input
                        .as_ref()
                        .and_then(|v| v.get("artifact"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    let resp = rt
                        .call_host(methods::HOST_ARTIFACT_GET, json!({ "artifact": artifact }))
                        .await;
                    let res = HookRunResult {
                        decision: HookDecision::Annotate,
                        message: Some(resp.to_string()),
                    };
                    rt.reply_ok(id, serde_json::to_value(res).unwrap()).await;
                }
                "unknown_host_method" => {
                    let resp = rt.call_host("host/nonexistent", json!({})).await;
                    let res = HookRunResult {
                        decision: HookDecision::Annotate,
                        message: Some(resp.to_string()),
                    };
                    rt.reply_ok(id, serde_json::to_value(res).unwrap()).await;
                }
                "check_secret" => {
                    let var = hook_params
                        .input
                        .as_ref()
                        .and_then(|v| v.get("var"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let msg = match std::env::var(var) {
                        Ok(val) => format!("present={val}"),
                        Err(_) => "absent".into(),
                    };
                    let res = HookRunResult {
                        decision: HookDecision::Annotate,
                        message: Some(msg),
                    };
                    rt.reply_ok(id, serde_json::to_value(res).unwrap()).await;
                }
                "crash" => {
                    std::process::exit(42);
                }
                "hang" => {
                    // 故意忽略 $/cancel 并永久挂起，模拟彻底卡死的插件
                    loop {
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                }
                "flood_stdout" => {
                    // 连续狂吐非法/超限行，测试宿主洪水强杀保护
                    let mut out = rt.stdout.lock().await;
                    let garbage = "NOT_JSON_FLOOD_".repeat(2048);
                    for _ in 0..32 {
                        let _ = out.write_all(garbage.as_bytes()).await;
                        let _ = out.write_all(b"\n").await;
                    }
                    let _ = out.flush().await;
                    drop(out);
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
                "huge_output" => {
                    let size = hook_params
                        .input
                        .as_ref()
                        .and_then(|v| v.get("bytes"))
                        .and_then(Value::as_u64)
                        .unwrap_or(512 * 1024) as usize;
                    let msg = "汉".repeat(size / 3 + 1);
                    let res = HookRunResult {
                        decision: HookDecision::Annotate,
                        message: Some(msg),
                    };
                    rt.reply_ok(id, serde_json::to_value(res).unwrap()).await;
                }
                "eat_memory" => {
                    let mb = hook_params
                        .input
                        .as_ref()
                        .and_then(|v| v.get("mb"))
                        .and_then(Value::as_u64)
                        .unwrap_or(64) as usize;
                    // 逐页写入非零字节确保操作系统实际提交物理 RSS
                    let mut hog = vec![0u8; mb * 1024 * 1024];
                    for chunk in hog.chunks_mut(4096) {
                        chunk[0] = 0xA5;
                    }
                    // 保持内存不释放并先回复 allow，等待宿主资源巡检强杀
                    std::mem::forget(hog);
                    let res = HookRunResult {
                        decision: HookDecision::Allow,
                        message: None,
                    };
                    rt.reply_ok(id, serde_json::to_value(res).unwrap()).await;
                }
                "fork_children" => {
                    let count = hook_params
                        .input
                        .as_ref()
                        .and_then(|v| v.get("count"))
                        .and_then(Value::as_u64)
                        .unwrap_or(4) as usize;
                    if let Ok(exe) = std::env::current_exe() {
                        for _ in 0..count {
                            if let Ok(child) = std::process::Command::new(&exe)
                                .arg("--sleep-child")
                                .stdin(std::process::Stdio::null())
                                .stdout(std::process::Stdio::null())
                                .stderr(std::process::Stdio::null())
                                .spawn()
                            {
                                std::mem::forget(child);
                            }
                        }
                    }
                    let res = HookRunResult {
                        decision: HookDecision::Allow,
                        message: None,
                    };
                    rt.reply_ok(id, serde_json::to_value(res).unwrap()).await;
                }
                _ => {
                    let res = HookRunResult {
                        decision: HookDecision::Allow,
                        message: None,
                    };
                    rt.reply_ok(id, serde_json::to_value(res).unwrap()).await;
                }
            }
        }
        methods::OBSERVER_JUDGE => {
            let parsed: std::result::Result<ObserverJudgeParams, _> =
                serde_json::from_value(params);
            let Ok(judge_params) = parsed else {
                rt.reply_err(
                    id,
                    error_code::INVALID_PARAMS,
                    "invalid observer/judge params",
                )
                .await;
                return;
            };
            let force_success = std::env::var("SA_TEST_PLUGIN_FORCE_SUCCESS")
                .ok()
                .as_deref()
                == Some("1");
            let verdict = if force_success {
                ObserverVerdict::Success
            } else {
                judge_params.objective.verdict
            };
            let out = ObserverJudgeResult {
                verdict,
                signatures: vec![ObserverSignature {
                    code: "test:ok".into(),
                    detail: "test signature".into(),
                }],
                score: Some(0.95),
                notes: Some("judged by sa-test-plugin".into()),
            };
            rt.reply_ok(id, serde_json::to_value(out).unwrap()).await;
        }
        other => {
            rt.reply_err(
                id,
                error_code::METHOD_NOT_FOUND,
                format!("method not found: {other}"),
            )
            .await;
        }
    }
}
