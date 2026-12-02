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
}
