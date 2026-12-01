//! 插件六大扩展能力与宿主服务消息定义（02 插件协议 第 4.1–4.7 节）。
//!
//! 兼容性原则（02 第 8.1 节）：
//! - 所有可扩展枚举均带 `#[serde(other)] Other`，收到未来次版本新增枚举值时不报错；
//! - 所有结构体均不设 `deny_unknown_fields`，收到未来新增可选字段时自动忽略。

use crate::plugin::rpc::ArtifactHandle;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

// ==================== 4.1 hook（钩子） ====================

/// 钩子触发事件类型（02 第 4.1 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HookEvent {
    PreToolUse,
    PostToolUse,
    TurnEnd,
    NodeEnd,
    TaskEnd,
    PlanUpdated,
    /// 未知的未来事件值（02 第 8.1 节：按「其他」处理，不报错）。
    #[serde(other)]
    Other,
}

/// 钩子裁决（02 第 4.1 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HookDecision {
    Allow,
    Block,
    Annotate,
    /// 未知的未来裁决值（核心按放行或降级处理，不报错）。
    #[serde(other)]
    Other,
}

/// `→ hook/run` 请求参数（02 第 4.1 节）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HookRunParams {
    pub event: HookEvent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Value>,
}

/// `→ hook/run` 响应结果（02 第 4.1 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HookRunResult {
    pub decision: HookDecision,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct HookSchemaBundle {
    pub event: HookEvent,
    pub decision: HookDecision,
    pub run_params: HookRunParams,
    pub run_result: HookRunResult,
}

// ==================== 4.2 observer（观察器、评审器） ====================

/// 观察器结论（02 第 4.2 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ObserverVerdict {
    Success,
    Failure,
    Partial,
    #[serde(other)]
    Other,
}

/// 客观测试统计。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ObjectiveTests {
    pub passed: u32,
    pub failed: u32,
}

/// 核心传递给观察器插件的客观检查结论（若 `verdict == failure`，插件不可推翻为 `success`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ObjectiveSummary {
    pub verdict: ObserverVerdict,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tests: Option<ObjectiveTests>,
}

/// `→ observer/judge` 请求参数（02 第 4.2 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ObserverJudgeParams {
    pub node: String,
    pub goal: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    pub objective: ObjectiveSummary,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<ArtifactHandle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<ArtifactHandle>,
}

/// 观察器返回的失败签名条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ObserverSignature {
    pub code: String,
    pub detail: String,
}

/// `→ observer/judge` 响应结果（02 第 4.2 节）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ObserverJudgeResult {
    pub verdict: ObserverVerdict,
    #[serde(default)]
    pub signatures: Vec<ObserverSignature>,
    /// 可选评分，范围 0.0..=1.0。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub score: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ObserverSchemaBundle {
    pub verdict: ObserverVerdict,
    pub judge_params: ObserverJudgeParams,
    pub judge_result: ObserverJudgeResult,
}

// ==================== 4.3 channel（消息渠道） ====================

/// 渠道消息发送者信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChannelSender {
    pub id: String,
    pub name: String,
}

/// `→ channel/send` 请求参数（02 第 4.3 节）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ChannelSendParams {
    pub conversation: String,
    pub text: String,
    #[serde(default)]
    pub cards: Vec<CardShowParams>,
}

/// `→ channel/send` 响应结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChannelSendResult {
    pub message_id: String,
}

/// `← channel/receive` 通知参数（02 第 4.3 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChannelReceiveNotification {
    pub conversation: String,
    pub sender: ChannelSender,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<ArtifactHandle>,
}

/// 渠道连接状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChannelConnectionState {
    Connected,
    Reconnecting,
    Failed,
    #[serde(other)]
    Other,
}

/// `→ channel/status` 响应结果（02 第 4.3 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ChannelStatusResult {
    pub state: ChannelConnectionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ChannelSchemaBundle {
    pub send_params: ChannelSendParams,
    pub send_result: ChannelSendResult,
    pub receive: ChannelReceiveNotification,
    pub status_result: ChannelStatusResult,
}

// ==================== 4.4 model（模型服务） ====================

/// 模型能力描述（`→ model/list` 返回条目）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelDescriptor {
    pub id: String,
    pub context: u32,
    #[serde(default)]
    pub tools: bool,
    #[serde(default)]
    pub vision: bool,
}

/// `→ model/list` 响应结果（02 第 4.4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelListResult {
    pub models: Vec<ModelDescriptor>,
}

/// 与 `sa-llm::Role` 对齐的消息角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    System,
    User,
    Assistant,
    Tool,
    #[serde(other)]
    Other,
}

/// 与 `sa-llm::ToolCall` 对齐的工具调用记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelToolCall {
    pub id: String,
    pub name: String,
    /// 工具调用的 JSON 文本参数。
    pub arguments: String,
}

/// 与 `sa-llm::ChatMessage` 对齐的对话消息格式。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelMessage {
    pub role: ModelRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ModelToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

/// 与 `sa-llm::ToolSpec` 对齐的工具定义。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ModelToolDef {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

/// `→ model/complete` 请求参数（02 第 4.4 节）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ModelCompleteParams {
    pub model: String,
    pub messages: Vec<ModelMessage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ModelToolDef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

