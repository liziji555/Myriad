//! Minimal standard MCP 2025-06-18 stdio tool server for Rust plugins.

use crate::generated::error_code;
use crate::json::{FromJson, JsonObject, JsonValue, ToJson};
use crate::runtime::{PluginRpcError, RpcPeer};
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct McpAnnotations {
    pub read_only_hint: Option<bool>,
    pub destructive_hint: Option<bool>,
    pub idempotent_hint: Option<bool>,
    pub open_world_hint: Option<bool>,
}

impl ToJson for McpAnnotations {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(v) = self.read_only_hint {
            obj.insert("readOnlyHint".into(), v.to_json());
        }
        if let Some(v) = self.destructive_hint {
            obj.insert("destructiveHint".into(), v.to_json());
        }
        if let Some(v) = self.idempotent_hint {
            obj.insert("idempotentHint".into(), v.to_json());
        }
        if let Some(v) = self.open_world_hint {
            obj.insert("openWorldHint".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

type ToolHandler = Arc<dyn Fn(&JsonObject) -> Result<String, String> + Send + Sync>;

struct RegisteredTool {
    name: String,
    description: String,
    input_schema: JsonValue,
    annotations: Option<McpAnnotations>,
    handler: ToolHandler,
}

pub struct McpServer {
    name: String,
    version: String,
    tools: Vec<RegisteredTool>,
    index: HashMap<String, usize>,
}

impl McpServer {
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: version.into(),
            tools: Vec::new(),
            index: HashMap::new(),
        }
    }

    pub fn add_tool<F>(
        mut self,
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema: JsonValue,
        annotations: Option<McpAnnotations>,
        handler: F,
    ) -> Self
    where
        F: Fn(&JsonObject) -> Result<String, String> + Send + Sync + 'static,
    {
        let name = name.into();
        let idx = self.tools.len();
        self.tools.push(RegisteredTool {
            name: name.clone(),
            description: description.into(),
            input_schema,
            annotations,
            handler: Arc::new(handler),
        });
        self.index.insert(name, idx);
        self
    }

    pub fn serve(self) -> io::Result<()> {
        let stdin = io::stdin();
        let reader = stdin.lock();
        self.serve_io(reader, Box::new(io::stdout()), Box::new(io::stderr()))
    }

    pub fn serve_io<R: BufRead>(
        self,
        mut reader: R,
        stdout: Box<dyn Write + Send>,
        stderr: Box<dyn Write + Send>,
    ) -> io::Result<()> {
        let peer = RpcPeer::new(self.name.clone(), stdout, stderr);
        let mut line = String::new();

        loop {
            line.clear();
            let read = reader.read_line(&mut line)?;
            if read == 0 {
                break;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(parsed) = JsonValue::parse(trimmed) else {
                peer.send_error(
                    None,
                    &PluginRpcError::new(error_code::PARSE_ERROR, "parse error"),
                );
                continue;
            };
            let Some(obj) = parsed.as_object() else {
                continue;
            };
            let Some(method) = obj.get("method").and_then(JsonValue::as_str) else {
                continue;
            };
            let Some(raw_id) = obj.get("id") else {
                continue;
            };
            let Ok(req_id) = crate::generated::JsonRpcId::from_json(raw_id) else {
                continue;
            };
            let params = obj.get("params").and_then(JsonValue::as_object);

            match method {
                "initialize" => {
                    let protocol = params
                        .and_then(|p| p.get("protocolVersion"))
                        .and_then(JsonValue::as_str)
                        .unwrap_or("2025-06-18");
                    let mut server_info = JsonObject::new();
                    server_info.insert("name".into(), self.name.clone().into());
                    server_info.insert("version".into(), self.version.clone().into());
                    let mut caps = JsonObject::new();
                    caps.insert("tools".into(), JsonValue::object());
                    let mut res = JsonObject::new();
                    res.insert("protocolVersion".into(), protocol.into());
                    res.insert("capabilities".into(), JsonValue::Object(caps));
                    res.insert("serverInfo".into(), JsonValue::Object(server_info));
                    peer.send_result(&req_id, JsonValue::Object(res));
                }
                "ping" => {
                    peer.send_result(&req_id, JsonValue::object());
                }
                "tools/list" => {
                    let list = self
                        .tools
                        .iter()
                        .map(|t| {
                            let mut item = JsonObject::new();
                            item.insert("name".into(), t.name.clone().into());
                            item.insert("description".into(), t.description.clone().into());
                            item.insert("inputSchema".into(), t.input_schema.clone());
                            if let Some(ref ann) = t.annotations {
                                item.insert("annotations".into(), ann.to_json());
                            }
                            JsonValue::Object(item)
                        })
                        .collect();
                    let mut res = JsonObject::new();
                    res.insert("tools".into(), JsonValue::Array(list));
                    peer.send_result(&req_id, JsonValue::Object(res));
                }
                "tools/call" => {
                    let name = params
                        .and_then(|p| p.get("name"))
                        .and_then(JsonValue::as_str)
                        .unwrap_or("");
                    let Some(&idx) = self.index.get(name) else {
                        peer.send_error(
                            Some(&req_id),
                            &PluginRpcError::new(
                                error_code::INVALID_PARAMS,
                                format!("unknown tool: {name}"),
                            ),
                        );
                        continue;
                    };
                    let empty = JsonObject::new();
                    let args = params
                        .and_then(|p| p.get("arguments"))
                        .and_then(JsonValue::as_object)
                        .unwrap_or(&empty);
                    let mut content_item = JsonObject::new();
                    content_item.insert("type".into(), "text".into());
                    let is_err = match (self.tools[idx].handler)(args) {
                        Ok(text) => {
                            content_item.insert("text".into(), text.into());
                            false
                        }
                        Err(msg) => {
                            content_item.insert("text".into(), msg.into());
                            true
                        }
                    };
                    let mut res = JsonObject::new();
                    res.insert(
                        "content".into(),
                        JsonValue::Array(vec![JsonValue::Object(content_item)]),
                    );
                    res.insert("isError".into(), JsonValue::Bool(is_err));
                    peer.send_result(&req_id, JsonValue::Object(res));
                }
                _ => {
                    peer.send_error(
                        Some(&req_id),
                        &PluginRpcError::new(
                            error_code::METHOD_NOT_FOUND,
                            format!("method not found: {method}"),
                        ),
                    );
                }
            }
        }
        Ok(())
    }
}
