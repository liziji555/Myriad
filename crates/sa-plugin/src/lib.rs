//! Myriad 插件宿主骨架（02 插件协议 第 2、3、6、7、11 节）：
//!
//! 负责插件的安装/卸载、`myriad-plugin.toml` 清单解析、`plugins.lock` 读写、独立子进程启动、
//! JSON-RPC 2.0 握手协商、心跳检测、请求取消（`$/cancel`）、优雅关闭，以及按倒序回滚的撤销表（UndoTable）。
//! 宿主不向插件暴露任何核心内部对象，插件仅通过 `sa_protocol::plugin` 协议边界通信。

pub mod admin;
pub mod compat;
pub mod host;
pub mod legacy_hooks;
pub mod legacy_mcp;
pub mod legacy_skills;
pub mod manifest;
pub mod resource;
pub mod supervisor;
pub mod transport;
pub mod undo;

pub use admin::{
    api_state, diff_new_permissions, is_reserved_builtin_plugin, manifest_capability_labels,
    manifest_config_schema, manifest_permissions_view, validate_config_values,
    PendingInstallManager,
};
pub use compat::{
    default_compat_host_config, schema_validator, test_plugin_directory, validate_schema_value,
    CompatCheckItem, CompatReport,
};
pub use host::{HostConfig, PluginHost, PluginState, PluginStatus, TraceSource};
pub use legacy_hooks::{PluginHookBackend, LEGACY_HOOKS_PLUGIN_NAME, LEGACY_HOOKS_VERSION};
pub use legacy_mcp::{legacy_mcp_plugin_name, LEGACY_MCP_PLUGIN_PREFIX, LEGACY_MCP_VERSION};
pub use legacy_skills::{MY_SKILLS_PLUGIN_NAME, MY_SKILLS_VERSION};
pub use manifest::{
    hash_directory, load_lock, load_manifest, save_lock, LOCK_FILENAME, MANIFEST_FILENAME,
};
pub use resource::{measure_process_tree, measure_process_trees, ProcessTreeUsage};
pub use supervisor::{
    truncate_json_value, truncate_output_text, CircuitBreaker, FailureAction, FaultPolicy,
    DEFAULT_CALL_TIMEOUT_SECS, DEFAULT_CIRCUIT_THRESHOLD, DEFAULT_CIRCUIT_WINDOW_SECS,
    DEFAULT_INITIAL_BACKOFF_SECS, DEFAULT_MAX_BACKOFF_SECS, DEFAULT_MAX_OUTPUT_BYTES,
    MAX_CALL_TIMEOUT_SECS,
};
pub use transport::{HostCallbacks, PluginProcess, ProcessConfig};
pub use undo::{
    DataAssetKind, PluginRegistry, RegisteredCard, RegisteredDataAsset, RegisteredHook,
    RegisteredObserver, UndoEntry, UndoTable,
};

use thiserror::Error;

/// 插件宿主统一错误类型。
#[derive(Debug, Error)]
pub enum PluginError {
    #[error("清单解析或校验失败：{0}")]
    InvalidManifest(String),

    #[error("协议版本或能力不兼容（-32003）：{0}")]
    Incompatible(String),

    #[error("没有这个插件：{0}")]
    NotFound(String),

    #[error("插件状态冲突：{0}")]
    Conflict(String),

    #[error("插件握手超时：{0}")]
    HandshakeTimeout(String),

    #[error("插件请求超时：{0}")]
    Timeout(String),

    #[error("插件请求已取消（-32800）：{0}")]
    Cancelled(String),

    #[error("插件消息超过大小上限（-32004）：{0}")]
    MessageTooLarge(String),

    #[error("插件返回 RPC 错误（{code}）：{message}")]
    Rpc {
        code: i32,
        message: String,
        retry_after_ms: Option<u64>,
    },

    #[error("插件进程异常或已退出：{0}")]
    Process(String),

    #[error("IO 错误：{0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, PluginError>;
