// DO NOT EDIT — generated from protocol/plugin/v1/*.schema.json by sdk/codegen/generate.mjs.
#![allow(dead_code, clippy::all)]

use crate::json::{FromJson, JsonObject, JsonValue, ToJson};
use std::collections::BTreeMap;

pub const PROTOCOL_VERSION: &str = "1.0";
pub const PROTOCOL_MAJOR: u32 = 1;
pub const PROTOCOL_MINOR: u32 = 0;
pub const MAX_MESSAGE_BYTES: usize = 4194304;
pub const ARTIFACT_HANDLE_THRESHOLD_BYTES: usize = 262144;
pub const HANDSHAKE_TIMEOUT_SECS: u64 = 10;
pub const HEARTBEAT_INTERVAL_SECS: u64 = 30;
pub const HEARTBEAT_TIMEOUT_SECS: u64 = 5;
pub const HEARTBEAT_MAX_MISSES: u32 = 3;
pub const DEFAULT_HOOK_PRIORITY: i32 = 100;
pub const DEFAULT_HOOK_TIMEOUT_SECS: u64 = 15;
pub const MAX_HOOK_TIMEOUT_SECS: u64 = 120;
pub const PLUGIN_NAME_PATTERN: &str = "^[a-z][a-z0-9-]{1,40}$";

pub mod methods {
    pub const INITIALIZE: &str = "initialize";
    pub const INITIALIZED: &str = "initialized";
    pub const SHUTDOWN: &str = "shutdown";
    pub const EXIT: &str = "exit";
    pub const PING: &str = "ping";
    pub const CANCEL: &str = "$/cancel";
    pub const PROGRESS: &str = "$/progress";
    pub const HOOK_RUN: &str = "hook/run";
    pub const OBSERVER_JUDGE: &str = "observer/judge";
    pub const CHANNEL_SEND: &str = "channel/send";
    pub const CHANNEL_RECEIVE: &str = "channel/receive";
    pub const CHANNEL_STATUS: &str = "channel/status";
    pub const MODEL_LIST: &str = "model/list";
    pub const MODEL_COMPLETE: &str = "model/complete";
    pub const MEMORY_PUT: &str = "memory/put";
    pub const MEMORY_QUERY: &str = "memory/query";
    pub const MEMORY_DELETE: &str = "memory/delete";
    pub const CARD_SHOW: &str = "card/show";
    pub const CARD_UPDATE: &str = "card/update";
    pub const HOST_NOTIFY: &str = "host/notify";
    pub const HOST_ARTIFACT_GET: &str = "host/artifact/get";
    pub const HOST_ARTIFACT_PUT: &str = "host/artifact/put";
    pub const HOST_TRACE_QUERY: &str = "host/trace/query";
    pub const HOST_CONFIG_GET: &str = "host/config/get";
}

pub mod error_code {
    pub const BUDGET_EXCEEDED: i32 = -32005;
    pub const CANCELLED: i32 = -32800;
    pub const DEPENDENCY_UNAVAILABLE: i32 = -32006;
    pub const INTERNAL_ERROR: i32 = -32603;
    pub const INVALID_PARAMS: i32 = -32602;
    pub const INVALID_REQUEST: i32 = -32600;
    pub const MESSAGE_TOO_LARGE: i32 = -32004;
    pub const METHOD_NOT_FOUND: i32 = -32601;
    pub const PARSE_ERROR: i32 = -32700;
    pub const PERMISSION_DENIED: i32 = -32001;
    pub const SHUTTING_DOWN: i32 = -32010;
    pub const TIMEOUT: i32 = -32002;
    pub const UNSUPPORTED_PROTOCOL_OR_CAPABILITY: i32 = -32003;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum JsonRpcId {
    Number(i64),
    String(String),
}

impl ToJson for JsonRpcId {
    fn to_json(&self) -> JsonValue {
        match self {
            Self::Number(n) => JsonValue::from(*n),
            Self::String(s) => JsonValue::String(s.clone()),
        }
    }
}

impl FromJson for JsonRpcId {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        match value {
            JsonValue::Number(n) => n
                .as_i64()
                .map(Self::Number)
                .ok_or_else(|| "expected integer id".into()),
            JsonValue::String(s) => Ok(Self::String(s.clone())),
            _ => Err("expected integer or string JsonRpcId".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CardKind {
    Markdown,
    Table,
    Kv,
    Progress,
    Image,
    Other(String),
}

impl CardKind {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Markdown => "markdown",
            Self::Table => "table",
            Self::Kv => "kv",
            Self::Progress => "progress",
            Self::Image => "image",
            Self::Other(s) => s.as_str(),
        }
    }

    pub fn from_str_ext(raw: &str) -> Self {
        match raw {
            "markdown" => Self::Markdown,
            "table" => Self::Table,
            "kv" => Self::Kv,
            "progress" => Self::Progress,
            "image" => Self::Image,
            other => Self::Other(other.to_string()),
        }
    }
}

impl ToJson for CardKind {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.as_str().to_string())
    }
}

impl FromJson for CardKind {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        match value.as_str() {
            Some(s) => Ok(Self::from_str_ext(s)),
            None => Err("expected string for CardKind".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ChannelConnectionState {
    Connected,
    Reconnecting,
    Failed,
    Other(String),
}

impl ChannelConnectionState {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Connected => "connected",
            Self::Reconnecting => "reconnecting",
            Self::Failed => "failed",
            Self::Other(s) => s.as_str(),
        }
    }

    pub fn from_str_ext(raw: &str) -> Self {
        match raw {
            "connected" => Self::Connected,
            "reconnecting" => Self::Reconnecting,
            "failed" => Self::Failed,
            other => Self::Other(other.to_string()),
        }
    }
}

impl ToJson for ChannelConnectionState {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.as_str().to_string())
    }
}

impl FromJson for ChannelConnectionState {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        match value.as_str() {
            Some(s) => Ok(Self::from_str_ext(s)),
            None => Err("expected string for ChannelConnectionState".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ConfigFieldType {
    String,
    Integer,
    Number,
    Boolean,
    Array,
    Object,
    Other(String),
}

impl ConfigFieldType {
    pub fn as_str(&self) -> &str {
        match self {
            Self::String => "string",
            Self::Integer => "integer",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Array => "array",
            Self::Object => "object",
            Self::Other(s) => s.as_str(),
        }
    }

    pub fn from_str_ext(raw: &str) -> Self {
        match raw {
            "string" => Self::String,
            "integer" => Self::Integer,
            "number" => Self::Number,
            "boolean" => Self::Boolean,
            "array" => Self::Array,
            "object" => Self::Object,
            other => Self::Other(other.to_string()),
        }
    }
}

impl ToJson for ConfigFieldType {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.as_str().to_string())
    }
}

impl FromJson for ConfigFieldType {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        match value.as_str() {
            Some(s) => Ok(Self::from_str_ext(s)),
            None => Err("expected string for ConfigFieldType".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HookDecision {
    Allow,
    Block,
    Annotate,
    Other(String),
}

impl HookDecision {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Allow => "allow",
            Self::Block => "block",
            Self::Annotate => "annotate",
            Self::Other(s) => s.as_str(),
        }
    }

    pub fn from_str_ext(raw: &str) -> Self {
        match raw {
            "allow" => Self::Allow,
            "block" => Self::Block,
            "annotate" => Self::Annotate,
            other => Self::Other(other.to_string()),
        }
    }
}

impl ToJson for HookDecision {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.as_str().to_string())
    }
}

impl FromJson for HookDecision {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        match value.as_str() {
            Some(s) => Ok(Self::from_str_ext(s)),
            None => Err("expected string for HookDecision".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HookEvent {
    PreToolUse,
    PostToolUse,
    TurnEnd,
    NodeEnd,
    TaskEnd,
    PlanUpdated,
    Other(String),
}

impl HookEvent {
    pub fn as_str(&self) -> &str {
        match self {
            Self::PreToolUse => "pre_tool_use",
            Self::PostToolUse => "post_tool_use",
            Self::TurnEnd => "turn_end",
            Self::NodeEnd => "node_end",
            Self::TaskEnd => "task_end",
            Self::PlanUpdated => "plan_updated",
            Self::Other(s) => s.as_str(),
        }
    }

    pub fn from_str_ext(raw: &str) -> Self {
        match raw {
            "pre_tool_use" => Self::PreToolUse,
            "post_tool_use" => Self::PostToolUse,
            "turn_end" => Self::TurnEnd,
            "node_end" => Self::NodeEnd,
            "task_end" => Self::TaskEnd,
            "plan_updated" => Self::PlanUpdated,
            other => Self::Other(other.to_string()),
        }
    }
}

impl ToJson for HookEvent {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.as_str().to_string())
    }
}

impl FromJson for HookEvent {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        match value.as_str() {
            Some(s) => Ok(Self::from_str_ext(s)),
            None => Err("expected string for HookEvent".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HostNotifyLevel {
    Info,
    Warn,
    Error,
    Other(String),
}

impl HostNotifyLevel {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
            Self::Other(s) => s.as_str(),
        }
    }

