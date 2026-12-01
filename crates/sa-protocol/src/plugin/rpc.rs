//! JSON-RPC 2.0 传输信封、标准与 Myriad 扩展错误码以及产物句柄（02 插件协议 第 2、5、7.3 节）。

use schemars::{json_schema, JsonSchema, Schema, SchemaGenerator};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use std::borrow::Cow;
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

/// JSON-RPC 2.0 请求消息（带 `id`，需要响应）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JsonRpcRequest {
    pub jsonrpc: String,
    pub id: JsonRpcId,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl<'de> Deserialize<'de> for JsonRpcRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut map = Map::<String, Value>::deserialize(deserializer)?;
        let jsonrpc = take_jsonrpc_2_0(&mut map)?;
        let id_val = map
            .remove("id")
            .ok_or_else(|| D::Error::missing_field("id"))?;
        let id: JsonRpcId = serde_json::from_value(id_val).map_err(D::Error::custom)?;
        let method_val = map
            .remove("method")
            .ok_or_else(|| D::Error::missing_field("method"))?;
        let method: String = serde_json::from_value(method_val).map_err(D::Error::custom)?;
        let params = map.remove("params");
        Ok(Self {
            jsonrpc,
            id,
            method,
            params,
        })
    }
}

impl JsonSchema for JsonRpcRequest {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("JsonRpcRequest")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let id_schema = generator.subschema_for::<JsonRpcId>();
        json_schema!({
            "type": "object",
            "description": "JSON-RPC 2.0 请求消息（带 id，需要响应）。",
            "properties": {
                "jsonrpc": { "type": "string", "const": "2.0" },
                "id": id_schema,
                "method": { "type": "string" },
                "params": true
            },
            "required": ["jsonrpc", "id", "method"]
        })
    }
}

/// JSON-RPC 2.0 通知消息（严禁包含 `id` 字段，但仍允许无关的未来扩展字段）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JsonRpcNotification {
    pub jsonrpc: String,
    pub method: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl<'de> Deserialize<'de> for JsonRpcNotification {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut map = Map::<String, Value>::deserialize(deserializer)?;
        if map.contains_key("id") {
            return Err(D::Error::custom(
                "JSON-RPC notification must not contain 'id'",
            ));
        }
        let jsonrpc = take_jsonrpc_2_0(&mut map)?;
        let method_val = map
            .remove("method")
            .ok_or_else(|| D::Error::missing_field("method"))?;
        let method: String = serde_json::from_value(method_val).map_err(D::Error::custom)?;
        let params = map.remove("params");
        Ok(Self {
            jsonrpc,
            method,
            params,
        })
    }
}

impl JsonSchema for JsonRpcNotification {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("JsonRpcNotification")
    }

    fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
        json_schema!({
            "type": "object",
            "description": "JSON-RPC 2.0 通知消息（无 id，无需响应；显式拒绝 id 字段但允许其他扩展字段）。",
            "properties": {
                "jsonrpc": { "type": "string", "const": "2.0" },
                "method": { "type": "string" },
                "params": true
            },
            "required": ["jsonrpc", "method"],
            "not": { "required": ["id"] }
        })
    }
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

/// JSON-RPC 2.0 成功响应：`result` 为必填（允许显式 `null`，如 `shutdown` 的返回），且不得同时含 `error`。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JsonRpcSuccessResponse {
    pub jsonrpc: String,
    pub id: JsonRpcId,
    pub result: Value,
}

impl<'de> Deserialize<'de> for JsonRpcSuccessResponse {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut map = Map::<String, Value>::deserialize(deserializer)?;
        if map.contains_key("error") {
            return Err(D::Error::custom(
                "JSON-RPC success response must not contain 'error'",
            ));
        }
        let jsonrpc = take_jsonrpc_2_0(&mut map)?;
        let id_val = map
            .remove("id")
            .ok_or_else(|| D::Error::missing_field("id"))?;
        let id: JsonRpcId = serde_json::from_value(id_val).map_err(D::Error::custom)?;
        let result = map
            .remove("result")
            .ok_or_else(|| D::Error::missing_field("result"))?;
        Ok(Self {
            jsonrpc,
            id,
            result,
        })
    }
}

impl JsonSchema for JsonRpcSuccessResponse {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("JsonRpcSuccessResponse")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let id_schema = generator.subschema_for::<JsonRpcId>();
        json_schema!({
            "type": "object",
            "description": "JSON-RPC 2.0 成功响应（result 必填且可为 null，如 shutdown 回复；不得含 error）。",
            "properties": {
                "jsonrpc": { "type": "string", "const": "2.0" },
                "id": id_schema,
                "result": true
            },
            "required": ["jsonrpc", "id", "result"],
            "not": { "required": ["error"] }
        })
    }
}

