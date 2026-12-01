//! 插件锁定文件 `plugins.lock` 类型定义（02 插件协议 第 7.2 节）。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// `plugins.lock` 里的单个已安装插件锁定记录。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LockedPlugin {
    #[schemars(regex(pattern = r"^[a-z][a-z0-9-]{1,40}$"))]
    pub name: String,
    pub version: String,
    pub source: String,
    pub sha256: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub config: BTreeMap<String, Value>,
}

fn default_true() -> bool {
    true
}

/// 完整的 `plugins.lock` 文件结构（作为配置版本的一项随版本回滚）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PluginsLock {
    #[serde(default)]
    pub plugin: Vec<LockedPlugin>,
}
