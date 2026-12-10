//! 插件生命周期、握手能力协商、心跳与取消协议消息（02 插件协议 第 3 节）。

use crate::plugin::capabilities::{CardKind, HookEvent};
use crate::plugin::rpc::JsonRpcId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// 宿主基本信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HostInfo {
    pub name: String,
    pub version: String,
}

/// 插件基本信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginInfo {
    pub name: String,
    pub version: String,
}

/// 宿主空能力占位对象（如 `"host/notify": {}`）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EmptyCapability {
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// 宿主声明的轨迹读取能力。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HostTraceCapability {
    #[serde(default)]
    pub read: bool,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// 宿主声明的产物能力：`read` 为真时能读任意产物，否则只能读自己存进去的。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HostArtifactCapability {
    #[serde(default)]
    pub read: bool,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// 宿主声明的界面卡片能力与支持的卡片种类。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HostCardCapability {
    #[serde(default)]
    pub kinds: Vec<CardKind>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// 宿主在 `initialize` 里向插件声明的能力集（未知能力字段按 §8.1 规则保留忽略，不报错）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HostCapabilities {
    #[serde(
        rename = "host/notify",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub host_notify: Option<EmptyCapability>,
    #[serde(
        rename = "host/artifact",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub host_artifact: Option<HostArtifactCapability>,
    #[serde(
        rename = "host/trace",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub host_trace: Option<HostTraceCapability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<HostCardCapability>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// 插件在 `initialize` 里声明的钩子能力与订阅事件列表。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PluginHookCapability {
    #[serde(default)]
    pub events: Vec<HookEvent>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// 插件在 `initialize` 里向宿主声明的能力集（核心不认识的能力按 §8.1 忽略，不报错）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PluginCapabilities {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook: Option<PluginHookCapability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observer: Option<EmptyCapability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<EmptyCapability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<EmptyCapability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<EmptyCapability>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// `→ initialize` 请求参数（02 第 3.1 节）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InitializeParams {
    pub protocol: String,
    pub host: HostInfo,
    #[serde(default)]
    pub capabilities: HostCapabilities,
    #[serde(default)]
    pub config: BTreeMap<String, Value>,
    pub data_dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
}

/// `→ initialize` 响应结果（02 第 3.1 节）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InitializeResult {
    pub protocol: String,
    pub plugin: PluginInfo,
    #[serde(default)]
    pub capabilities: PluginCapabilities,
}

/// `→ initialized` / `→ shutdown` / `→ exit` / `ping` 的空参数/结果对象。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EmptyParams {
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// `$/cancel` 通知参数（02 第 3.2 节）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CancelNotification {
    pub id: JsonRpcId,
}

/// `$/progress` 通知参数（02 第 3.2 节）：流式结果与进度上报均走此通知。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProgressNotification {
    pub id: JsonRpcId,
    pub data: Value,
}

/// `lifecycle.schema.json` 聚合根类型。
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct LifecycleSchemaBundle {
    pub initialize_params: InitializeParams,
    pub initialize_result: InitializeResult,
    pub initialized: EmptyParams,
    pub ping_params: EmptyParams,
    pub ping_result: EmptyParams,
    pub cancel: CancelNotification,
    pub progress: ProgressNotification,
    pub shutdown_params: EmptyParams,
    pub exit: EmptyParams,
}
