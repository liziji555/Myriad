//! JSON-RPC 2.0 传输信封、标准与 Myriad 扩展错误码以及产物句柄（02 插件协议 第 2、5、7.3 节）。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// JSON-RPC 2.0 协议版本号固定值。
pub const JSONRPC_VERSION: &str = "2.0";

/// JSON-RPC 2.0 标准错误码 + Myriad 插件协议扩展错误码（02 插件协议 第 5 节）。
pub mod error_code {
    pub const PARSE_ERROR: i32 = -32700;
    pub const INVALID_REQUEST: i32 = -32600;
    pub const METHOD_NOT_FOUND: i32 = -32601;
    pub const INVALID_PARAMS: i32 = -32602;
    pub const INTERNAL_ERROR: i32 = -32603;

    /// 没有权限。
    pub const PERMISSION_DENIED: i32 = -32001;
    /// 超时。
    pub const TIMEOUT: i32 = -32002;
    /// 协议版本或能力不支持。
    pub const UNSUPPORTED_PROTOCOL_OR_CAPABILITY: i32 = -32003;
    /// 单条消息超过 4 MiB 上限。
    pub const MESSAGE_TOO_LARGE: i32 = -32004;
    /// 预算不足。
    pub const BUDGET_EXCEEDED: i32 = -32005;
    /// 依赖的能力不可用。
    pub const DEPENDENCY_UNAVAILABLE: i32 = -32006;
    /// 对方正在关闭。
    pub const SHUTTING_DOWN: i32 = -32010;
    /// 请求已被 `$/cancel` 取消。
    pub const CANCELLED: i32 = -32800;
}

/// JSON-RPC 请求编号：整数或字符串。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum JsonRpcId {
    Number(i64),
    String(String),
}

/// JSON-RPC 2.0 请求消息（需要响应）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: JsonRpcId,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

/// JSON-RPC 2.0 通知消息（无 `id`，无需响应）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JsonRpcNotification {
    pub jsonrpc: String,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

/// JSON-RPC 2.0 错误附加数据（02 第 5 节：可带 `retry_after_ms` 供核心退避）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PluginErrorData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// JSON-RPC 2.0 错误对象。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JsonRpcError {
    pub code: i32,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<PluginErrorData>,
}

/// JSON-RPC 2.0 响应消息（`result` 与 `error` 二选一）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Option<JsonRpcId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcError>,
}

/// 产物句柄（02 第 7.3 节）：大于 256 KiB 的内容通过句柄引用，接收方用 `host/artifact/get` 分段读取。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactHandle {
    pub artifact: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
}

/// `common.schema.json` 聚合根类型，确保公共信封与产物句柄全部进入 Schema 校验。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CommonSchemaBundle {
    pub request: JsonRpcRequest,
    pub notification: JsonRpcNotification,
    pub response: JsonRpcResponse,
    pub error: JsonRpcError,
    pub error_data: PluginErrorData,
    pub artifact_handle: ArtifactHandle,
}