    pub fn from_str_ext(raw: &str) -> Self {
        match raw {
            "info" => Self::Info,
            "warn" => Self::Warn,
            "error" => Self::Error,
            other => Self::Other(other.to_string()),
        }
    }
}

impl ToJson for HostNotifyLevel {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.as_str().to_string())
    }
}

impl FromJson for HostNotifyLevel {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        match value.as_str() {
            Some(s) => Ok(Self::from_str_ext(s)),
            None => Err("expected string for HostNotifyLevel".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MemoryKind {
    Strategy,
    Knowledge,
    Episode,
    Other(String),
}

impl MemoryKind {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Strategy => "strategy",
            Self::Knowledge => "knowledge",
            Self::Episode => "episode",
            Self::Other(s) => s.as_str(),
        }
    }

    pub fn from_str_ext(raw: &str) -> Self {
        match raw {
            "strategy" => Self::Strategy,
            "knowledge" => Self::Knowledge,
            "episode" => Self::Episode,
            other => Self::Other(other.to_string()),
        }
    }
}

impl ToJson for MemoryKind {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.as_str().to_string())
    }
}

impl FromJson for MemoryKind {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        match value.as_str() {
            Some(s) => Ok(Self::from_str_ext(s)),
            None => Err("expected string for MemoryKind".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ModelRole {
    System,
    User,
    Assistant,
    Tool,
    Other(String),
}

impl ModelRole {
    pub fn as_str(&self) -> &str {
        match self {
            Self::System => "system",
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
            Self::Other(s) => s.as_str(),
        }
    }

    pub fn from_str_ext(raw: &str) -> Self {
        match raw {
            "system" => Self::System,
            "user" => Self::User,
            "assistant" => Self::Assistant,
            "tool" => Self::Tool,
            other => Self::Other(other.to_string()),
        }
    }
}

impl ToJson for ModelRole {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.as_str().to_string())
    }
}

impl FromJson for ModelRole {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        match value.as_str() {
            Some(s) => Ok(Self::from_str_ext(s)),
            None => Err("expected string for ModelRole".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ModelStopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    Other(String),
}

impl ModelStopReason {
    pub fn as_str(&self) -> &str {
        match self {
            Self::EndTurn => "end_turn",
            Self::ToolUse => "tool_use",
            Self::MaxTokens => "max_tokens",
            Self::Other(s) => s.as_str(),
        }
    }

    pub fn from_str_ext(raw: &str) -> Self {
        match raw {
            "end_turn" => Self::EndTurn,
            "tool_use" => Self::ToolUse,
            "max_tokens" => Self::MaxTokens,
            other => Self::Other(other.to_string()),
        }
    }
}

impl ToJson for ModelStopReason {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.as_str().to_string())
    }
}

impl FromJson for ModelStopReason {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        match value.as_str() {
            Some(s) => Ok(Self::from_str_ext(s)),
            None => Err("expected string for ModelStopReason".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ObserverVerdict {
    Success,
    Failure,
    Partial,
    Other(String),
}

impl ObserverVerdict {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Success => "success",
            Self::Failure => "failure",
            Self::Partial => "partial",
            Self::Other(s) => s.as_str(),
        }
    }

    pub fn from_str_ext(raw: &str) -> Self {
        match raw {
            "success" => Self::Success,
            "failure" => Self::Failure,
            "partial" => Self::Partial,
            other => Self::Other(other.to_string()),
        }
    }
}

impl ToJson for ObserverVerdict {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.as_str().to_string())
    }
}

impl FromJson for ObserverVerdict {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        match value.as_str() {
            Some(s) => Ok(Self::from_str_ext(s)),
            None => Err("expected string for ObserverVerdict".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PluginOrigin {
    Human,
    Evolved,
    Other(String),
}

impl PluginOrigin {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Human => "human",
            Self::Evolved => "evolved",
            Self::Other(s) => s.as_str(),
        }
    }

    pub fn from_str_ext(raw: &str) -> Self {
        match raw {
            "human" => Self::Human,
            "evolved" => Self::Evolved,
            other => Self::Other(other.to_string()),
        }
    }
}

impl ToJson for PluginOrigin {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.as_str().to_string())
    }
}

impl FromJson for PluginOrigin {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        match value.as_str() {
            Some(s) => Ok(Self::from_str_ext(s)),
            None => Err("expected string for PluginOrigin".into()),
        }
    }
}

pub type EmptyCapability = BTreeMap<String, JsonValue>;
pub type EmptyParams = BTreeMap<String, JsonValue>;

#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactHandle {
    pub artifact: String,
    pub mime: Option<String>,
    pub size: Option<u64>,
}

