//! P2-5 老配置 `[mcp.*]` 归位为兼容工具插件（总纲 §5.10、02 插件协议 §1.2 & §11）：
//!
//! 现有 `config.toml` 中的每个 `[mcp.<名字>]` 服务无需任何改动，自动作为仅提供 `tools` 能力的
//! 兼容内置插件（`legacy-mcp-<名字>`）登记到 `PluginHost`：
//! - 工具通过 `PluginRegistry` + `UndoTable` 统一注册与可逆卸载；
//! - 保留原有代际号（`generation`）热重载防竞态语义、重复服务名报错与实时掉线检测（`server.problem()`）；
//! - 停用该兼容插件或核心关机时自动撤销其全部工具并 `retire()` 底层 MCP 进程/连接。

use crate::host::{PluginState, PluginStatus};
use crate::undo::UndoTable;
use sa_protocol::{McpServerInfo, McpState};
use sa_tools::mcp::{McpServer, McpSpec};
use sha2::{Digest, Sha256};
use std::sync::Arc;

/// 兼容 `[mcp.*]` 内置工具插件保留前缀。
pub const LEGACY_MCP_PLUGIN_PREFIX: &str = "legacy-mcp-";
/// 兼容 `[mcp.*]` 插件版本号。
pub const LEGACY_MCP_VERSION: &str = "1.0.0";

/// 将任意 `[mcp.<name>]` 服务名映射为合法的协议插件名（满足 `^[a-z][a-z0-9-]{1,40}$`）。
///
/// - 若原名本身已是合法小写 ASCII slug 且总长 `<= 41`，直接生成 `legacy-mcp-<name>`；
/// - 否则做安全规范化并附带 8 位 SHA-256 摘要，保证零碰撞且严格符合清单命名规则。
pub fn legacy_mcp_plugin_name(server_name: &str) -> String {
    let trimmed = server_name.trim();
    let is_plain_slug = !trimmed.is_empty()
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !trimmed.starts_with('-')
        && !trimmed.ends_with('-')
        && LEGACY_MCP_PLUGIN_PREFIX.len() + trimmed.len() <= 41;
    if is_plain_slug {
        return format!("{LEGACY_MCP_PLUGIN_PREFIX}{trimmed}");
    }

    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in trimmed.chars() {
        let low = ch.to_ascii_lowercase();
        if low.is_ascii_lowercase() || low.is_ascii_digit() {
            slug.push(low);
            prev_dash = false;
        } else if !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 18 {
            break;
        }
    }
    let slug = slug.trim_matches('-');
    let hash = hex::encode(Sha256::digest(server_name.as_bytes()));
    let short_hash = &hash[..8];
    if slug.is_empty() {
        format!("{LEGACY_MCP_PLUGIN_PREFIX}srv-{short_hash}")
    } else {
        format!("{LEGACY_MCP_PLUGIN_PREFIX}{slug}-{short_hash}")
    }
}

/// 单个兼容 `[mcp.*]` 插件实例。
pub(crate) struct LegacyMcpEntry {
    pub plugin_name: String,
    pub server: Arc<McpServer>,
    pub info: McpServerInfo,
    pub undo: UndoTable,
}

impl LegacyMcpEntry {
    /// 实时状态投影：连上后若服务退出/断连，不能继续标成 Ready。
    pub fn live_info(&self) -> McpServerInfo {
        let mut info = self.info.clone();
        if info.state == McpState::Ready {
            if let Some(problem) = self.server.problem() {
                info.state = McpState::Failed;
                info.error = Some(problem);
            }
        }
        info
    }

    /// 转换为宿主统一插件状态（供 `PluginHost::status()` 展示）。
    pub fn live_plugin_status(&self) -> PluginStatus {
        let info = self.live_info();
        let (state, detail) = match info.state {
            McpState::Ready => (
                PluginState::Running,
                format!(
                    "兼容 MCP 插件（[mcp.{}]，{} 个工具）",
                    info.name,
                    info.tools.len()
                ),
            ),
            McpState::Connecting => (
                PluginState::Degraded,
                format!("兼容 MCP 插件（[mcp.{}]，正在连接）", info.name),
            ),
            McpState::Failed => (
                PluginState::Failed,
                info.error
                    .unwrap_or_else(|| format!("兼容 MCP 插件（[mcp.{}]）连接失败", info.name)),
            ),
        };
        PluginStatus {
            name: self.plugin_name.clone(),
            version: LEGACY_MCP_VERSION.into(),
            state,
            capabilities: vec!["tools".into()],
            detail,
        }
    }
}

/// 宿主内兼容 `[mcp.*]` 插件表（受同一把互斥锁保护以杜绝热重载代际竞态）。
#[derive(Default)]
pub(crate) struct LegacyMcpState {
    pub generation: u64,
    pub specs: Vec<McpSpec>,
    pub entries: Vec<LegacyMcpEntry>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_protocol::plugin::is_valid_plugin_name;

    #[test]
    fn legacy_mcp_plugin_names_are_valid_and_collision_free() {
        assert_eq!(legacy_mcp_plugin_name("demo"), "legacy-mcp-demo");
        assert!(is_valid_plugin_name(&legacy_mcp_plugin_name("demo")));

        let a = legacy_mcp_plugin_name("My_Server");
        let b = legacy_mcp_plugin_name("my-server");
        let c = legacy_mcp_plugin_name("中文服务名");
        let long = legacy_mcp_plugin_name(&"a".repeat(80));
        for n in [&a, &b, &c, &long] {
            assert!(is_valid_plugin_name(n), "invalid plugin name: {n}");
            assert!(n.starts_with(LEGACY_MCP_PLUGIN_PREFIX));
        }
        assert_ne!(a, b);
    }
}
