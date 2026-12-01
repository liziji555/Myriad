//! Myriad 插件协议 v1（02 插件协议）：
//!
//! 定义宿主与插件之间唯一的协议边界、JSON-RPC 2.0 信封、生命周期握手、六大扩展能力、
//! 宿主服务、`myriad-plugin.toml` 清单与 `plugins.lock` 锁文件类型，
//! 并提供 `protocol_schemas()` 用于与 `protocol/plugin/v1/*.schema.json` 进行严格比对。

pub mod capabilities;
pub mod lifecycle;
pub mod lock;
pub mod manifest;
pub mod rpc;

pub use capabilities::*;
pub use lifecycle::*;
pub use lock::*;
pub use manifest::*;
pub use rpc::*;

use schemars::{schema_for, JsonSchema};
use serde_json::{json, Value};

/// 插件协议主版本。
pub const PLUGIN_PROTOCOL_MAJOR: u32 = 1;
/// 插件协议次版本。
pub const PLUGIN_PROTOCOL_MINOR: u32 = 0;
/// 插件协议版本号字符串（`主.次`）。
pub const PLUGIN_PROTOCOL_VERSION: &str = "1.0";
/// 单条 JSON-RPC 消息上限：4 MiB（02 第 2 节）。
pub const MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
/// 产物句柄分流阈值：256 KiB（02 第 7.3 节）。
pub const ARTIFACT_HANDLE_THRESHOLD_BYTES: usize = 256 * 1024;
/// 握手超时上限：10 秒（02 第 3.1 节）。
pub const HANDSHAKE_TIMEOUT_SECS: u64 = 10;
/// 心跳周期：30 秒（02 第 3.2 节）。
pub const HEARTBEAT_INTERVAL_SECS: u64 = 30;
/// 单次心跳超时：5 秒（02 第 3.2 节）。
pub const HEARTBEAT_TIMEOUT_SECS: u64 = 5;
/// 连续心跳超时触发重启次数：3 次（02 第 3.2 节）。
pub const HEARTBEAT_MAX_MISSES: u32 = 3;
/// 钩子默认优先级（小的先跑，02 第 4.1 节）。
pub const DEFAULT_HOOK_PRIORITY: i32 = 100;
/// 钩子默认超时：15 秒（02 第 4.1 节）。
pub const DEFAULT_HOOK_TIMEOUT_SECS: u64 = 15;
/// 钩子最大允许超时：120 秒（02 第 4.1 节）。
pub const MAX_HOOK_TIMEOUT_SECS: u64 = 120;
/// 插件名正则（02 第 6 节）。
pub const PLUGIN_NAME_REGEX: &str = r"^[a-z][a-z0-9-]{1,40}$";

/// 协议全部标准方法名常量（02 第 3–4 节）。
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

    /// v1.0 协议全部标准方法列表，供兼容测试与索引 Schema 核对。
    pub const ALL: &[&str] = &[
        INITIALIZE,
        INITIALIZED,
        SHUTDOWN,
        EXIT,
        PING,
        CANCEL,
        PROGRESS,
        HOOK_RUN,
        OBSERVER_JUDGE,
        CHANNEL_SEND,
        CHANNEL_RECEIVE,
        CHANNEL_STATUS,
        MODEL_LIST,
        MODEL_COMPLETE,
        MEMORY_PUT,
        MEMORY_QUERY,
        MEMORY_DELETE,
        CARD_SHOW,
        CARD_UPDATE,
        HOST_NOTIFY,
        HOST_ARTIFACT_GET,
        HOST_ARTIFACT_PUT,
        HOST_TRACE_QUERY,
        HOST_CONFIG_GET,
    ];
}

const SCHEMA_BASE_URI: &str = "https://myriad.dev/protocol/plugin/v1/";

fn build_schema<T: JsonSchema>(filename: &str, title: &str) -> Value {
    let mut val = serde_json::to_value(schema_for!(T)).expect("schema serialization never fails");
    if let Some(obj) = val.as_object_mut() {
        obj.insert(
            "$id".into(),
            Value::String(format!("{SCHEMA_BASE_URI}{filename}")),
        );
        obj.insert("title".into(), Value::String(title.to_string()));
    }
    val
}

