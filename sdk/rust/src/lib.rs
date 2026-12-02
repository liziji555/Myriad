//! Zero-dependency Rust SDK for Myriad Plugin Protocol v1.0.

pub mod generated;
pub mod json;
pub mod mcp;
pub mod runtime;

pub use generated::*;
pub use json::{FromJson, JsonNumber, JsonObject, JsonValue, ToJson};
pub use mcp::{McpAnnotations, McpServer};
pub use runtime::{CancelToken, HostClient, PluginContext, PluginRpcError, PluginServer};

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Cursor, Write};
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct MemWriter(Arc<Mutex<Vec<u8>>>);

    impl Write for MemWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn json_roundtrip_escapes_unicode_and_numbers() {
        let src = r#"{"a":1,"b":-2.5,"c":"hi\n\"world\"","d":[true,null,{}]}"#;
        let v = JsonValue::parse(src).unwrap();
        let rt = JsonValue::parse(&v.to_json_string()).unwrap();
        assert_eq!(v, rt);
    }

    #[test]
    fn plugin_server_handshake_hook_and_validation() {
        let srv = PluginServer::new("rs-test", "0.1.0").on_hook(
            vec![HookEvent::PreToolUse],
            |params, _ctx| {
                Ok(HookRunResult {
                    decision: HookDecision::Annotate,
                    message: Some(format!("hook:{}", params.event.as_str())),
                })
            },
        );

        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocol":"1.0","host":{"name":"myriad","version":"1.2.2"},"data_dir":"/tmp/rs"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"ping","params":{}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"hook/run","params":{}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":4,"method":"hook/run","params":{"event":"pre_tool_use"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":5,"method":"shutdown","params":{}}"#,
            "\n"
        );
        let out_buf = Arc::new(Mutex::new(Vec::new()));
        let err_buf = Arc::new(Mutex::new(Vec::new()));
        srv.serve_io(
            Cursor::new(input.as_bytes()),
            Box::new(MemWriter(out_buf.clone())),
            Box::new(MemWriter(err_buf)),
        )
        .unwrap();

        let text = String::from_utf8(out_buf.lock().unwrap().clone()).unwrap();
        let frames: Vec<JsonValue> = text.lines().map(|l| JsonValue::parse(l).unwrap()).collect();
        assert_eq!(frames.len(), 5);
        let by_id = |target: i64| {
            frames
                .iter()
                .find(|f| f.as_object().and_then(|o| o.get("id")) == Some(&JsonValue::from(target)))
                .unwrap_or_else(|| panic!("missing response for id {target}"))
                .as_object()
                .unwrap()
        };
        assert_eq!(
            by_id(1)["result"].as_object().unwrap()["plugin"]
                .as_object()
                .unwrap()["name"],
            JsonValue::String("rs-test".into())
        );
        assert_eq!(by_id(2)["id"], JsonValue::from(2i64));
        assert_eq!(
            by_id(3)["error"].as_object().unwrap()["code"],
            JsonValue::from(error_code::INVALID_PARAMS as i64)
        );
        let hook_res = by_id(4)["result"].as_object().unwrap();
        assert_eq!(hook_res["decision"], JsonValue::String("annotate".into()));
        assert_eq!(
            hook_res["message"],
            JsonValue::String("hook:pre_tool_use".into())
        );
        assert_eq!(by_id(5)["result"], JsonValue::Null);
    }

    #[test]
    fn mcp_server_lists_and_calls_tool() {
        let mut schema = JsonObject::new();
        schema.insert("type".into(), "object".into());
        let mcp = McpServer::new("rs-mcp", "0.1.0").add_tool(
            "echo",
            "echo text",
            JsonValue::Object(schema),
            None,
            |args| {
                Ok(format!(
                    "rs:{}",
                    args.get("text").and_then(JsonValue::as_str).unwrap_or("")
                ))
            },
        );
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"echo","arguments":{"text":"hi"}}}"#,
            "\n"
        );
        let out_buf = Arc::new(Mutex::new(Vec::new()));
        let err_buf = Arc::new(Mutex::new(Vec::new()));
        mcp.serve_io(
            BufReader::new(Cursor::new(input.as_bytes())),
            Box::new(MemWriter(out_buf.clone())),
            Box::new(MemWriter(err_buf)),
        )
        .unwrap();
        let text = String::from_utf8(out_buf.lock().unwrap().clone()).unwrap();
        let lines: Vec<String> = BufReader::new(Cursor::new(text.as_bytes()))
            .lines()
            .map(Result::unwrap)
            .collect();
        assert_eq!(lines.len(), 3);
        let call = JsonValue::parse(&lines[2]).unwrap();
        let content = call.as_object().unwrap()["result"].as_object().unwrap()["content"]
            .as_array()
            .unwrap();
        assert_eq!(
            content[0].as_object().unwrap()["text"],
            JsonValue::String("rs:hi".into())
        );
    }

    #[test]
    fn large_multibyte_json_string_parses_linearly() {
        let chunk = "你好Myriad🚀";
        let repeat = (256 * 1024) / chunk.len();
        let big = chunk.repeat(repeat);
        let obj = JsonValue::Object(
            [("payload".to_string(), JsonValue::String(big.clone()))]
                .into_iter()
                .collect(),
        );
        let serialized = obj.to_json_string();
        let started = std::time::Instant::now();
        let parsed = JsonValue::parse(&serialized).unwrap();
        let elapsed = started.elapsed();
        assert_eq!(
            parsed.as_object().unwrap()["payload"],
            JsonValue::String(big)
        );
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "256 KiB UTF-8 string parse took too long: {elapsed:?}"
        );
    }

    #[test]
    fn many_sequential_requests_reap_workers_cleanly() {
        let srv = PluginServer::new("rs-seq", "0.1.0").on_hook(
            vec![HookEvent::PreToolUse],
            |_params, _ctx| {
                Ok(HookRunResult {
                    decision: HookDecision::Allow,
                    message: None,
                })
            },
        );
        let mut input = String::new();
        input.push_str(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocol":"1.0","host":{"name":"myriad","version":"1.2.2"},"data_dir":"/tmp/rs"}}"#,
        );
        input.push('\n');
        input.push_str(r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#);
        input.push('\n');
        for i in 2..=121 {
            input.push_str(&format!(
                r#"{{"jsonrpc":"2.0","id":{i},"method":"hook/run","params":{{"event":"pre_tool_use"}}}}"#
            ));
            input.push('\n');
        }
        input.push_str(r#"{"jsonrpc":"2.0","id":999,"method":"shutdown","params":{}}"#);
        input.push('\n');

        let out_buf = Arc::new(Mutex::new(Vec::new()));
        let err_buf = Arc::new(Mutex::new(Vec::new()));
        srv.serve_io(
            Cursor::new(input.as_bytes()),
            Box::new(MemWriter(out_buf.clone())),
            Box::new(MemWriter(err_buf)),
        )
        .unwrap();
        let text = String::from_utf8(out_buf.lock().unwrap().clone()).unwrap();
        assert_eq!(text.lines().count(), 122);
    }

    struct ChannelReader {
        rx: std::sync::mpsc::Receiver<Vec<u8>>,
        buf: Vec<u8>,
        pos: usize,
    }

    impl std::io::Read for ChannelReader {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            while self.pos >= self.buf.len() {
                match self.rx.recv() {
                    Ok(chunk) if !chunk.is_empty() => {
                        self.buf = chunk;
                        self.pos = 0;
                    }
                    Ok(_) | Err(_) => return Ok(0),
                }
            }
            let n = (self.buf.len() - self.pos).min(out.len());
            out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    #[derive(Clone)]
    struct ChannelWriter(std::sync::mpsc::Sender<String>);

    impl Write for ChannelWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let s = String::from_utf8_lossy(buf).into_owned();
            let _ = self.0.send(s);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn shutdown_waits_without_blocking_pending_host_callback_reply() {
        let srv = PluginServer::new("rs-cb-shutdown", "0.1.0").on_hook(
            vec![HookEvent::PreToolUse],
            |_params, ctx| {
                let cfg = ctx.host.get_config(Some("greeting"))?;
                let greeting = cfg
                    .config
                    .get("greeting")
                    .and_then(JsonValue::as_str)
                    .unwrap_or("missing")
                    .to_string();
                Ok(HookRunResult {
                    decision: HookDecision::Annotate,
                    message: Some(greeting),
                })
            },
        );

        let (in_tx, in_rx) = std::sync::mpsc::channel::<Vec<u8>>();
        let (out_tx, out_rx) = std::sync::mpsc::channel::<String>();
        let err_buf = Arc::new(Mutex::new(Vec::new()));

        let srv_handle = std::thread::spawn(move || {
            srv.serve_io(
                BufReader::new(ChannelReader {
                    rx: in_rx,
                    buf: Vec::new(),
                    pos: 0,
                }),
                Box::new(ChannelWriter(out_tx)),
                Box::new(MemWriter(err_buf)),
            )
            .unwrap();
        });

        let mut acc = String::new();
        let mut recv_frame = || -> JsonValue {
            loop {
                if let Some(pos) = acc.find('\n') {
                    let frame_str = acc[..pos].trim().to_string();
                    acc.drain(..=pos);
                    if !frame_str.is_empty() {
                        return JsonValue::parse(&frame_str).unwrap();
                    }
                }
                let chunk = out_rx
                    .recv_timeout(std::time::Duration::from_secs(3))
                    .expect("expected plugin output frame");
                acc.push_str(&chunk);
            }
        };

        in_tx
            .send(
                concat!(
                    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocol":"1.0","host":{"name":"myriad","version":"1.2.2"},"data_dir":"/tmp/rs"}}"#,
                    "\n",
                    r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#,
                    "\n",
                )
                .as_bytes()
                .to_vec(),
            )
            .unwrap();
        assert_eq!(
            recv_frame().as_object().unwrap()["id"],
            JsonValue::from(1i64)
        );

        // Dispatch hook/run, wait for its host/config/get request, then send shutdown BEFORE answering callback!
        in_tx
            .send(
                b"{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"hook/run\",\"params\":{\"event\":\"pre_tool_use\"}}\n"
                    .to_vec(),
            )
            .unwrap();
        let cb_req = recv_frame();
        let cb_obj = cb_req.as_object().unwrap();
        assert_eq!(
            cb_obj["method"],
            JsonValue::String("host/config/get".into())
        );
        let cb_id = cb_obj["id"].clone();

        in_tx
            .send(
                b"{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"shutdown\",\"params\":{}}\n".to_vec(),
            )
            .unwrap();

        // Now reply to the callback after shutdown has already been received by the plugin.
        let cb_reply = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{\"config\":{{\"greeting\":\"from-callback\"}}}}}}\n",
            cb_id.to_json_string()
        );
        in_tx.send(cb_reply.into_bytes()).unwrap();

        let f1 = recv_frame();
        let f2 = recv_frame();
        let by_id = [f1, f2];
        let hook_res = by_id
            .iter()
            .find(|f| f.as_object().unwrap().get("id") == Some(&JsonValue::from(2i64)))
            .unwrap()
            .as_object()
            .unwrap()["result"]
            .as_object()
            .unwrap();
        assert_eq!(
            hook_res["message"],
            JsonValue::String("from-callback".into())
        );
        let shutdown_res = by_id
            .iter()
            .find(|f| f.as_object().unwrap().get("id") == Some(&JsonValue::from(3i64)))
            .unwrap()
            .as_object()
            .unwrap()["result"]
            .clone();
        assert_eq!(shutdown_res, JsonValue::Null);

        drop(in_tx);
        srv_handle.join().unwrap();
    }
}