/// JSON-RPC 2.0 错误响应：`id` 键必填（无法识别请求 ID 时为显式 `null`），`error` 必填，且不得同时含 `result`。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct JsonRpcErrorResponse {
    pub jsonrpc: String,
    pub id: Option<JsonRpcId>,
    pub error: JsonRpcError,
}

impl<'de> Deserialize<'de> for JsonRpcErrorResponse {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut map = Map::<String, Value>::deserialize(deserializer)?;
        if map.contains_key("result") {
            return Err(D::Error::custom(
                "JSON-RPC error response must not contain 'result'",
            ));
        }
        let jsonrpc = take_jsonrpc_2_0(&mut map)?;
        let id_val = map
            .remove("id")
            .ok_or_else(|| D::Error::missing_field("id"))?;
        let id: Option<JsonRpcId> = if id_val.is_null() {
            None
        } else {
            Some(serde_json::from_value(id_val).map_err(D::Error::custom)?)
        };
        let err_val = map
            .remove("error")
            .ok_or_else(|| D::Error::missing_field("error"))?;
        let error: JsonRpcError = serde_json::from_value(err_val).map_err(D::Error::custom)?;
        Ok(Self { jsonrpc, id, error })
    }
}

impl JsonSchema for JsonRpcErrorResponse {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("JsonRpcErrorResponse")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let id_schema = generator.subschema_for::<JsonRpcId>();
        let err_schema = generator.subschema_for::<JsonRpcError>();
        json_schema!({
            "type": "object",
            "description": "JSON-RPC 2.0 错误响应（id 键必填且未知请求时可为 null，error 必填，不得含 result）。",
            "properties": {
                "jsonrpc": { "type": "string", "const": "2.0" },
                "id": {
                    "oneOf": [
                        id_schema,
                        { "type": "null" }
                    ]
                },
                "error": err_schema
            },
            "required": ["jsonrpc", "id", "error"],
            "not": { "required": ["result"] }
        })
    }
}

/// JSON-RPC 2.0 响应消息：互斥的成功或错误二选一（严格拒绝无结果、缺 `id` 或同时带 `result` 与 `error` 的畸形回复）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum JsonRpcResponse {
    Success(JsonRpcSuccessResponse),
    Error(JsonRpcErrorResponse),
}

impl JsonRpcResponse {
    pub fn success(id: JsonRpcId, result: Value) -> Self {
        Self::Success(JsonRpcSuccessResponse {
            jsonrpc: JSONRPC_VERSION.into(),
            id,
            result,
        })
    }

    pub fn error(id: Option<JsonRpcId>, error: JsonRpcError) -> Self {
        Self::Error(JsonRpcErrorResponse {
            jsonrpc: JSONRPC_VERSION.into(),
            id,
            error,
        })
    }

    pub fn id(&self) -> Option<&JsonRpcId> {
        match self {
            Self::Success(s) => Some(&s.id),
            Self::Error(e) => e.id.as_ref(),
        }
    }

    pub fn result(&self) -> Option<&Value> {
        match self {
            Self::Success(s) => Some(&s.result),
            Self::Error(_) => None,
        }
    }

    pub fn error_obj(&self) -> Option<&JsonRpcError> {
        match self {
            Self::Success(_) => None,
            Self::Error(e) => Some(&e.error),
        }
    }
}

impl<'de> Deserialize<'de> for JsonRpcResponse {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let Some(obj) = value.as_object() else {
            return Err(D::Error::custom("JSON-RPC response must be an object"));
        };
        let has_result = obj.contains_key("result");
        let has_error = obj.contains_key("error");
        match (has_result, has_error) {
            (true, false) => serde_json::from_value(value)
                .map(Self::Success)
                .map_err(D::Error::custom),
            (false, true) => serde_json::from_value(value)
                .map(Self::Error)
                .map_err(D::Error::custom),
            (true, true) => Err(D::Error::custom(
                "JSON-RPC response must not contain both 'result' and 'error'",
            )),
            (false, false) => Err(D::Error::custom(
                "JSON-RPC response must contain either 'result' or 'error'",
            )),
        }
    }
}

impl JsonSchema for JsonRpcResponse {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("JsonRpcResponse")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let ok_schema = generator.subschema_for::<JsonRpcSuccessResponse>();
        let err_schema = generator.subschema_for::<JsonRpcErrorResponse>();
        json_schema!({
            "description": "JSON-RPC 2.0 响应消息：互斥的成功响应（含 result，可为 null）或错误响应（含 error）。",
            "oneOf": [ok_schema, err_schema]
        })
    }
}

fn take_jsonrpc_2_0<E: serde::de::Error>(map: &mut Map<String, Value>) -> Result<String, E> {
    let val = map
        .remove("jsonrpc")
        .ok_or_else(|| E::missing_field("jsonrpc"))?;
    let s: String = serde_json::from_value(val).map_err(E::custom)?;
    if s != JSONRPC_VERSION {
        return Err(E::custom(format!(
            "expected jsonrpc version '2.0', got '{s}'"
        )));
    }
    Ok(s)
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