/// 生成 `protocol/plugin/v1/` 下的全部规范 JSON Schema 文档（文件名 -> JSON Value）。
/// 与仓库内受保护的 `protocol/plugin/v1/*.schema.json` 进行逐字节结构比对，任何漂移都会导致测试失败。
pub fn protocol_schemas() -> Vec<(&'static str, Value)> {
    let files: Vec<(&'static str, Value)> = vec![
        (
            "common.schema.json",
            build_schema::<CommonSchemaBundle>(
                "common.schema.json",
                "Myriad Plugin Protocol v1.0 — Common JSON-RPC & Artifact Types",
            ),
        ),
        (
            "lifecycle.schema.json",
            build_schema::<LifecycleSchemaBundle>(
                "lifecycle.schema.json",
                "Myriad Plugin Protocol v1.0 — Lifecycle, Handshake, Ping & Cancel",
            ),
        ),
        (
            "hook.schema.json",
            build_schema::<HookSchemaBundle>(
                "hook.schema.json",
                "Myriad Plugin Protocol v1.0 — Hook Capability",
            ),
        ),
        (
            "observer.schema.json",
            build_schema::<ObserverSchemaBundle>(
                "observer.schema.json",
                "Myriad Plugin Protocol v1.0 — Observer Capability",
            ),
        ),
        (
            "channel.schema.json",
            build_schema::<ChannelSchemaBundle>(
                "channel.schema.json",
                "Myriad Plugin Protocol v1.0 — Channel Capability",
            ),
        ),
        (
            "model.schema.json",
            build_schema::<ModelSchemaBundle>(
                "model.schema.json",
                "Myriad Plugin Protocol v1.0 — Model Capability",
            ),
        ),
        (
            "memory.schema.json",
            build_schema::<MemorySchemaBundle>(
                "memory.schema.json",
                "Myriad Plugin Protocol v1.0 — Memory Capability",
            ),
        ),
        (
            "card.schema.json",
            build_schema::<CardSchemaBundle>(
                "card.schema.json",
                "Myriad Plugin Protocol v1.0 — Card Capability",
            ),
        ),
        (
            "host.schema.json",
            build_schema::<HostSchemaBundle>(
                "host.schema.json",
                "Myriad Plugin Protocol v1.0 — Host Services",
            ),
        ),
        (
            "manifest.schema.json",
            build_schema::<PluginManifest>(
                "manifest.schema.json",
                "Myriad Plugin Protocol v1.0 — Plugin Manifest (myriad-plugin.toml)",
            ),
        ),
        (
            "plugins-lock.schema.json",
            build_schema::<PluginsLock>(
                "plugins-lock.schema.json",
                "Myriad Plugin Protocol v1.0 — Plugins Lockfile (plugins.lock)",
            ),
        ),
    ];

    let schema_names: Vec<&str> = files.iter().map(|(name, _)| *name).collect();
    let index = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "$id": format!("{SCHEMA_BASE_URI}index.schema.json"),
        "title": "Myriad Plugin Protocol v1.0 — Schema Index",
        "x-protocol": {
            "version": PLUGIN_PROTOCOL_VERSION,
            "major": PLUGIN_PROTOCOL_MAJOR,
            "minor": PLUGIN_PROTOCOL_MINOR,
            "max_message_bytes": MAX_MESSAGE_BYTES,
            "artifact_handle_threshold_bytes": ARTIFACT_HANDLE_THRESHOLD_BYTES,
            "handshake_timeout_secs": HANDSHAKE_TIMEOUT_SECS,
            "heartbeat_interval_secs": HEARTBEAT_INTERVAL_SECS,
            "heartbeat_timeout_secs": HEARTBEAT_TIMEOUT_SECS,
            "heartbeat_max_misses": HEARTBEAT_MAX_MISSES,
            "default_hook_priority": DEFAULT_HOOK_PRIORITY,
            "default_hook_timeout_secs": DEFAULT_HOOK_TIMEOUT_SECS,
            "max_hook_timeout_secs": MAX_HOOK_TIMEOUT_SECS,
            "plugin_name_regex": PLUGIN_NAME_REGEX,
            "methods": methods::ALL,
            "error_codes": {
                "parse_error": error_code::PARSE_ERROR,
                "invalid_request": error_code::INVALID_REQUEST,
                "method_not_found": error_code::METHOD_NOT_FOUND,
                "invalid_params": error_code::INVALID_PARAMS,
                "internal_error": error_code::INTERNAL_ERROR,
                "permission_denied": error_code::PERMISSION_DENIED,
                "timeout": error_code::TIMEOUT,
                "unsupported_protocol_or_capability": error_code::UNSUPPORTED_PROTOCOL_OR_CAPABILITY,
                "message_too_large": error_code::MESSAGE_TOO_LARGE,
                "budget_exceeded": error_code::BUDGET_EXCEEDED,
                "dependency_unavailable": error_code::DEPENDENCY_UNAVAILABLE,
                "shutting_down": error_code::SHUTTING_DOWN,
                "cancelled": error_code::CANCELLED
            },
            "schemas": schema_names
        }
    });

    let mut all = files;
    all.push(("index.schema.json", index));
    all
}
