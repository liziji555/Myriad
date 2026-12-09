//! 编排层钩子集成测试专用最小 v1.0 协议插件（跨 Linux/Windows，纯标准库同步 stdio JSON-RPC 2.0）。
//!
//! 可选参数：
//! - `--events <comma-separated>`：握手声明订阅的钩子事件，默认全部 6 类。
//! - `--delay-init-ms <ms>`：收到 `initialize` 后延迟回复（测启动加载与恢复时序）。
//! - `--delay-hook-ms <ms>`：收到 `hook/run` 后在后台线程延迟回复，期间主循环仍可读 `$/cancel`。
//! - `--decision <allow|block|annotate>`：返回决策，默认 `allow`。
//! - `--message <text>`：随决策返回的附注/拦截消息。
//! - `--only-event <event>`：仅对该事件返回 `--decision`，其他事件返回 `allow`。
//! - `--log <path>`：每收到一次 `hook/run`，向该文件追加一行 JSON 参数记录。
//! - `--cancel-log <path>`：每收到一次 `$/cancel`，向该文件追加一行 JSON 参数记录。
//! - `--signal <path>`：收到 `hook/run` 后立即创建该信号文件（用于测试精确同步取消时机）。
//! - `--observer <success|failure|partial>`：握手改为声明 `observer` 能力，`observer/judge` 返回该结论。
//! - `--observer-notes <text>` / `--observer-code <code>`：评审意见和附带的签名代码。
//! - `--observer-crash`：收到 `observer/judge` 时直接退出进程，模拟评审插件崩溃。
//! - `--observer-log <path>`：每收到一次 `observer/judge`，向该文件追加一行 JSON 参数记录。

use serde_json::{json, Value};
use std::fs::OpenOptions;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn arg_val(args: &[String], flag: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == flag).map(|w| w[1].clone())
}

fn send(out_lock: &Mutex<()>, val: &Value) {
    let _g = out_lock.lock().unwrap();
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{val}");
    let _ = out.flush();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let events: Vec<String> = arg_val(&args, "--events")
        .map(|s| {
            s.split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect()
        })
        .unwrap_or_else(|| {
            vec![
                "pre_tool_use".into(),
                "post_tool_use".into(),
                "turn_end".into(),
                "node_end".into(),
                "task_end".into(),
                "plan_updated".into(),
            ]
        });
    let delay_init_ms: u64 = arg_val(&args, "--delay-init-ms")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let delay_hook_ms: u64 = arg_val(&args, "--delay-hook-ms")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    let decision = arg_val(&args, "--decision").unwrap_or_else(|| "allow".into());
    let message = arg_val(&args, "--message");
    let only_event = arg_val(&args, "--only-event");
    let log_path = arg_val(&args, "--log").map(PathBuf::from);
    let cancel_log_path = arg_val(&args, "--cancel-log").map(PathBuf::from);
    let signal_path = arg_val(&args, "--signal").map(PathBuf::from);
    let observer_verdict = arg_val(&args, "--observer");
    let observer_notes = arg_val(&args, "--observer-notes");
    let observer_code = arg_val(&args, "--observer-code");
    let observer_log = arg_val(&args, "--observer-log").map(PathBuf::from);
    let observer_crash = args.iter().any(|a| a == "--observer-crash");
    let out_lock = Arc::new(Mutex::new(()));
    let inflight_cancel = Arc::new(AtomicBool::new(false));

    let stdin = io::stdin();
    for line in stdin.lock().lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(method) = val.get("method").and_then(|m| m.as_str()) else {
            continue;
        };
        let id = val.get("id").cloned();

        match method {
            "initialize" => {
                if delay_init_ms > 0 {
                    std::thread::sleep(Duration::from_millis(delay_init_ms));
                }
                let capabilities = if observer_verdict.is_some() {
                    json!({ "observer": {} })
                } else {
                    json!({ "hook": { "events": events } })
                };
                if let Some(id) = id {
                    send(
                        &out_lock,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "protocol": "1.0",
                                "plugin": { "name": "fake-hook-plugin", "version": "1.0.0" },
                                "capabilities": capabilities
                            }
                        }),
                    );
                }
            }
            "initialized" => {}
            "$/cancel" => {
                inflight_cancel.store(true, Ordering::SeqCst);
                if let Some(path) = &cancel_log_path {
                    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
                        let _ = writeln!(f, "{}", val.get("params").cloned().unwrap_or(json!({})));
                    }
                }
            }
            "ping" => {
                if let Some(id) = id {
                    send(
                        &out_lock,
                        &json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
                    );
                }
            }
            "hook/run" => {
                let params = val.get("params").cloned().unwrap_or_else(|| json!({}));
                if let Some(path) = &log_path {
                    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
                        let _ = writeln!(f, "{params}");
                    }
                }
                if let Some(path) = &signal_path {
                    let _ = std::fs::write(path, "entered");
                }
                let event_name = params
                    .get("event")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let matched = only_event
                    .as_deref()
                    .is_none_or(|target| target == event_name);
                let result = if matched {
                    match decision.as_str() {
                        "block" => json!({
                            "decision": "block",
                            "message": message.clone().unwrap_or_else(|| "blocked by test hook".into())
                        }),
                        "annotate" => json!({
                            "decision": "annotate",
                            "message": message.clone().unwrap_or_else(|| "annotated by test hook".into())
                        }),
                        _ => json!({ "decision": "allow" }),
                    }
                } else {
                    json!({ "decision": "allow" })
                };
                if let Some(id) = id {
                    if delay_hook_ms > 0 {
                        inflight_cancel.store(false, Ordering::SeqCst);
                        let out_lock = out_lock.clone();
                        let cancelled = inflight_cancel.clone();
                        std::thread::spawn(move || {
                            let step = Duration::from_millis(25);
                            let mut waited = 0u64;
                            while waited < delay_hook_ms {
                                if cancelled.load(Ordering::SeqCst) {
                                    send(
                                        &out_lock,
                                        &json!({
                                            "jsonrpc": "2.0",
                                            "id": id,
                                            "error": { "code": -32800, "message": "cancelled" }
                                        }),
                                    );
                                    return;
                                }
                                std::thread::sleep(step);
                                waited += 25;
                            }
                            send(
                                &out_lock,
                                &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                            );
                        });
                    } else {
                        send(
                            &out_lock,
                            &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                        );
                    }
                }
            }
            "observer/judge" => {
                if observer_crash {
                    std::process::exit(3);
                }
                let params = val.get("params").cloned().unwrap_or_else(|| json!({}));
                if let Some(path) = &observer_log {
                    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
                        let _ = writeln!(f, "{params}");
                    }
                }
                let signatures: Vec<Value> = observer_code
                    .iter()
                    .map(|code| json!({ "code": code, "detail": "fake observer signature" }))
                    .collect();
                let result = json!({
                    "verdict": observer_verdict.clone().unwrap_or_else(|| "success".into()),
                    "signatures": signatures,
                    "score": 0.5,
                    "notes": observer_notes.clone(),
                });
                if let Some(id) = id {
                    send(
                        &out_lock,
                        &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                    );
                }
            }
            "shutdown" => {
                if let Some(id) = id {
                    send(
                        &out_lock,
                        &json!({ "jsonrpc": "2.0", "id": id, "result": null }),
                    );
                }
            }
            "exit" => break,
            _ => {
                if let Some(id) = id {
                    send(
                        &out_lock,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": { "code": -32601, "message": format!("unknown method: {method}") }
                        }),
                    );
                }
            }
        }
    }
}