/// 流式工具调用增量。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelToolCallDelta {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments_delta: Option<String>,
}

/// `$/progress` 中模型流式片段 `delta` 内容（02 第 4.4 节）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelDelta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call: Option<ModelToolCallDelta>,
}

/// 模型流式 `$/progress.data` 载荷。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelProgressData {
    pub delta: ModelDelta,
}

/// Token 用量统计（02 第 4.4 节）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelUsage {
    pub input: u64,
    #[serde(default)]
    pub cached_input: u64,
    #[serde(default)]
    pub cache_write: u64,
    pub output: u64,
}

/// 生成结束原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ModelStopReason {
    EndTurn,
    ToolUse,
    MaxTokens,
    #[serde(other)]
    Other,
}

/// `→ model/complete` 最终响应结果（02 第 4.4 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ModelCompleteResult {
    #[serde(default)]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ModelToolCall>,
    pub stop: ModelStopReason,
    pub usage: ModelUsage,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ModelSchemaBundle {
    pub list_result: ModelListResult,
    pub complete_params: ModelCompleteParams,
    pub progress_data: ModelProgressData,
    pub complete_result: ModelCompleteResult,
}

// ==================== 4.5 memory（记忆后端） ====================

/// 记忆条目分类（02 第 4.5 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Strategy,
    Knowledge,
    Episode,
    #[serde(other)]
    Other,
}

/// `→ memory/put` 请求参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MemoryPutParams {
    pub kind: MemoryKind,
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub meta: BTreeMap<String, Value>,
}

/// `→ memory/query` 请求参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MemoryQueryParams {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<MemoryKind>,
    #[schemars(range(min = 1))]
    pub k: u32,
    #[serde(default)]
    pub filter: BTreeMap<String, Value>,
}

/// 记忆检索命中的单条结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MemoryItem {
    pub id: String,
    pub text: String,
    pub score: f64,
    #[serde(default)]
    pub meta: BTreeMap<String, Value>,
}

/// `→ memory/query` 响应结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MemoryQueryResult {
    pub items: Vec<MemoryItem>,
}

/// `→ memory/delete` 请求参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MemoryDeleteParams {
    pub id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct MemorySchemaBundle {
    pub kind: MemoryKind,
    pub put_params: MemoryPutParams,
    pub query_params: MemoryQueryParams,
    pub query_result: MemoryQueryResult,
    pub delete_params: MemoryDeleteParams,
}

// ==================== 4.6 card（界面卡片） ====================

/// 宿主允许的固定界面卡片类型（02 第 3.1、4.6 节；插件不能注入自定义网页代码）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CardKind {
    Markdown,
    Table,
    Kv,
    Progress,
    Image,
    #[serde(other)]
    Other,
}

/// `← card/show` 请求参数（02 第 4.6 节）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CardShowParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    pub kind: CardKind,
    pub title: String,
    pub data: Value,
}

/// `← card/show` 响应结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CardShowResult {
    pub card: String,
}

/// `← card/update` 请求参数（02 第 4.6 节）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CardUpdateParams {
    pub card: String,
    pub data: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CardSchemaBundle {
    pub kind: CardKind,
    pub show_params: CardShowParams,
    pub show_result: CardShowResult,
    pub update_params: CardUpdateParams,
}

// ==================== 4.7 核心提供给插件的服务（host/*） ====================

/// `← host/notify` 提醒级别。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HostNotifyLevel {
    #[default]
    Info,
    Warn,
    Error,
    #[serde(other)]
    Other,
}

/// `← host/notify` 请求参数（02 第 4.7 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HostNotifyParams {
    pub message: String,
    #[serde(default)]
    pub level: HostNotifyLevel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
}

/// `← host/artifact/get` 请求参数（按字节偏移分段读取产物）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HostArtifactGetParams {
    pub artifact: String,
    #[serde(default)]
    pub offset: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}

/// `← host/artifact/get` 响应结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HostArtifactGetResult {
    /// 文本内容（当 `encoding == "utf8"`）或 Base64 编码字节（当 `encoding == "base64"`）。
    pub content: String,
    pub encoding: String,
    pub total_size: u64,
    pub eof: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
}

/// `← host/artifact/put` 请求参数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HostArtifactPutParams {
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
}

/// `← host/artifact/put` 响应结果（返回产物句柄）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HostArtifactPutResult {
    pub artifact: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
}

/// `← host/trace/query` 请求参数（需要 `trace.read` 权限）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HostTraceQueryParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// `← host/trace/query` 响应结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HostTraceQueryResult {
    pub items: Vec<Value>,
}

/// `← host/config/get` 请求参数。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HostConfigGetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// `← host/config/get` 响应结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HostConfigGetResult {
    pub config: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct HostSchemaBundle {
    pub notify_params: HostNotifyParams,
    pub artifact_get_params: HostArtifactGetParams,
    pub artifact_get_result: HostArtifactGetResult,
    pub artifact_put_params: HostArtifactPutParams,
    pub artifact_put_result: HostArtifactPutResult,
    pub trace_query_params: HostTraceQueryParams,
    pub trace_query_result: HostTraceQueryResult,
    pub config_get_params: HostConfigGetParams,
    pub config_get_result: HostConfigGetResult,
}