impl ToJson for ArtifactHandle {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("artifact".into(), self.artifact.to_json());
        if let Some(ref v) = self.mime {
            obj.insert("mime".into(), v.to_json());
        }
        if let Some(ref v) = self.size {
            obj.insert("size".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for ArtifactHandle {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ArtifactHandle".to_string())?;
        let artifact = {
            let raw = obj
                .get("artifact")
                .ok_or_else(|| "missing required field 'artifact' in ArtifactHandle".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'artifact' in ArtifactHandle: {e}"))?
        };
        let mime = match obj.get("mime") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'mime' in ArtifactHandle: {e}"))?,
            ),
        };
        let size = match obj.get("size") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'size' in ArtifactHandle: {e}"))?,
            ),
        };
        Ok(Self {
            artifact,
            mime,
            size,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArtifactPermission {
    pub read: Option<bool>,
}

impl ToJson for ArtifactPermission {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.read {
            obj.insert("read".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for ArtifactPermission {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ArtifactPermission".to_string())?;
        let read = match obj.get("read") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'read' in ArtifactPermission: {e}"))?,
            ),
        };
        Ok(Self { read })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CancelNotification {
    pub id: JsonRpcId,
}

impl ToJson for CancelNotification {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("id".into(), self.id.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for CancelNotification {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for CancelNotification".to_string())?;
        let id = {
            let raw = obj
                .get("id")
                .ok_or_else(|| "missing required field 'id' in CancelNotification".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'id' in CancelNotification: {e}"))?
        };
        Ok(Self { id })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardShowParams {
    pub data: JsonValue,
    pub kind: CardKind,
    pub room: Option<String>,
    pub title: String,
}

impl ToJson for CardShowParams {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("data".into(), self.data.to_json());
        obj.insert("kind".into(), self.kind.to_json());
        if let Some(ref v) = self.room {
            obj.insert("room".into(), v.to_json());
        }
        obj.insert("title".into(), self.title.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for CardShowParams {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for CardShowParams".to_string())?;
        let data = {
            let raw = obj
                .get("data")
                .ok_or_else(|| "missing required field 'data' in CardShowParams".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'data' in CardShowParams: {e}"))?
        };
        let kind = {
            let raw = obj
                .get("kind")
                .ok_or_else(|| "missing required field 'kind' in CardShowParams".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'kind' in CardShowParams: {e}"))?
        };
        let room = match obj.get("room") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'room' in CardShowParams: {e}"))?,
            ),
        };
        let title = {
            let raw = obj
                .get("title")
                .ok_or_else(|| "missing required field 'title' in CardShowParams".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'title' in CardShowParams: {e}"))?
        };
        Ok(Self {
            data,
            kind,
            room,
            title,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardShowResult {
    pub card: String,
}

impl ToJson for CardShowResult {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("card".into(), self.card.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for CardShowResult {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for CardShowResult".to_string())?;
        let card = {
            let raw = obj
                .get("card")
                .ok_or_else(|| "missing required field 'card' in CardShowResult".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'card' in CardShowResult: {e}"))?
        };
        Ok(Self { card })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CardUpdateParams {
    pub card: String,
    pub data: JsonValue,
}

impl ToJson for CardUpdateParams {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("card".into(), self.card.to_json());
        obj.insert("data".into(), self.data.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for CardUpdateParams {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for CardUpdateParams".to_string())?;
        let card = {
            let raw = obj
                .get("card")
                .ok_or_else(|| "missing required field 'card' in CardUpdateParams".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'card' in CardUpdateParams: {e}"))?
        };
        let data = {
            let raw = obj
                .get("data")
                .ok_or_else(|| "missing required field 'data' in CardUpdateParams".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'data' in CardUpdateParams: {e}"))?
        };
        Ok(Self { card, data })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChannelReceiveNotification {
    pub attachments: Vec<ArtifactHandle>,
    pub conversation: String,
    pub sender: ChannelSender,
    pub text: String,
}

impl ToJson for ChannelReceiveNotification {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("attachments".into(), self.attachments.to_json());
        obj.insert("conversation".into(), self.conversation.to_json());
        obj.insert("sender".into(), self.sender.to_json());
        obj.insert("text".into(), self.text.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ChannelReceiveNotification {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ChannelReceiveNotification".to_string())?;
        let attachments = match obj.get("attachments") {
            None | Some(JsonValue::Null) => Vec::new(),
            Some(raw) => FromJson::from_json(raw).map_err(|e| {
                format!("invalid field 'attachments' in ChannelReceiveNotification: {e}")
            })?,
        };
        let conversation = {
            let raw = obj.get("conversation").ok_or_else(|| {
                "missing required field 'conversation' in ChannelReceiveNotification".to_string()
            })?;
            FromJson::from_json(raw).map_err(|e| {
                format!("invalid field 'conversation' in ChannelReceiveNotification: {e}")
            })?
        };
        let sender = {
            let raw = obj.get("sender").ok_or_else(|| {
                "missing required field 'sender' in ChannelReceiveNotification".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'sender' in ChannelReceiveNotification: {e}"))?
        };
        let text = {
            let raw = obj.get("text").ok_or_else(|| {
                "missing required field 'text' in ChannelReceiveNotification".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'text' in ChannelReceiveNotification: {e}"))?
        };
        Ok(Self {
            attachments,
            conversation,
            sender,
            text,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChannelSendParams {
    pub cards: Vec<CardShowParams>,
    pub conversation: String,
    pub text: String,
}

impl ToJson for ChannelSendParams {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("cards".into(), self.cards.to_json());
        obj.insert("conversation".into(), self.conversation.to_json());
        obj.insert("text".into(), self.text.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ChannelSendParams {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ChannelSendParams".to_string())?;
        let cards = match obj.get("cards") {
            None | Some(JsonValue::Null) => Vec::new(),
            Some(raw) => FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'cards' in ChannelSendParams: {e}"))?,
        };
        let conversation = {
            let raw = obj.get("conversation").ok_or_else(|| {
                "missing required field 'conversation' in ChannelSendParams".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'conversation' in ChannelSendParams: {e}"))?
        };
        let text = {
            let raw = obj
                .get("text")
                .ok_or_else(|| "missing required field 'text' in ChannelSendParams".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'text' in ChannelSendParams: {e}"))?
        };
        Ok(Self {
            cards,
            conversation,
            text,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChannelSendResult {
    pub message_id: String,
}

impl ToJson for ChannelSendResult {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("message_id".into(), self.message_id.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ChannelSendResult {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ChannelSendResult".to_string())?;
        let message_id = {
            let raw = obj.get("message_id").ok_or_else(|| {
                "missing required field 'message_id' in ChannelSendResult".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'message_id' in ChannelSendResult: {e}"))?
        };
        Ok(Self { message_id })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChannelSender {
    pub id: String,
    pub name: String,
}

impl ToJson for ChannelSender {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("id".into(), self.id.to_json());
        obj.insert("name".into(), self.name.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ChannelSender {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ChannelSender".to_string())?;
        let id = {
            let raw = obj
                .get("id")
                .ok_or_else(|| "missing required field 'id' in ChannelSender".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'id' in ChannelSender: {e}"))?
        };
        let name = {
            let raw = obj
                .get("name")
                .ok_or_else(|| "missing required field 'name' in ChannelSender".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'name' in ChannelSender: {e}"))?
        };
        Ok(Self { id, name })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChannelStatusResult {
    pub detail: Option<String>,
    pub state: ChannelConnectionState,
}

impl ToJson for ChannelStatusResult {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.detail {
            obj.insert("detail".into(), v.to_json());
        }
        obj.insert("state".into(), self.state.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ChannelStatusResult {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ChannelStatusResult".to_string())?;
        let detail = match obj.get("detail") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'detail' in ChannelStatusResult: {e}"))?,
            ),
        };
        let state = {
            let raw = obj.get("state").ok_or_else(|| {
                "missing required field 'state' in ChannelStatusResult".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'state' in ChannelStatusResult: {e}"))?
        };
        Ok(Self { detail, state })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HookRunParams {
    pub bot: Option<String>,
    pub event: HookEvent,
    pub input: Option<JsonValue>,
    pub node: Option<String>,
    pub output: Option<JsonValue>,
    pub room: Option<String>,
    pub task: Option<String>,
    pub tool: Option<String>,
}

impl ToJson for HookRunParams {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.bot {
            obj.insert("bot".into(), v.to_json());
        }
        obj.insert("event".into(), self.event.to_json());
        if let Some(ref v) = self.input {
            obj.insert("input".into(), v.to_json());
        }
        if let Some(ref v) = self.node {
            obj.insert("node".into(), v.to_json());
        }
        if let Some(ref v) = self.output {
            obj.insert("output".into(), v.to_json());
        }
        if let Some(ref v) = self.room {
            obj.insert("room".into(), v.to_json());
        }
        if let Some(ref v) = self.task {
            obj.insert("task".into(), v.to_json());
        }
        if let Some(ref v) = self.tool {
            obj.insert("tool".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for HookRunParams {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HookRunParams".to_string())?;
        let bot = match obj.get("bot") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'bot' in HookRunParams: {e}"))?,
            ),
        };
        let event = {
            let raw = obj
                .get("event")
                .ok_or_else(|| "missing required field 'event' in HookRunParams".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'event' in HookRunParams: {e}"))?
        };
        let input = match obj.get("input") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'input' in HookRunParams: {e}"))?,
            ),
        };
        let node = match obj.get("node") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'node' in HookRunParams: {e}"))?,
            ),
        };
        let output = match obj.get("output") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'output' in HookRunParams: {e}"))?,
            ),
        };
        let room = match obj.get("room") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'room' in HookRunParams: {e}"))?,
            ),
        };
        let task = match obj.get("task") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'task' in HookRunParams: {e}"))?,
            ),
        };
        let tool = match obj.get("tool") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'tool' in HookRunParams: {e}"))?,
            ),
        };
        Ok(Self {
            bot,
            event,
            input,
            node,
            output,
            room,
            task,
            tool,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HookRunResult {
    pub decision: HookDecision,
    pub message: Option<String>,
}

impl ToJson for HookRunResult {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("decision".into(), self.decision.to_json());
        if let Some(ref v) = self.message {
            obj.insert("message".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for HookRunResult {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HookRunResult".to_string())?;
        let decision = {
            let raw = obj
                .get("decision")
                .ok_or_else(|| "missing required field 'decision' in HookRunResult".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'decision' in HookRunResult: {e}"))?
        };
        let message = match obj.get("message") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'message' in HookRunResult: {e}"))?,
            ),
        };
        Ok(Self { decision, message })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostArtifactCapability {
    pub read: Option<bool>,
}

impl ToJson for HostArtifactCapability {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.read {
            obj.insert("read".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for HostArtifactCapability {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HostArtifactCapability".to_string())?;
        let read = match obj.get("read") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'read' in HostArtifactCapability: {e}"))?,
            ),
        };
        Ok(Self { read })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostArtifactGetParams {
    pub artifact: String,
    pub limit: Option<u64>,
    pub offset: Option<u64>,
}

impl ToJson for HostArtifactGetParams {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("artifact".into(), self.artifact.to_json());
        if let Some(ref v) = self.limit {
            obj.insert("limit".into(), v.to_json());
        }
        if let Some(ref v) = self.offset {
            obj.insert("offset".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for HostArtifactGetParams {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HostArtifactGetParams".to_string())?;
        let artifact = {
            let raw = obj.get("artifact").ok_or_else(|| {
                "missing required field 'artifact' in HostArtifactGetParams".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'artifact' in HostArtifactGetParams: {e}"))?
        };
        let limit = match obj.get("limit") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'limit' in HostArtifactGetParams: {e}"))?,
            ),
        };
        let offset = match obj.get("offset") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'offset' in HostArtifactGetParams: {e}"))?,
            ),
        };
        Ok(Self {
            artifact,
            limit,
            offset,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostArtifactGetResult {
    pub content: String,
    pub encoding: String,
    pub eof: bool,
    pub mime: Option<String>,
    pub total_size: u64,
}

impl ToJson for HostArtifactGetResult {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("content".into(), self.content.to_json());
        obj.insert("encoding".into(), self.encoding.to_json());
        obj.insert("eof".into(), self.eof.to_json());
        if let Some(ref v) = self.mime {
            obj.insert("mime".into(), v.to_json());
        }
        obj.insert("total_size".into(), self.total_size.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for HostArtifactGetResult {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HostArtifactGetResult".to_string())?;
        let content = {
            let raw = obj.get("content").ok_or_else(|| {
                "missing required field 'content' in HostArtifactGetResult".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'content' in HostArtifactGetResult: {e}"))?
        };
        let encoding = {
            let raw = obj.get("encoding").ok_or_else(|| {
                "missing required field 'encoding' in HostArtifactGetResult".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'encoding' in HostArtifactGetResult: {e}"))?
        };
        let eof = {
            let raw = obj.get("eof").ok_or_else(|| {
                "missing required field 'eof' in HostArtifactGetResult".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'eof' in HostArtifactGetResult: {e}"))?
        };
        let mime = match obj.get("mime") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'mime' in HostArtifactGetResult: {e}"))?,
            ),
        };
        let total_size = {
            let raw = obj.get("total_size").ok_or_else(|| {
                "missing required field 'total_size' in HostArtifactGetResult".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'total_size' in HostArtifactGetResult: {e}"))?
        };
        Ok(Self {
            content,
            encoding,
            eof,
            mime,
            total_size,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostArtifactPutParams {
    pub content: String,
    pub encoding: Option<String>,
    pub mime: Option<String>,
}

impl ToJson for HostArtifactPutParams {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("content".into(), self.content.to_json());
        if let Some(ref v) = self.encoding {
            obj.insert("encoding".into(), v.to_json());
        }
        if let Some(ref v) = self.mime {
            obj.insert("mime".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for HostArtifactPutParams {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HostArtifactPutParams".to_string())?;
        let content = {
            let raw = obj.get("content").ok_or_else(|| {
                "missing required field 'content' in HostArtifactPutParams".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'content' in HostArtifactPutParams: {e}"))?
        };
        let encoding =
            match obj.get("encoding") {
                None | Some(JsonValue::Null) => None,
                Some(raw) => Some(FromJson::from_json(raw).map_err(|e| {
                    format!("invalid field 'encoding' in HostArtifactPutParams: {e}")
                })?),
            };
        let mime = match obj.get("mime") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'mime' in HostArtifactPutParams: {e}"))?,
            ),
        };
        Ok(Self {
            content,
            encoding,
            mime,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostArtifactPutResult {
    pub artifact: String,
    pub mime: Option<String>,
    pub size: u64,
}

impl ToJson for HostArtifactPutResult {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("artifact".into(), self.artifact.to_json());
        if let Some(ref v) = self.mime {
            obj.insert("mime".into(), v.to_json());
        }
        obj.insert("size".into(), self.size.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for HostArtifactPutResult {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HostArtifactPutResult".to_string())?;
        let artifact = {
            let raw = obj.get("artifact").ok_or_else(|| {
                "missing required field 'artifact' in HostArtifactPutResult".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'artifact' in HostArtifactPutResult: {e}"))?
        };
        let mime = match obj.get("mime") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'mime' in HostArtifactPutResult: {e}"))?,
            ),
        };
        let size = {
            let raw = obj.get("size").ok_or_else(|| {
                "missing required field 'size' in HostArtifactPutResult".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'size' in HostArtifactPutResult: {e}"))?
        };
        Ok(Self {
            artifact,
            mime,
            size,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostCapabilities {
    pub card: Option<HostCardCapability>,
    pub host_artifact: Option<HostArtifactCapability>,
    pub host_notify: Option<BTreeMap<String, JsonValue>>,
    pub host_trace: Option<HostTraceCapability>,
}

impl ToJson for HostCapabilities {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.card {
            obj.insert("card".into(), v.to_json());
        }
        if let Some(ref v) = self.host_artifact {
            obj.insert("host/artifact".into(), v.to_json());
        }
        if let Some(ref v) = self.host_notify {
            obj.insert("host/notify".into(), v.to_json());
        }
        if let Some(ref v) = self.host_trace {
            obj.insert("host/trace".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for HostCapabilities {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HostCapabilities".to_string())?;
        let card = match obj.get("card") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'card' in HostCapabilities: {e}"))?,
            ),
        };
        let host_artifact =
            match obj.get("host/artifact") {
                None | Some(JsonValue::Null) => None,
                Some(raw) => Some(FromJson::from_json(raw).map_err(|e| {
                    format!("invalid field 'host/artifact' in HostCapabilities: {e}")
                })?),
            };
        let host_notify = match obj.get("host/notify") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'host/notify' in HostCapabilities: {e}"))?,
            ),
        };
        let host_trace = match obj.get("host/trace") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'host/trace' in HostCapabilities: {e}"))?,
            ),
        };
        Ok(Self {
            card,
            host_artifact,
            host_notify,
            host_trace,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostCardCapability {
    pub kinds: Vec<CardKind>,
}

impl ToJson for HostCardCapability {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("kinds".into(), self.kinds.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for HostCardCapability {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HostCardCapability".to_string())?;
        let kinds = match obj.get("kinds") {
            None | Some(JsonValue::Null) => Vec::new(),
            Some(raw) => FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'kinds' in HostCardCapability: {e}"))?,
        };
        Ok(Self { kinds })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostConfigGetParams {
    pub key: Option<String>,
}

impl ToJson for HostConfigGetParams {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.key {
            obj.insert("key".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for HostConfigGetParams {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HostConfigGetParams".to_string())?;
        let key = match obj.get("key") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'key' in HostConfigGetParams: {e}"))?,
            ),
        };
        Ok(Self { key })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostConfigGetResult {
    pub config: BTreeMap<String, JsonValue>,
}

impl ToJson for HostConfigGetResult {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("config".into(), self.config.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for HostConfigGetResult {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HostConfigGetResult".to_string())?;
        let config = {
            let raw = obj.get("config").ok_or_else(|| {
                "missing required field 'config' in HostConfigGetResult".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'config' in HostConfigGetResult: {e}"))?
        };
        Ok(Self { config })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostInfo {
    pub name: String,
    pub version: String,
}

impl ToJson for HostInfo {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("name".into(), self.name.to_json());
        obj.insert("version".into(), self.version.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for HostInfo {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HostInfo".to_string())?;
        let name = {
            let raw = obj
                .get("name")
                .ok_or_else(|| "missing required field 'name' in HostInfo".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'name' in HostInfo: {e}"))?
        };
        let version = {
            let raw = obj
                .get("version")
                .ok_or_else(|| "missing required field 'version' in HostInfo".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'version' in HostInfo: {e}"))?
        };
        Ok(Self { name, version })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostNotifyParams {
    pub level: Option<HostNotifyLevel>,
    pub message: String,
    pub room: Option<String>,
}

impl ToJson for HostNotifyParams {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.level {
            obj.insert("level".into(), v.to_json());
        }
        obj.insert("message".into(), self.message.to_json());
        if let Some(ref v) = self.room {
            obj.insert("room".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for HostNotifyParams {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HostNotifyParams".to_string())?;
        let level = match obj.get("level") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'level' in HostNotifyParams: {e}"))?,
            ),
        };
        let message = {
            let raw = obj.get("message").ok_or_else(|| {
                "missing required field 'message' in HostNotifyParams".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'message' in HostNotifyParams: {e}"))?
        };
        let room = match obj.get("room") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'room' in HostNotifyParams: {e}"))?,
            ),
        };
        Ok(Self {
            level,
            message,
            room,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostTraceCapability {
    pub read: Option<bool>,
}

impl ToJson for HostTraceCapability {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.read {
            obj.insert("read".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for HostTraceCapability {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HostTraceCapability".to_string())?;
        let read = match obj.get("read") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'read' in HostTraceCapability: {e}"))?,
            ),
        };
        Ok(Self { read })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostTraceQueryParams {
    pub failure_code: Option<String>,
    pub limit: Option<u32>,
    pub node: Option<String>,
    pub since_ms: Option<i64>,
    pub task: Option<String>,
}

impl ToJson for HostTraceQueryParams {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.failure_code {
            obj.insert("failure_code".into(), v.to_json());
        }
        if let Some(ref v) = self.limit {
            obj.insert("limit".into(), v.to_json());
        }
        if let Some(ref v) = self.node {
            obj.insert("node".into(), v.to_json());
        }
        if let Some(ref v) = self.since_ms {
            obj.insert("since_ms".into(), v.to_json());
        }
        if let Some(ref v) = self.task {
            obj.insert("task".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for HostTraceQueryParams {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HostTraceQueryParams".to_string())?;
        let failure_code = match obj.get("failure_code") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(FromJson::from_json(raw).map_err(|e| {
                format!("invalid field 'failure_code' in HostTraceQueryParams: {e}")
            })?),
        };
        let limit = match obj.get("limit") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'limit' in HostTraceQueryParams: {e}"))?,
            ),
        };
        let node = match obj.get("node") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'node' in HostTraceQueryParams: {e}"))?,
            ),
        };
        let since_ms =
            match obj.get("since_ms") {
                None | Some(JsonValue::Null) => None,
                Some(raw) => Some(FromJson::from_json(raw).map_err(|e| {
                    format!("invalid field 'since_ms' in HostTraceQueryParams: {e}")
                })?),
            };
        let task = match obj.get("task") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'task' in HostTraceQueryParams: {e}"))?,
            ),
        };
        Ok(Self {
            failure_code,
            limit,
            node,
            since_ms,
            task,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HostTraceQueryResult {
    pub items: Vec<JsonValue>,
}

impl ToJson for HostTraceQueryResult {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("items".into(), self.items.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for HostTraceQueryResult {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for HostTraceQueryResult".to_string())?;
        let items = {
            let raw = obj.get("items").ok_or_else(|| {
                "missing required field 'items' in HostTraceQueryResult".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'items' in HostTraceQueryResult: {e}"))?
        };
        Ok(Self { items })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InitializeParams {
    pub capabilities: Option<HostCapabilities>,
    pub config: BTreeMap<String, JsonValue>,
    pub data_dir: String,
    pub host: HostInfo,
    pub locale: Option<String>,
    pub protocol: String,
}

impl ToJson for InitializeParams {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.capabilities {
            obj.insert("capabilities".into(), v.to_json());
        }
        obj.insert("config".into(), self.config.to_json());
        obj.insert("data_dir".into(), self.data_dir.to_json());
        obj.insert("host".into(), self.host.to_json());
        if let Some(ref v) = self.locale {
            obj.insert("locale".into(), v.to_json());
        }
        obj.insert("protocol".into(), self.protocol.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for InitializeParams {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for InitializeParams".to_string())?;
        let capabilities =
            match obj.get("capabilities") {
                None | Some(JsonValue::Null) => None,
                Some(raw) => Some(FromJson::from_json(raw).map_err(|e| {
                    format!("invalid field 'capabilities' in InitializeParams: {e}")
                })?),
            };
        let config = match obj.get("config") {
            None | Some(JsonValue::Null) => BTreeMap::new(),
            Some(raw) => FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'config' in InitializeParams: {e}"))?,
        };
        let data_dir = {
            let raw = obj.get("data_dir").ok_or_else(|| {
                "missing required field 'data_dir' in InitializeParams".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'data_dir' in InitializeParams: {e}"))?
        };
        let host = {
            let raw = obj
                .get("host")
                .ok_or_else(|| "missing required field 'host' in InitializeParams".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'host' in InitializeParams: {e}"))?
        };
        let locale = match obj.get("locale") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'locale' in InitializeParams: {e}"))?,
            ),
        };
        let protocol = {
            let raw = obj.get("protocol").ok_or_else(|| {
                "missing required field 'protocol' in InitializeParams".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'protocol' in InitializeParams: {e}"))?
        };
        Ok(Self {
            capabilities,
            config,
            data_dir,
            host,
            locale,
            protocol,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InitializeResult {
    pub capabilities: Option<PluginCapabilities>,
    pub plugin: PluginInfo,
    pub protocol: String,
}

impl ToJson for InitializeResult {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.capabilities {
            obj.insert("capabilities".into(), v.to_json());
        }
        obj.insert("plugin".into(), self.plugin.to_json());
        obj.insert("protocol".into(), self.protocol.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for InitializeResult {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for InitializeResult".to_string())?;
        let capabilities =
            match obj.get("capabilities") {
                None | Some(JsonValue::Null) => None,
                Some(raw) => Some(FromJson::from_json(raw).map_err(|e| {
                    format!("invalid field 'capabilities' in InitializeResult: {e}")
                })?),
            };
        let plugin = {
            let raw = obj
                .get("plugin")
                .ok_or_else(|| "missing required field 'plugin' in InitializeResult".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'plugin' in InitializeResult: {e}"))?
        };
        let protocol = {
            let raw = obj.get("protocol").ok_or_else(|| {
                "missing required field 'protocol' in InitializeResult".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'protocol' in InitializeResult: {e}"))?
        };
        Ok(Self {
            capabilities,
            plugin,
            protocol,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct JsonRpcError {
    pub code: i32,
    pub data: Option<PluginErrorData>,
    pub message: String,
}

impl ToJson for JsonRpcError {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("code".into(), self.code.to_json());
        if let Some(ref v) = self.data {
            obj.insert("data".into(), v.to_json());
        }
        obj.insert("message".into(), self.message.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for JsonRpcError {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for JsonRpcError".to_string())?;
        let code = {
            let raw = obj
                .get("code")
                .ok_or_else(|| "missing required field 'code' in JsonRpcError".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'code' in JsonRpcError: {e}"))?
        };
        let data = match obj.get("data") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'data' in JsonRpcError: {e}"))?,
            ),
        };
        let message = {
            let raw = obj
                .get("message")
                .ok_or_else(|| "missing required field 'message' in JsonRpcError".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'message' in JsonRpcError: {e}"))?
        };
        Ok(Self {
            code,
            data,
            message,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MemoryDeleteParams {
    pub id: String,
}

impl ToJson for MemoryDeleteParams {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("id".into(), self.id.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for MemoryDeleteParams {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for MemoryDeleteParams".to_string())?;
        let id = {
            let raw = obj
                .get("id")
                .ok_or_else(|| "missing required field 'id' in MemoryDeleteParams".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'id' in MemoryDeleteParams: {e}"))?
        };
        Ok(Self { id })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MemoryItem {
    pub id: String,
    pub meta: BTreeMap<String, JsonValue>,
    pub score: f64,
    pub text: String,
}

impl ToJson for MemoryItem {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("id".into(), self.id.to_json());
        obj.insert("meta".into(), self.meta.to_json());
        obj.insert("score".into(), self.score.to_json());
        obj.insert("text".into(), self.text.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for MemoryItem {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for MemoryItem".to_string())?;
        let id = {
            let raw = obj
                .get("id")
                .ok_or_else(|| "missing required field 'id' in MemoryItem".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'id' in MemoryItem: {e}"))?
        };
        let meta = match obj.get("meta") {
            None | Some(JsonValue::Null) => BTreeMap::new(),
            Some(raw) => FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'meta' in MemoryItem: {e}"))?,
        };
        let score = {
            let raw = obj
                .get("score")
                .ok_or_else(|| "missing required field 'score' in MemoryItem".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'score' in MemoryItem: {e}"))?
        };
        let text = {
            let raw = obj
                .get("text")
                .ok_or_else(|| "missing required field 'text' in MemoryItem".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'text' in MemoryItem: {e}"))?
        };
        Ok(Self {
            id,
            meta,
            score,
            text,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MemoryPutParams {
    pub id: String,
    pub kind: MemoryKind,
    pub meta: BTreeMap<String, JsonValue>,
    pub text: String,
}

impl ToJson for MemoryPutParams {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("id".into(), self.id.to_json());
        obj.insert("kind".into(), self.kind.to_json());
        obj.insert("meta".into(), self.meta.to_json());
        obj.insert("text".into(), self.text.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for MemoryPutParams {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for MemoryPutParams".to_string())?;
        let id = {
            let raw = obj
                .get("id")
                .ok_or_else(|| "missing required field 'id' in MemoryPutParams".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'id' in MemoryPutParams: {e}"))?
        };
        let kind = {
            let raw = obj
                .get("kind")
                .ok_or_else(|| "missing required field 'kind' in MemoryPutParams".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'kind' in MemoryPutParams: {e}"))?
        };
        let meta = match obj.get("meta") {
            None | Some(JsonValue::Null) => BTreeMap::new(),
            Some(raw) => FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'meta' in MemoryPutParams: {e}"))?,
        };
        let text = {
            let raw = obj
                .get("text")
                .ok_or_else(|| "missing required field 'text' in MemoryPutParams".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'text' in MemoryPutParams: {e}"))?
        };
        Ok(Self {
            id,
            kind,
            meta,
            text,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MemoryQueryParams {
    pub filter: BTreeMap<String, JsonValue>,
    pub k: u32,
    pub kind: Option<MemoryKind>,
    pub text: String,
}

impl ToJson for MemoryQueryParams {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("filter".into(), self.filter.to_json());
        obj.insert("k".into(), self.k.to_json());
        if let Some(ref v) = self.kind {
            obj.insert("kind".into(), v.to_json());
        }
        obj.insert("text".into(), self.text.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for MemoryQueryParams {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for MemoryQueryParams".to_string())?;
        let filter = match obj.get("filter") {
            None | Some(JsonValue::Null) => BTreeMap::new(),
            Some(raw) => FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'filter' in MemoryQueryParams: {e}"))?,
        };
        let k = {
            let raw = obj
                .get("k")
                .ok_or_else(|| "missing required field 'k' in MemoryQueryParams".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'k' in MemoryQueryParams: {e}"))?
        };
        let kind = match obj.get("kind") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'kind' in MemoryQueryParams: {e}"))?,
            ),
        };
        let text = {
            let raw = obj
                .get("text")
                .ok_or_else(|| "missing required field 'text' in MemoryQueryParams".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'text' in MemoryQueryParams: {e}"))?
        };
        Ok(Self {
            filter,
            k,
            kind,
            text,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MemoryQueryResult {
    pub items: Vec<MemoryItem>,
}

impl ToJson for MemoryQueryResult {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("items".into(), self.items.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for MemoryQueryResult {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for MemoryQueryResult".to_string())?;
        let items = {
            let raw = obj
                .get("items")
                .ok_or_else(|| "missing required field 'items' in MemoryQueryResult".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'items' in MemoryQueryResult: {e}"))?
        };
        Ok(Self { items })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelCompleteParams {
    pub max_tokens: Option<u32>,
    pub messages: Vec<ModelMessage>,
    pub model: String,
    pub session_id: Option<String>,
    pub thinking: Option<bool>,
    pub tools: Vec<ModelToolDef>,
}

impl ToJson for ModelCompleteParams {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.max_tokens {
            obj.insert("max_tokens".into(), v.to_json());
        }
        obj.insert("messages".into(), self.messages.to_json());
        obj.insert("model".into(), self.model.to_json());
        if let Some(ref v) = self.session_id {
            obj.insert("session_id".into(), v.to_json());
        }
        if let Some(ref v) = self.thinking {
            obj.insert("thinking".into(), v.to_json());
        }
        obj.insert("tools".into(), self.tools.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ModelCompleteParams {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ModelCompleteParams".to_string())?;
        let max_tokens =
            match obj.get("max_tokens") {
                None | Some(JsonValue::Null) => None,
                Some(raw) => Some(FromJson::from_json(raw).map_err(|e| {
                    format!("invalid field 'max_tokens' in ModelCompleteParams: {e}")
                })?),
            };
        let messages = {
            let raw = obj.get("messages").ok_or_else(|| {
                "missing required field 'messages' in ModelCompleteParams".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'messages' in ModelCompleteParams: {e}"))?
        };
        let model = {
            let raw = obj.get("model").ok_or_else(|| {
                "missing required field 'model' in ModelCompleteParams".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'model' in ModelCompleteParams: {e}"))?
        };
        let session_id =
            match obj.get("session_id") {
                None | Some(JsonValue::Null) => None,
                Some(raw) => Some(FromJson::from_json(raw).map_err(|e| {
                    format!("invalid field 'session_id' in ModelCompleteParams: {e}")
                })?),
            };
        let thinking = match obj.get("thinking") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'thinking' in ModelCompleteParams: {e}"))?,
            ),
        };
        let tools = match obj.get("tools") {
            None | Some(JsonValue::Null) => Vec::new(),
            Some(raw) => FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'tools' in ModelCompleteParams: {e}"))?,
        };
        Ok(Self {
            max_tokens,
            messages,
            model,
            session_id,
            thinking,
            tools,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelCompleteResult {
    pub reasoning: Option<String>,
    pub stop: ModelStopReason,
    pub text: Option<String>,
    pub tool_calls: Vec<ModelToolCall>,
    pub usage: ModelUsage,
}

impl ToJson for ModelCompleteResult {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.reasoning {
            obj.insert("reasoning".into(), v.to_json());
        }
        obj.insert("stop".into(), self.stop.to_json());
        if let Some(ref v) = self.text {
            obj.insert("text".into(), v.to_json());
        }
        obj.insert("tool_calls".into(), self.tool_calls.to_json());
        obj.insert("usage".into(), self.usage.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ModelCompleteResult {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ModelCompleteResult".to_string())?;
        let reasoning =
            match obj.get("reasoning") {
                None | Some(JsonValue::Null) => None,
                Some(raw) => Some(FromJson::from_json(raw).map_err(|e| {
                    format!("invalid field 'reasoning' in ModelCompleteResult: {e}")
                })?),
            };
        let stop = {
            let raw = obj.get("stop").ok_or_else(|| {
                "missing required field 'stop' in ModelCompleteResult".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'stop' in ModelCompleteResult: {e}"))?
        };
        let text = match obj.get("text") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'text' in ModelCompleteResult: {e}"))?,
            ),
        };
        let tool_calls = match obj.get("tool_calls") {
            None | Some(JsonValue::Null) => Vec::new(),
            Some(raw) => FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'tool_calls' in ModelCompleteResult: {e}"))?,
        };
        let usage = {
            let raw = obj.get("usage").ok_or_else(|| {
                "missing required field 'usage' in ModelCompleteResult".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'usage' in ModelCompleteResult: {e}"))?
        };
        Ok(Self {
            reasoning,
            stop,
            text,
            tool_calls,
            usage,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelDelta {
    pub reasoning: Option<String>,
    pub text: Option<String>,
    pub tool_call: Option<ModelToolCallDelta>,
}

impl ToJson for ModelDelta {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.reasoning {
            obj.insert("reasoning".into(), v.to_json());
        }
        if let Some(ref v) = self.text {
            obj.insert("text".into(), v.to_json());
        }
        if let Some(ref v) = self.tool_call {
            obj.insert("tool_call".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for ModelDelta {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ModelDelta".to_string())?;
        let reasoning = match obj.get("reasoning") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'reasoning' in ModelDelta: {e}"))?,
            ),
        };
        let text = match obj.get("text") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'text' in ModelDelta: {e}"))?,
            ),
        };
        let tool_call = match obj.get("tool_call") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'tool_call' in ModelDelta: {e}"))?,
            ),
        };
        Ok(Self {
            reasoning,
            text,
            tool_call,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelDescriptor {
    pub context: u32,
    pub id: String,
    pub tools: Option<bool>,
    pub vision: Option<bool>,
}

impl ToJson for ModelDescriptor {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("context".into(), self.context.to_json());
        obj.insert("id".into(), self.id.to_json());
        if let Some(ref v) = self.tools {
            obj.insert("tools".into(), v.to_json());
        }
        if let Some(ref v) = self.vision {
            obj.insert("vision".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for ModelDescriptor {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ModelDescriptor".to_string())?;
        let context = {
            let raw = obj
                .get("context")
                .ok_or_else(|| "missing required field 'context' in ModelDescriptor".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'context' in ModelDescriptor: {e}"))?
        };
        let id = {
            let raw = obj
                .get("id")
                .ok_or_else(|| "missing required field 'id' in ModelDescriptor".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'id' in ModelDescriptor: {e}"))?
        };
        let tools = match obj.get("tools") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'tools' in ModelDescriptor: {e}"))?,
            ),
        };
        let vision = match obj.get("vision") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'vision' in ModelDescriptor: {e}"))?,
            ),
        };
        Ok(Self {
            context,
            id,
            tools,
            vision,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelListResult {
    pub models: Vec<ModelDescriptor>,
}

impl ToJson for ModelListResult {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("models".into(), self.models.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ModelListResult {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ModelListResult".to_string())?;
        let models = {
            let raw = obj
                .get("models")
                .ok_or_else(|| "missing required field 'models' in ModelListResult".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'models' in ModelListResult: {e}"))?
        };
        Ok(Self { models })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelMessage {
    pub content: String,
    pub reasoning: Option<String>,
    pub role: ModelRole,
    pub tool_call_id: Option<String>,
    pub tool_calls: Vec<ModelToolCall>,
}

impl ToJson for ModelMessage {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("content".into(), self.content.to_json());
        if let Some(ref v) = self.reasoning {
            obj.insert("reasoning".into(), v.to_json());
        }
        obj.insert("role".into(), self.role.to_json());
        if let Some(ref v) = self.tool_call_id {
            obj.insert("tool_call_id".into(), v.to_json());
        }
        obj.insert("tool_calls".into(), self.tool_calls.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ModelMessage {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ModelMessage".to_string())?;
        let content = {
            let raw = obj
                .get("content")
                .ok_or_else(|| "missing required field 'content' in ModelMessage".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'content' in ModelMessage: {e}"))?
        };
        let reasoning = match obj.get("reasoning") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'reasoning' in ModelMessage: {e}"))?,
            ),
        };
        let role = {
            let raw = obj
                .get("role")
                .ok_or_else(|| "missing required field 'role' in ModelMessage".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'role' in ModelMessage: {e}"))?
        };
        let tool_call_id = match obj.get("tool_call_id") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'tool_call_id' in ModelMessage: {e}"))?,
            ),
        };
        let tool_calls = match obj.get("tool_calls") {
            None | Some(JsonValue::Null) => Vec::new(),
            Some(raw) => FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'tool_calls' in ModelMessage: {e}"))?,
        };
        Ok(Self {
            content,
            reasoning,
            role,
            tool_call_id,
            tool_calls,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelProgressData {
    pub delta: ModelDelta,
}

impl ToJson for ModelProgressData {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("delta".into(), self.delta.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ModelProgressData {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ModelProgressData".to_string())?;
        let delta = {
            let raw = obj
                .get("delta")
                .ok_or_else(|| "missing required field 'delta' in ModelProgressData".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'delta' in ModelProgressData: {e}"))?
        };
        Ok(Self { delta })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelToolCall {
    pub arguments: String,
    pub id: String,
    pub name: String,
}

impl ToJson for ModelToolCall {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("arguments".into(), self.arguments.to_json());
        obj.insert("id".into(), self.id.to_json());
        obj.insert("name".into(), self.name.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ModelToolCall {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ModelToolCall".to_string())?;
        let arguments = {
            let raw = obj
                .get("arguments")
                .ok_or_else(|| "missing required field 'arguments' in ModelToolCall".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'arguments' in ModelToolCall: {e}"))?
        };
        let id = {
            let raw = obj
                .get("id")
                .ok_or_else(|| "missing required field 'id' in ModelToolCall".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'id' in ModelToolCall: {e}"))?
        };
        let name = {
            let raw = obj
                .get("name")
                .ok_or_else(|| "missing required field 'name' in ModelToolCall".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'name' in ModelToolCall: {e}"))?
        };
        Ok(Self {
            arguments,
            id,
            name,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelToolCallDelta {
    pub arguments_delta: Option<String>,
    pub id: String,
    pub name: Option<String>,
}

impl ToJson for ModelToolCallDelta {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.arguments_delta {
            obj.insert("arguments_delta".into(), v.to_json());
        }
        obj.insert("id".into(), self.id.to_json());
        if let Some(ref v) = self.name {
            obj.insert("name".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for ModelToolCallDelta {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ModelToolCallDelta".to_string())?;
        let arguments_delta = match obj.get("arguments_delta") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(FromJson::from_json(raw).map_err(|e| {
                format!("invalid field 'arguments_delta' in ModelToolCallDelta: {e}")
            })?),
        };
        let id = {
            let raw = obj
                .get("id")
                .ok_or_else(|| "missing required field 'id' in ModelToolCallDelta".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'id' in ModelToolCallDelta: {e}"))?
        };
        let name = match obj.get("name") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'name' in ModelToolCallDelta: {e}"))?,
            ),
        };
        Ok(Self {
            arguments_delta,
            id,
            name,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelToolDef {
    pub description: String,
    pub name: String,
    pub parameters: JsonValue,
}

impl ToJson for ModelToolDef {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("description".into(), self.description.to_json());
        obj.insert("name".into(), self.name.to_json());
        obj.insert("parameters".into(), self.parameters.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ModelToolDef {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ModelToolDef".to_string())?;
        let description = {
            let raw = obj.get("description").ok_or_else(|| {
                "missing required field 'description' in ModelToolDef".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'description' in ModelToolDef: {e}"))?
        };
        let name = {
            let raw = obj
                .get("name")
                .ok_or_else(|| "missing required field 'name' in ModelToolDef".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'name' in ModelToolDef: {e}"))?
        };
        let parameters = {
            let raw = obj
                .get("parameters")
                .ok_or_else(|| "missing required field 'parameters' in ModelToolDef".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'parameters' in ModelToolDef: {e}"))?
        };
        Ok(Self {
            description,
            name,
            parameters,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelUsage {
    pub cache_write: Option<u64>,
    pub cached_input: Option<u64>,
    pub input: u64,
    pub output: u64,
}

impl ToJson for ModelUsage {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.cache_write {
            obj.insert("cache_write".into(), v.to_json());
        }
        if let Some(ref v) = self.cached_input {
            obj.insert("cached_input".into(), v.to_json());
        }
        obj.insert("input".into(), self.input.to_json());
        obj.insert("output".into(), self.output.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ModelUsage {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ModelUsage".to_string())?;
        let cache_write = match obj.get("cache_write") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'cache_write' in ModelUsage: {e}"))?,
            ),
        };
        let cached_input = match obj.get("cached_input") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'cached_input' in ModelUsage: {e}"))?,
            ),
        };
        let input = {
            let raw = obj
                .get("input")
                .ok_or_else(|| "missing required field 'input' in ModelUsage".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'input' in ModelUsage: {e}"))?
        };
        let output = {
            let raw = obj
                .get("output")
                .ok_or_else(|| "missing required field 'output' in ModelUsage".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'output' in ModelUsage: {e}"))?
        };
        Ok(Self {
            cache_write,
            cached_input,
            input,
            output,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObjectiveSummary {
    pub exit_code: Option<i32>,
    pub tests: Option<ObjectiveTests>,
    pub verdict: ObserverVerdict,
}

impl ToJson for ObjectiveSummary {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.exit_code {
            obj.insert("exit_code".into(), v.to_json());
        }
        if let Some(ref v) = self.tests {
            obj.insert("tests".into(), v.to_json());
        }
        obj.insert("verdict".into(), self.verdict.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ObjectiveSummary {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ObjectiveSummary".to_string())?;
        let exit_code = match obj.get("exit_code") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'exit_code' in ObjectiveSummary: {e}"))?,
            ),
        };
        let tests = match obj.get("tests") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'tests' in ObjectiveSummary: {e}"))?,
            ),
        };
        let verdict = {
            let raw = obj.get("verdict").ok_or_else(|| {
                "missing required field 'verdict' in ObjectiveSummary".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'verdict' in ObjectiveSummary: {e}"))?
        };
        Ok(Self {
            exit_code,
            tests,
            verdict,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObjectiveTests {
    pub failed: u32,
    pub passed: u32,
}

impl ToJson for ObjectiveTests {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("failed".into(), self.failed.to_json());
        obj.insert("passed".into(), self.passed.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ObjectiveTests {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ObjectiveTests".to_string())?;
        let failed = {
            let raw = obj
                .get("failed")
                .ok_or_else(|| "missing required field 'failed' in ObjectiveTests".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'failed' in ObjectiveTests: {e}"))?
        };
        let passed = {
            let raw = obj
                .get("passed")
                .ok_or_else(|| "missing required field 'passed' in ObjectiveTests".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'passed' in ObjectiveTests: {e}"))?
        };
        Ok(Self { failed, passed })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObserverJudgeParams {
    pub check: Option<String>,
    pub diff: Option<ArtifactHandle>,
    pub goal: String,
    pub node: String,
    pub objective: ObjectiveSummary,
    pub trace: Option<ArtifactHandle>,
}

impl ToJson for ObserverJudgeParams {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.check {
            obj.insert("check".into(), v.to_json());
        }
        if let Some(ref v) = self.diff {
            obj.insert("diff".into(), v.to_json());
        }
        obj.insert("goal".into(), self.goal.to_json());
        obj.insert("node".into(), self.node.to_json());
        obj.insert("objective".into(), self.objective.to_json());
        if let Some(ref v) = self.trace {
            obj.insert("trace".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for ObserverJudgeParams {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ObserverJudgeParams".to_string())?;
        let check = match obj.get("check") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'check' in ObserverJudgeParams: {e}"))?,
            ),
        };
        let diff = match obj.get("diff") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'diff' in ObserverJudgeParams: {e}"))?,
            ),
        };
        let goal = {
            let raw = obj.get("goal").ok_or_else(|| {
                "missing required field 'goal' in ObserverJudgeParams".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'goal' in ObserverJudgeParams: {e}"))?
        };
        let node = {
            let raw = obj.get("node").ok_or_else(|| {
                "missing required field 'node' in ObserverJudgeParams".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'node' in ObserverJudgeParams: {e}"))?
        };
        let objective = {
            let raw = obj.get("objective").ok_or_else(|| {
                "missing required field 'objective' in ObserverJudgeParams".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'objective' in ObserverJudgeParams: {e}"))?
        };
        let trace = match obj.get("trace") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'trace' in ObserverJudgeParams: {e}"))?,
            ),
        };
        Ok(Self {
            check,
            diff,
            goal,
            node,
            objective,
            trace,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObserverJudgeResult {
    pub notes: Option<String>,
    pub score: Option<f64>,
    pub signatures: Vec<ObserverSignature>,
    pub verdict: ObserverVerdict,
}

impl ToJson for ObserverJudgeResult {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.notes {
            obj.insert("notes".into(), v.to_json());
        }
        if let Some(ref v) = self.score {
            obj.insert("score".into(), v.to_json());
        }
        obj.insert("signatures".into(), self.signatures.to_json());
        obj.insert("verdict".into(), self.verdict.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ObserverJudgeResult {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ObserverJudgeResult".to_string())?;
        let notes = match obj.get("notes") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'notes' in ObserverJudgeResult: {e}"))?,
            ),
        };
        let score = match obj.get("score") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'score' in ObserverJudgeResult: {e}"))?,
            ),
        };
        let signatures = match obj.get("signatures") {
            None | Some(JsonValue::Null) => Vec::new(),
            Some(raw) => FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'signatures' in ObserverJudgeResult: {e}"))?,
        };
        let verdict = {
            let raw = obj.get("verdict").ok_or_else(|| {
                "missing required field 'verdict' in ObserverJudgeResult".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'verdict' in ObserverJudgeResult: {e}"))?
        };
        Ok(Self {
            notes,
            score,
            signatures,
            verdict,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObserverSignature {
    pub code: String,
    pub detail: String,
}

impl ToJson for ObserverSignature {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("code".into(), self.code.to_json());
        obj.insert("detail".into(), self.detail.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ObserverSignature {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ObserverSignature".to_string())?;
        let code = {
            let raw = obj
                .get("code")
                .ok_or_else(|| "missing required field 'code' in ObserverSignature".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'code' in ObserverSignature: {e}"))?
        };
        let detail = {
            let raw = obj.get("detail").ok_or_else(|| {
                "missing required field 'detail' in ObserverSignature".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'detail' in ObserverSignature: {e}"))?
        };
        Ok(Self { code, detail })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PluginCapabilities {
    pub channel: Option<BTreeMap<String, JsonValue>>,
    pub hook: Option<PluginHookCapability>,
    pub memory: Option<BTreeMap<String, JsonValue>>,
    pub model: Option<BTreeMap<String, JsonValue>>,
    pub observer: Option<BTreeMap<String, JsonValue>>,
}

impl ToJson for PluginCapabilities {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.channel {
            obj.insert("channel".into(), v.to_json());
        }
        if let Some(ref v) = self.hook {
            obj.insert("hook".into(), v.to_json());
        }
        if let Some(ref v) = self.memory {
            obj.insert("memory".into(), v.to_json());
        }
        if let Some(ref v) = self.model {
            obj.insert("model".into(), v.to_json());
        }
        if let Some(ref v) = self.observer {
            obj.insert("observer".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for PluginCapabilities {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for PluginCapabilities".to_string())?;
        let channel = match obj.get("channel") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'channel' in PluginCapabilities: {e}"))?,
            ),
        };
        let hook = match obj.get("hook") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'hook' in PluginCapabilities: {e}"))?,
            ),
        };
        let memory = match obj.get("memory") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'memory' in PluginCapabilities: {e}"))?,
            ),
        };
        let model = match obj.get("model") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'model' in PluginCapabilities: {e}"))?,
            ),
        };
        let observer = match obj.get("observer") {
            None | Some(JsonValue::Null) => None,
            Some(raw) => Some(
                FromJson::from_json(raw)
                    .map_err(|e| format!("invalid field 'observer' in PluginCapabilities: {e}"))?,
            ),
        };
        Ok(Self {
            channel,
            hook,
            memory,
            model,
            observer,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PluginErrorData {
    pub retry_after_ms: Option<u64>,
}

impl ToJson for PluginErrorData {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        if let Some(ref v) = self.retry_after_ms {
            obj.insert("retry_after_ms".into(), v.to_json());
        }
        JsonValue::Object(obj)
    }
}

impl FromJson for PluginErrorData {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for PluginErrorData".to_string())?;
        let retry_after_ms =
            match obj.get("retry_after_ms") {
                None | Some(JsonValue::Null) => None,
                Some(raw) => Some(FromJson::from_json(raw).map_err(|e| {
                    format!("invalid field 'retry_after_ms' in PluginErrorData: {e}")
                })?),
            };
        Ok(Self { retry_after_ms })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PluginHookCapability {
    pub events: Vec<HookEvent>,
}

impl ToJson for PluginHookCapability {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("events".into(), self.events.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for PluginHookCapability {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for PluginHookCapability".to_string())?;
        let events = match obj.get("events") {
            None | Some(JsonValue::Null) => Vec::new(),
            Some(raw) => FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'events' in PluginHookCapability: {e}"))?,
        };
        Ok(Self { events })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PluginInfo {
    pub name: String,
    pub version: String,
}

impl ToJson for PluginInfo {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("name".into(), self.name.to_json());
        obj.insert("version".into(), self.version.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for PluginInfo {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for PluginInfo".to_string())?;
        let name = {
            let raw = obj
                .get("name")
                .ok_or_else(|| "missing required field 'name' in PluginInfo".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'name' in PluginInfo: {e}"))?
        };
        let version = {
            let raw = obj
                .get("version")
                .ok_or_else(|| "missing required field 'version' in PluginInfo".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'version' in PluginInfo: {e}"))?
        };
        Ok(Self { name, version })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProgressNotification {
    pub data: JsonValue,
    pub id: JsonRpcId,
}

impl ToJson for ProgressNotification {
    fn to_json(&self) -> JsonValue {
        let mut obj = JsonObject::new();
        obj.insert("data".into(), self.data.to_json());
        obj.insert("id".into(), self.id.to_json());
        JsonValue::Object(obj)
    }
}

impl FromJson for ProgressNotification {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object for ProgressNotification".to_string())?;
        let data = {
            let raw = obj.get("data").ok_or_else(|| {
                "missing required field 'data' in ProgressNotification".to_string()
            })?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'data' in ProgressNotification: {e}"))?
        };
        let id = {
            let raw = obj
                .get("id")
                .ok_or_else(|| "missing required field 'id' in ProgressNotification".to_string())?;
            FromJson::from_json(raw)
                .map_err(|e| format!("invalid field 'id' in ProgressNotification: {e}"))?
        };
        Ok(Self { data, id })
    }
}
