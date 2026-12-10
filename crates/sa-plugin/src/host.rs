//! `PluginHost` 宿主核心实现（02 插件协议 第 7、11 节）：
//!
//! 统一管理所有插件的安装、锁定（`plugins.lock`）、启用、停用、卸载、能力调用与状态事件广播。
//! 核心其余层只通过 `PluginHost` 与插件交互；停用或卸载时严格按倒序执行该插件的 `UndoTable`，
//! 保证其注册的钩子、观察器、工具、界面卡片与纯数据资产全部清零。

use crate::legacy_hooks::{
    execute_legacy_hook, legacy_rules_to_protocol_events, PluginHookBackend,
    LEGACY_HOOKS_PLUGIN_NAME, LEGACY_HOOKS_VERSION,
};
use crate::legacy_mcp::{
    legacy_mcp_plugin_name, LegacyMcpEntry, LegacyMcpState, LEGACY_MCP_PLUGIN_PREFIX,
    LEGACY_MCP_VERSION,
};
use crate::legacy_skills::{LegacySkillsEntry, MY_SKILLS_PLUGIN_NAME, MY_SKILLS_VERSION};
use crate::manifest::{
    copy_plugin_dir, hash_directory, load_installed_versions, load_lock, load_manifest,
    resolve_absolute_path, save_installed_versions, save_lock, InstalledVersionRecord,
};
use crate::resource::measure_process_trees;
use crate::supervisor::{
    truncate_json_value, truncate_output_text, CircuitBreaker, FailureAction, FaultPolicy,
};
use crate::transport::{
    default_host_capabilities, resolve_program, HostCallbacks, PluginProcess, ProcessConfig,
    MAX_STDERR_LOG_LINES,
};
use crate::undo::{DataAssetKind, PluginRegistry, UndoTable};
use crate::{PluginError, Result};
use async_trait::async_trait;
use sa_protocol::plugin::{
    error_code, is_safe_plugin_rel_path, is_valid_plugin_name, is_valid_semver, methods,
    protocol_req_matches, CardKind, CardShowParams, CardShowResult, CardUpdateParams, HookDecision,
    HookEvent, HookRunParams, HookRunResult, HostConfigGetParams, HostConfigGetResult, HostInfo,
    HostNotifyParams, LockedPlugin, NetworkPermission, ObserverJudgeParams, ObserverJudgeResult,
    PluginCapabilities, PluginManifest, PluginsLock, DEFAULT_HOOK_PRIORITY,
    DEFAULT_HOOK_TIMEOUT_SECS, HANDSHAKE_TIMEOUT_SECS, HEARTBEAT_INTERVAL_SECS,
    HEARTBEAT_MAX_MISSES, HEARTBEAT_TIMEOUT_SECS, MAX_HOOK_TIMEOUT_SECS, MAX_MESSAGE_BYTES,
    PLUGIN_PROTOCOL_MAJOR, PLUGIN_PROTOCOL_MINOR,
};
use sa_protocol::{McpServerInfo, McpState};
use sa_tools::mcp::{McpError, McpServer, McpSpec, McpTimeouts};
use sa_tools::Tool;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch, Mutex as AsyncMutex};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// 插件运行状态（框架总纲 第 5.6、5.9 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginState {
    Installed,
    Running,
    Degraded,
    Disabled,
    Incompatible,
    Failed,
}

/// 对外暴露的单个插件实时状态快照（供 `PluginUpdated` 事件、CLI 与插件页展示）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginStatus {
    pub name: String,
    pub version: String,
    pub state: PluginState,
    pub capabilities: Vec<String>,
    pub detail: String,
}

/// 宿主全局配置。
#[derive(Debug, Clone)]
pub struct HostConfig {
    pub host_info: HostInfo,
    pub locale: String,
    pub handshake_timeout: Duration,
    pub heartbeat_interval: Duration,
    pub heartbeat_timeout: Duration,
    pub heartbeat_max_misses: u32,
    pub default_call_timeout: Duration,
    pub max_message_bytes: usize,
    /// 故障隔离策略（退避重启、5 分钟 5 次熔断、资源巡检与输出截断上限，总纲 §5.7）。
    pub fault_policy: FaultPolicy,
    /// 按插件名记录经宿主/用户显式授权的密钥环境变量白名单（默认空，禁止插件清单自我授权读取宿主环境变量）。
    pub approved_secrets: BTreeMap<String, BTreeSet<String>>,
    pub extra_env: BTreeMap<String, String>,
}

impl Default for HostConfig {
    fn default() -> Self {
        let fault_policy = FaultPolicy::default();
        Self {
            host_info: HostInfo {
                name: "myriad".into(),
                version: env!("CARGO_PKG_VERSION").into(),
            },
            locale: "zh-CN".into(),
            handshake_timeout: Duration::from_secs(HANDSHAKE_TIMEOUT_SECS),
            heartbeat_interval: Duration::from_secs(HEARTBEAT_INTERVAL_SECS),
            heartbeat_timeout: Duration::from_secs(HEARTBEAT_TIMEOUT_SECS),
            heartbeat_max_misses: HEARTBEAT_MAX_MISSES,
            default_call_timeout: fault_policy.default_call_timeout,
            max_message_bytes: MAX_MESSAGE_BYTES,
            fault_policy,
            approved_secrets: BTreeMap::new(),
            extra_env: BTreeMap::new(),
        }
    }
}

#[derive(Clone)]
struct DesiredPluginSpec {
    name: String,
    generation: u64,
    version: String,
    plugin_dir: PathBuf,
    data_dir: PathBuf,
    manifest: PluginManifest,
    plugin_config: BTreeMap<String, Value>,
}

#[derive(Default)]
struct SupervisorEntry {
    breaker: CircuitBreaker,
    desired: Option<DesiredPluginSpec>,
    restart_task: Option<JoinHandle<()>>,
    /// 独立追踪所有正在后台停机收尾的退场实例，与重试定时器解耦；
    /// 任何生命周期操作（enable/restart/disable/remove/shutdown/自动重启）都必须等待其全部完成。
    retiring: Vec<watch::Receiver<bool>>,
}

struct SpawnFailure {
    err: PluginError,
    post_handshake_crash: bool,
}

struct PluginMcpInstance {
    server: Arc<McpServer>,
    spec: McpSpec,
    tools: Vec<String>,
}

struct RunningPlugin {
    instance_id: u64,
    active: Arc<AtomicBool>,
    version: String,
    plugin_dir: PathBuf,
    plugin_config: BTreeMap<String, Value>,
    manifest: PluginManifest,
    /// 按能力名映射到实际运行的进程（同 `command` 共享同一 `Arc<PluginProcess>`，符合 02 §6）。
    processes: BTreeMap<String, Arc<PluginProcess>>,
    /// 所有不重复进程列表，用于停用时逐一优雅关闭与日志汇总。
    unique_processes: Vec<Arc<PluginProcess>>,
    /// 标准 v1.0 插件声明 `[provides.tools]` 时连接的 MCP 服务实例列表（停用/卸载/回滚时一并 retire）。
    mcp_servers: Vec<PluginMcpInstance>,
    /// 本次运行隔离出来的只读包运行副本目录（`<plugins_dir>/<name>/.runtime/<ver>-<instance_id>/`），
    /// 避免语言运行时（如 Python `__pycache__`）污染已校验的不可变安装包目录；退场时自动清理。
    runtime_dir: Option<PathBuf>,
    /// 插件级聚合资源巡检任务（跨所有不同 `command` 与本地 MCP 子进程汇总 RSS 与进程数，统一执行清单 `[limits]`）。
    resource_task: Option<JoinHandle<()>>,
    negotiated: PluginCapabilities,
    undo: Arc<Mutex<UndoTable>>,
}

struct LegacyHooksEntry {
    runner: sa_tools::HookRunner,
    undo: UndoTable,
}

use crate::admin::is_reserved_builtin_plugin;

struct HostInner {
    plugins_dir: PathBuf,
    config: HostConfig,
    registry: Arc<PluginRegistry>,
    lifecycle_lock: AsyncMutex<()>,
    next_instance_id: AtomicU64,
    running: Mutex<BTreeMap<String, RunningPlugin>>,
    supervisors: Mutex<BTreeMap<String, SupervisorEntry>>,
    legacy_hooks: Mutex<Option<LegacyHooksEntry>>,
    legacy_skills: Mutex<Option<LegacySkillsEntry>>,
    /// 记住内置「我的技能」目录，允许停用后通过 `enable("my-skills")` 原地恢复。
    legacy_skills_dir: Mutex<Option<PathBuf>>,
    legacy_mcp: Mutex<LegacyMcpState>,
    statuses: Mutex<BTreeMap<String, PluginStatus>>,
    /// 跨实例保留的有界插件诊断与 stderr 历史日志（崩溃、重启或停用后仍可查看，卸载时清理）。
    log_history: Mutex<BTreeMap<String, VecDeque<String>>>,
    notifications: Mutex<Vec<(String, HostNotifyParams)>>,
    events: broadcast::Sender<PluginStatus>,
    trace_source: Mutex<Option<TraceSource>>,
    artifacts: Mutex<Option<Arc<sa_tools::ArtifactStore>>>,
}

/// `host/trace/query` 的数据来源：主控把轨迹检索接进来，没接时返回空。
pub type TraceSource =
    Arc<dyn Fn(sa_protocol::plugin::HostTraceQueryParams) -> Vec<Value> + Send + Sync>;

/// Myriad 插件宿主（02 插件协议 第 11 节）。
#[derive(Clone)]
pub struct PluginHost {
    inner: Arc<HostInner>,
}

impl PluginHost {
    pub fn new(plugins_dir: impl Into<PathBuf>, config: HostConfig) -> Self {
        let raw_dir = plugins_dir.into();
        let abs_dir = resolve_absolute_path(&raw_dir).unwrap_or(raw_dir);
        let (events, _) = broadcast::channel(128);
        Self {
            inner: Arc::new(HostInner {
                plugins_dir: abs_dir,
                config,
                registry: Arc::new(PluginRegistry::new()),
                lifecycle_lock: AsyncMutex::new(()),
                next_instance_id: AtomicU64::new(1),
                running: Mutex::new(BTreeMap::new()),
                supervisors: Mutex::new(BTreeMap::new()),
                legacy_hooks: Mutex::new(None),
                legacy_skills: Mutex::new(None),
                legacy_skills_dir: Mutex::new(None),
                legacy_mcp: Mutex::new(LegacyMcpState::default()),
                statuses: Mutex::new(BTreeMap::new()),
                log_history: Mutex::new(BTreeMap::new()),
                notifications: Mutex::new(Vec::new()),
                events,
                trace_source: Mutex::new(None),
                artifacts: Mutex::new(None),
            }),
        }
    }

    /// 接上 `host/trace/query` 的数据来源（只有声明了 `permissions.trace.read` 的插件能查）。
    pub fn set_trace_source(&self, source: TraceSource) {
        *self.inner.trace_source.lock().unwrap() = Some(source);
    }

    /// 接上 `host/artifact/get`、`host/artifact/put` 用的产物库。
    pub fn set_artifacts(&self, store: Arc<sa_tools::ArtifactStore>) {
        *self.inner.artifacts.lock().unwrap() = Some(store);
    }

    pub fn plugins_dir(&self) -> &Path {
        &self.inner.plugins_dir
    }

    pub fn registry(&self) -> &Arc<PluginRegistry> {
        &self.inner.registry
    }

    pub fn subscribe(&self) -> broadcast::Receiver<PluginStatus> {
        self.inner.events.subscribe()
    }

    /// 获取插件通过 `host/notify` 发出的全部通知记录。
    pub fn notifications(&self) -> Vec<(String, HostNotifyParams)> {
        self.inner.notifications.lock().unwrap().clone()
    }

    /// 返回当前已注册的全部插件工具（02 第 11 节 `tools(&self)`）。
    pub fn tools(&self) -> Vec<Arc<dyn Tool>> {
        self.inner.registry.tools()
    }

    /// 返回所有已知插件的实时状态列表（包含标准 v1.0 插件、内置「我的技能」以及兼容钩子/MCP 插件，
    /// 并实时反映运行中 MCP 服务的健康状态）。
    pub fn status(&self) -> Vec<PluginStatus> {
        let mut by_name = self.inner.statuses.lock().unwrap().clone();
        {
            let running = self.inner.running.lock().unwrap();
            for (name, entry) in running.iter() {
                if let Some(problem) = entry.mcp_servers.iter().find_map(|m| m.server.problem()) {
                    if let Some(st) = by_name.get_mut(name) {
                        st.state = PluginState::Failed;
                        st.detail = problem;
                    }
                }
            }
        }
        {
            let legacy_mcp = self.inner.legacy_mcp.lock().unwrap();
            for entry in &legacy_mcp.entries {
                let st = entry.live_plugin_status();
                by_name.insert(st.name.clone(), st);
            }
        }
        by_name.into_values().collect()
    }

    /// 读取指定插件的诊断与 stderr 日志（包含崩溃/停用前归档的历史日志与当前运行中进程日志，最多保留最近 500 行）。
    pub fn logs(&self, name: &str) -> Vec<String> {
        let mut combined: Vec<String> = self
            .inner
            .log_history
            .lock()
            .unwrap()
            .get(name)
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default();
        let live: Vec<String> = {
            let running = self.inner.running.lock().unwrap();
            running
                .get(name)
                .map(|entry| {
                    entry
                        .unique_processes
                        .iter()
                        .flat_map(|p| p.logs())
                        .collect()
                })
                .unwrap_or_default()
        };
        combined.extend(live);
        if combined.len() > MAX_STDERR_LOG_LINES {
            let drop_n = combined.len() - MAX_STDERR_LOG_LINES;
            combined.drain(..drop_n);
        }
        combined
    }

    /// 从本地目录安装一个插件：校验 `myriad-plugin.toml`、计算 SHA-256、复制到 `<plugins_dir>/<name>/<version>/`、
    /// 创建共享 `data/` 目录并写入 `plugins.lock`（默认不自动启动，需调用 `enable`）。
    pub async fn install_dir(&self, source_dir: &Path) -> Result<PluginManifest> {
        let label = format!("path:{}", source_dir.display());
        self.install_dir_with_source(source_dir, &label).await
    }

    /// 从本地目录（或两阶段暂存目录）安装插件，并在 `.installed.toml` / `plugins.lock` 中记录真实来源标签。
    pub async fn install_dir_with_source(
        &self,
        source_dir: &Path,
        source_label: &str,
    ) -> Result<PluginManifest> {
        let _guard = self.inner.lifecycle_lock.lock().await;
        let manifest = load_manifest(source_dir)?;
        if is_reserved_builtin_plugin(&manifest.plugin.name) {
            return Err(PluginError::InvalidManifest(format!(
                "插件名「{}」为内置兼容插件保留名称",
                manifest.plugin.name
            )));
        }
        let running_ver = self
            .inner
            .running
            .lock()
            .unwrap()
            .get(&manifest.plugin.name)
            .map(|r| r.version.clone());
        let mut lock = load_lock(&self.inner.plugins_dir)?;
        let locked_enabled_ver = lock
            .plugin
            .iter()
            .find(|p| p.name == manifest.plugin.name && p.enabled)
            .map(|p| p.version.clone());
        // 正在运行或在锁文件中已启用的同一版本目录保持不可变，防止同版本原地覆盖导致
        // 运行中回滚失效或离线覆盖后 plugins.lock SHA-256 校验失败。
        if running_ver.as_deref() == Some(manifest.plugin.version.as_str())
            || locked_enabled_ver.as_deref() == Some(manifest.plugin.version.as_str())
        {
            return Err(PluginError::InvalidManifest(format!(
                "插件「{}@{}」当前处于启用状态，不允许原地覆盖同版本目录；请先停用或安装新版本号",
                manifest.plugin.name, manifest.plugin.version
            )));
        }
        let sha256 = hash_directory(source_dir)?;
        let plugin_root = self.inner.plugins_dir.join(&manifest.plugin.name);
        let version_dir = plugin_root.join(&manifest.plugin.version);
        let data_dir = plugin_root.join("data");

        copy_plugin_dir(source_dir, &version_dir)?;
        std::fs::create_dir_all(&data_dir)?;

        let mut versions = load_installed_versions(&plugin_root)?;
        versions.versions.insert(
            manifest.plugin.version.clone(),
            InstalledVersionRecord {
                source: source_label.to_string(),
                sha256: sha256.clone(),
            },
        );
        save_installed_versions(&plugin_root, &versions)?;

        let mut keep_active_selection = running_ver.is_some();
        if let Some(existing) = lock
            .plugin
            .iter_mut()
            .find(|p| p.name == manifest.plugin.name)
        {
            if existing.enabled {
                keep_active_selection = true;
            }
            // 若该插件当前正在运行或已在 plugins.lock 中处于启用状态，仅落盘新版本包与 .installed.toml，
            // 不提前改写 plugins.lock 的激活版本（避免离线 `--no-enable` 升级在下次重启时意外激活，
            // 以及避免新版本启动失败回滚时锁文件漂移）。
            if !keep_active_selection {
                existing.version = manifest.plugin.version.clone();
                existing.source = source_label.to_string();
                existing.sha256 = sha256;
            }
        } else {
            lock.plugin.push(LockedPlugin {
                name: manifest.plugin.name.clone(),
                version: manifest.plugin.version.clone(),
                source: source_label.to_string(),
                sha256,
                enabled: false,
                config: BTreeMap::new(),
            });
        }
        save_lock(&self.inner.plugins_dir, &lock)?;

        if !keep_active_selection {
            self.set_status(PluginStatus {
                name: manifest.plugin.name.clone(),
                version: manifest.plugin.version.clone(),
                state: PluginState::Installed,
                capabilities: vec![],
                detail: "已安装，待启用".into(),
            });
        }

        Ok(manifest)
    }

    /// 列出已安装在 `<plugins_dir>/<name>/` 下的全部合法语义化版本号。
    pub fn installed_versions(&self, name: &str) -> Vec<String> {
        if !is_valid_plugin_name(name) || is_reserved_builtin_plugin(name) {
            return Vec::new();
        }
        let plugin_root = self.inner.plugins_dir.join(name);
        let mut versions = BTreeSet::new();
        if let Ok(records) = load_installed_versions(&plugin_root) {
            for ver in records.versions.keys() {
                if is_valid_semver(ver)
                    && plugin_root
                        .join(ver)
                        .join(crate::MANIFEST_FILENAME)
                        .is_file()
                {
                    versions.insert(ver.clone());
                }
            }
        }
        if let Ok(entries) = std::fs::read_dir(&plugin_root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if let Some(ver) = entry.file_name().to_str() {
                        if is_valid_semver(ver) && path.join(crate::MANIFEST_FILENAME).is_file() {
                            versions.insert(ver.to_string());
                        }
                    }
                }
            }
        }
        let mut out: Vec<String> = versions.into_iter().collect();
        out.sort_by(|a, b| compare_semver_desc(a, b));
        out
    }

    /// 读取指定插件（可选指定版本）的清单。
    pub fn plugin_manifest(&self, name: &str, version: Option<&str>) -> Option<PluginManifest> {
        if !is_valid_plugin_name(name) || is_reserved_builtin_plugin(name) {
            return None;
        }
        if version.is_none() {
            if let Some(running) = self.inner.running.lock().unwrap().get(name) {
                return Some(running.manifest.clone());
            }
        }
        let resolved_ver = version
            .map(str::to_string)
            .or_else(|| {
                load_lock(&self.inner.plugins_dir)
                    .ok()
                    .and_then(|l| l.plugin.into_iter().find(|p| p.name == name))
                    .map(|p| p.version)
            })
            .or_else(|| self.installed_versions(name).into_iter().next())?;
        if !is_valid_semver(&resolved_ver) {
            return None;
        }
        load_manifest(&self.inner.plugins_dir.join(name).join(&resolved_ver)).ok()
    }

    /// 读取指定插件当前的配置键值对（优先取 `plugins.lock`，回退到运行中实例）。
    pub fn plugin_config(&self, name: &str) -> BTreeMap<String, Value> {
        if let Ok(lock) = load_lock(&self.inner.plugins_dir) {
            if let Some(entry) = lock.plugin.into_iter().find(|p| p.name == name) {
                return entry.config;
            }
        }
        self.inner
            .running
            .lock()
            .unwrap()
            .get(name)
            .map(|r| r.plugin_config.clone())
            .unwrap_or_default()
    }

    /// 切换已安装插件的版本（05-接口 `POST /api/plugins/{name}/version`）：
    /// - 若插件当前正在运行或在锁文件中为 `enabled = true`，执行带自动回滚的热切换；
    /// - 若插件当前为停用/未启用状态，校验新版本清单与 SHA-256 后更新 `plugins.lock`。
    pub async fn switch_version(&self, name: &str, version: &str) -> Result<PluginStatus> {
        let _guard = self.inner.lifecycle_lock.lock().await;
        if !is_valid_plugin_name(name) {
            return Err(PluginError::InvalidManifest(format!(
                "非法插件名称「{name}」"
            )));
        }
        if is_reserved_builtin_plugin(name) {
            return Err(PluginError::Conflict(format!(
                "内置兼容插件「{name}」不支持切换版本"
            )));
        }
        if !is_valid_semver(version) {
            return Err(PluginError::InvalidManifest(format!(
                "非法插件版本号「{version}」"
            )));
        }
        let plugin_root = self.inner.plugins_dir.join(name);
        let version_dir = plugin_root.join(version);
        if !version_dir.is_dir() {
            return Err(PluginError::NotFound(format!(
                "插件「{name}」未安装版本 {version}"
            )));
        }
        let lock = load_lock(&self.inner.plugins_dir)?;
        let is_active = self.inner.running.lock().unwrap().contains_key(name)
            || lock.plugin.iter().any(|p| p.name == name && p.enabled);
        if is_active {
            return self.enable_inner(name, Some(version), None, true).await;
        }

        let manifest = load_manifest(&version_dir)?;
        if manifest.plugin.name != name {
            return Err(PluginError::InvalidManifest(format!(
                "目录插件名「{name}」与清单 plugin.name「{}」不一致",
                manifest.plugin.name
            )));
        }
        if !protocol_req_matches(
            &manifest.requires.protocol,
            PLUGIN_PROTOCOL_MAJOR,
            PLUGIN_PROTOCOL_MINOR,
        ) {
            return Err(PluginError::Incompatible(format!(
                "插件要求协议「{}」，当前宿主为 {}.{}",
                manifest.requires.protocol, PLUGIN_PROTOCOL_MAJOR, PLUGIN_PROTOCOL_MINOR
            )));
        }
        let installed = load_installed_versions(&plugin_root)?;
        let actual_sha = hash_directory(&version_dir)?;
        if let Some(rec) = installed.versions.get(version) {
            if !rec.sha256.is_empty() && rec.sha256 != actual_sha {
                return Err(PluginError::InvalidManifest(format!(
                    "插件「{name}@{version}」SHA-256 校验失败"
                )));
            }
        }
        let source = installed
            .versions
            .get(version)
            .map(|r| r.source.clone())
            .unwrap_or_else(|| format!("local:{name}@{version}"));

        let mut lock = lock;
        if let Some(entry) = lock.plugin.iter_mut().find(|p| p.name == name) {
            entry.version = version.to_string();
            entry.source = source;
            entry.sha256 = actual_sha;
        } else {
            lock.plugin.push(LockedPlugin {
                name: name.to_string(),
                version: version.to_string(),
                source,
                sha256: actual_sha,
                enabled: false,
                config: BTreeMap::new(),
            });
        }
        save_lock(&self.inner.plugins_dir, &lock)?;

        let status = PluginStatus {
            name: name.to_string(),
            version: version.to_string(),
            state: PluginState::Disabled,
            capabilities: vec![],
            detail: format!("已切换至版本 {version}（未启用）"),
        };
        self.set_status(status.clone());
        Ok(status)
    }

    /// 更新已安装插件的配置（05-接口 `PUT /api/plugins/{name}/config`）：
    /// 校验配置类型、写入 `plugins.lock`，若插件正在运行则用新配置热重启（失败自动回滚配置）。
    pub async fn set_config(
        &self,
        name: &str,
        config: BTreeMap<String, Value>,
    ) -> Result<PluginStatus> {
        self.apply_config_change(name, config, &[], false).await
    }

    /// 原子增量合并插件配置：在 `lifecycle_lock` 下读取最新 `plugins.lock` 配置，
    /// 仅覆盖 `updates` 中的键并删除 `unset` 中的键，保留所有未展示或并发修改的其余配置项。
    pub async fn patch_config(
        &self,
        name: &str,
        updates: BTreeMap<String, Value>,
        unset: &[String],
    ) -> Result<PluginStatus> {
        self.apply_config_change(name, updates, unset, true).await
    }

    async fn apply_config_change(
        &self,
        name: &str,
        incoming: BTreeMap<String, Value>,
        unset: &[String],
        merge: bool,
    ) -> Result<PluginStatus> {
        let _guard = self.inner.lifecycle_lock.lock().await;
        if !is_valid_plugin_name(name) {
            return Err(PluginError::InvalidManifest(format!(
                "非法插件名称「{name}」"
            )));
        }
        if is_reserved_builtin_plugin(name) {
            return Err(PluginError::Conflict(format!(
                "内置兼容插件「{name}」请通过 config.toml 修改配置"
            )));
        }
        let mut lock = load_lock(&self.inner.plugins_dir)?;
        let Some(entry) = lock.plugin.iter_mut().find(|p| p.name == name) else {
            return Err(PluginError::NotFound(name.to_string()));
        };
        let version = entry.version.clone();
        let was_enabled = entry.enabled;
        let previous_config = entry.config.clone();

        let next_config = if merge {
            let mut merged = previous_config.clone();
            for key in unset {
                merged.remove(key);
            }
            for (k, v) in incoming {
                merged.insert(k, v);
            }
            merged
        } else {
            incoming
        };

        if let Some(manifest) = self.plugin_manifest(name, Some(&version)) {
            crate::admin::validate_config_values(&manifest, &next_config)?;
        }

        entry.config = next_config;
        save_lock(&self.inner.plugins_dir, &lock)?;

        let is_running = self.inner.running.lock().unwrap().contains_key(name);
        if is_running || was_enabled {
            match self.enable_inner(name, Some(&version), None, true).await {
                Ok(st) => Ok(st),
                Err(err) => {
                    if let Ok(mut rollback_lock) = load_lock(&self.inner.plugins_dir) {
                        if let Some(item) = rollback_lock.plugin.iter_mut().find(|p| p.name == name)
                        {
                            item.config = previous_config;
                            let _ = save_lock(&self.inner.plugins_dir, &rollback_lock);
                        }
                    }
                    Err(err)
                }
            }
        } else {
            let st = self
                .status()
                .into_iter()
                .find(|s| s.name == name)
                .unwrap_or(PluginStatus {
                    name: name.to_string(),
                    version,
                    state: PluginState::Disabled,
                    capabilities: vec![],
                    detail: "已更新配置（未启用）".into(),
                });
            Ok(st)
        }
    }

    /// 汇总全部已知插件的完整展示摘要（供 `GET /api/plugins` 与 `sa plugin list` 使用）。
    pub fn summaries(&self) -> Vec<sa_protocol::PluginSummary> {
        let mut by_name: BTreeMap<String, PluginStatus> = self
            .status()
            .into_iter()
            .map(|s| (s.name.clone(), s))
            .collect();
        let lock = load_lock(&self.inner.plugins_dir).unwrap_or_default();
        let mut lock_by_name: BTreeMap<String, LockedPlugin> = BTreeMap::new();
        for item in lock.plugin {
            by_name
                .entry(item.name.clone())
                .or_insert_with(|| PluginStatus {
                    name: item.name.clone(),
                    version: item.version.clone(),
                    state: if item.enabled {
                        PluginState::Disabled
                    } else {
                        PluginState::Installed
                    },
                    capabilities: vec![],
                    detail: if item.enabled {
                        "待加载".into()
                    } else {
                        "已停用".into()
                    },
                });
            lock_by_name.insert(item.name.clone(), item);
        }

        let mut out = Vec::with_capacity(by_name.len());
        for (name, st) in by_name {
            let builtin = is_reserved_builtin_plugin(&name);
            let manifest = if builtin {
                None
            } else {
                self.plugin_manifest(&name, Some(&st.version))
                    .or_else(|| self.plugin_manifest(&name, None))
            };
            let (description, origin, permissions, config_schema, capabilities) = if builtin {
                let (desc, perms) = crate::admin::builtin_metadata(&name).unwrap_or_else(|| {
                    (
                        "内置兼容插件".into(),
                        sa_protocol::PluginPermissionView {
                            enforcement: "builtin".into(),
                            ..Default::default()
                        },
                    )
                });
                (
                    desc,
                    "builtin".into(),
                    perms,
                    Vec::new(),
                    st.capabilities.clone(),
                )
            } else if let Some(ref m) = manifest {
                let caps = if st.capabilities.is_empty() {
                    crate::admin::manifest_capability_labels(m)
                } else {
                    st.capabilities.clone()
                };
                (
                    m.plugin.description.clone().unwrap_or_default(),
                    crate::admin::manifest_origin_label(m.plugin.origin),
                    crate::admin::manifest_permissions_view(&m.permissions),
                    crate::admin::manifest_config_schema(m),
                    caps,
                )
            } else {
                (
                    String::new(),
                    "human".into(),
                    sa_protocol::PluginPermissionView {
                        enforcement: "declared_only".into(),
                        ..Default::default()
                    },
                    Vec::new(),
                    st.capabilities.clone(),
                )
            };
            let installed_versions = if builtin {
                vec![st.version.clone()]
            } else {
                let mut vers = self.installed_versions(&name);
                if !vers.contains(&st.version) && !st.version.is_empty() {
                    vers.push(st.version.clone());
                }
                vers
            };
            let config_map = lock_by_name
                .get(&name)
                .map(|l| l.config.clone())
                .unwrap_or_else(|| self.plugin_config(&name));
            let config_val = Value::Object(config_map.into_iter().collect());

            out.push(sa_protocol::PluginSummary {
                name: name.clone(),
                version: st.version,
                description,
                origin,
                builtin,
                state: crate::admin::api_state(st.state),
                capabilities,
                detail: st.detail,
                installed_versions,
                permissions,
                config_schema,
                config: config_val,
                circuit_tripped: self.is_circuit_tripped(&name),
            });
        }
        // 标准插件排前面，内置兼容插件排后面，同类按名字升序。
        out.sort_by(|a, b| a.builtin.cmp(&b.builtin).then_with(|| a.name.cmp(&b.name)));
        out
    }

    /// 获取单个插件的完整展示摘要。
    pub fn summary(&self, name: &str) -> Option<sa_protocol::PluginSummary> {
        self.summaries().into_iter().find(|p| p.name == name)
    }

    /// 读取磁盘上的 `plugins.lock` 并加载启用其中标记为 `enabled = true` 的全部插件。
    pub async fn load(&self) -> Result<Vec<PluginStatus>> {
        let _guard = self.inner.lifecycle_lock.lock().await;
        let lock = load_lock(&self.inner.plugins_dir)?;
        Ok(self.load_lock_locked(&lock).await)
    }

    /// 按给定的 `PluginsLock` 批量加载插件（单个插件失败不影响其他插件与宿主稳定性）。
    pub async fn load_lock(&self, lock: &PluginsLock) -> Vec<PluginStatus> {
        let _guard = self.inner.lifecycle_lock.lock().await;
        self.load_lock_locked(lock).await
    }

    async fn load_lock_locked(&self, lock: &PluginsLock) -> Vec<PluginStatus> {
        let mut results = Vec::new();
        for item in &lock.plugin {
            if !item.enabled {
                // 通过不写盘的停用路径彻底清除监督器与退避定时器，并等待退场进程完全退出，
                // 防止快照停用后原退避任务复活旧插件。
                let _ = self.disable_inner(&item.name, false).await;
                let st = PluginStatus {
                    name: item.name.clone(),
                    version: item.version.clone(),
                    state: PluginState::Disabled,
                    capabilities: vec![],
                    detail: "已停用".into(),
                };
                self.set_status(st.clone());
                results.push(st);
                continue;
            }
            match self
                .enable_inner(&item.name, Some(&item.version), Some(item), false)
                .await
            {
                Ok(st) => results.push(st),
                Err(err) => {
                    // 快照应用失败时必须如实汇报被请求版本的失败详情，
                    // 不得复用仍在运行的旧版本 Running 状态把快照失败隐藏掉。
                    let state = match &err {
                        PluginError::Incompatible(_) => PluginState::Incompatible,
                        _ => PluginState::Failed,
                    };
                    results.push(PluginStatus {
                        name: item.name.clone(),
                        version: item.version.clone(),
                        state,
                        capabilities: vec![],
                        detail: err.to_string(),
                    });
                }
            }
        }
        results
    }

    /// 启用并启动已安装的插件，完成握手协商并登记撤销表；同时将 `plugins.lock` 更新为 `enabled = true`。
    pub async fn enable(&self, name: &str, version: Option<&str>) -> Result<PluginStatus> {
        let _guard = self.inner.lifecycle_lock.lock().await;
        self.enable_inner(name, version, None, true).await
    }

    /// 重新启用被停用的内置纯数据插件 `my-skills`（保留 `PluginHost::enable` 对保留名称的独占拒绝约束，
    /// 供插件管理接口 `/api/plugins/my-skills/enable` 恢复使用）。
    pub async fn restore_builtin(&self, name: &str, version: Option<&str>) -> Result<PluginStatus> {
        let _guard = self.inner.lifecycle_lock.lock().await;
        if name != MY_SKILLS_PLUGIN_NAME {
            return Err(PluginError::Conflict(format!(
                "内置兼容插件「{name}」由 config.toml 自动管理，请在「技能和 MCP」页通过热重载恢复"
            )));
        }
        if let Some(requested) = version {
            if requested != MY_SKILLS_VERSION {
                return Err(PluginError::NotFound(format!(
                    "内置插件「{name}」没有版本 {requested}"
                )));
            }
        }
        let dir = self.inner.legacy_skills_dir.lock().unwrap().clone();
        let Some(dir) = dir else {
            return Err(PluginError::NotFound(format!(
                "内置插件「{name}」尚未初始化技能目录"
            )));
        };
        self.register_my_skills(dir);
        self.status()
            .into_iter()
            .find(|s| s.name == MY_SKILLS_PLUGIN_NAME)
            .ok_or_else(|| PluginError::NotFound(name.to_string()))
    }

    /// 手动重启已安装插件（重置熔断器与退避计数，供操作者从熔断状态恢复，总纲 §5.7）。
    pub async fn restart(&self, name: &str) -> Result<PluginStatus> {
        if name == MY_SKILLS_PLUGIN_NAME {
            return self.restore_builtin(name, None).await;
        }
        let _guard = self.inner.lifecycle_lock.lock().await;
        self.reset_supervisor(name);
        self.enable_inner(name, None, None, true).await
    }

    /// 查询指定插件是否处于熔断状态。
    pub fn is_circuit_tripped(&self, name: &str) -> bool {
        self.inner
            .supervisors
            .lock()
            .unwrap()
            .get(name)
            .is_some_and(|s| s.breaker.is_tripped())
    }

    async fn enable_inner(
        &self,
        name: &str,
        version: Option<&str>,
        override_locked: Option<&LockedPlugin>,
        persist_lock: bool,
    ) -> Result<PluginStatus> {
        if !is_valid_plugin_name(name) {
            return Err(PluginError::InvalidManifest(format!(
                "非法插件名称「{name}」"
            )));
        }
        if is_reserved_builtin_plugin(name) {
            return Err(PluginError::Conflict(format!(
                "内置兼容插件「{name}」由核心配置自动管理，不可通过 plugins.lock 直接启用"
            )));
        }

        let already_running = self.inner.running.lock().unwrap().contains_key(name);
        let disk_lock = if override_locked.is_none() {
            Some(load_lock(&self.inner.plugins_dir)?)
        } else {
            None
        };
        let disk_entry = disk_lock
            .as_ref()
            .and_then(|l| l.plugin.iter().find(|p| p.name == name));

        let ver = version
            .map(str::to_string)
            .or_else(|| override_locked.map(|p| p.version.clone()))
            .or_else(|| disk_entry.map(|p| p.version.clone()))
            .ok_or_else(|| PluginError::NotFound(name.to_string()))?;
        if !is_valid_semver(&ver) {
            return Err(PluginError::InvalidManifest(format!(
                "非法插件版本号「{ver}」"
            )));
        }

        let plugin_root = self.inner.plugins_dir.join(name);
        let plugin_dir = plugin_root.join(&ver);
        if !plugin_dir.is_dir() {
            return Err(PluginError::NotFound(format!(
                "{name}@{ver}（目录不存在：{}）",
                plugin_dir.display()
            )));
        }

        // 解析目标版本的来源与期望校验和：
        // - 快照模式（load_lock）严格以传入快照的 sha256 与 config 为准；
        // - 磁盘启用/版本切换优先查单插件版本记录表（.installed.toml），保证跨版本切换后写回一致的 version+source+sha256。
        let installed_versions = load_installed_versions(&plugin_root)?;
        let version_record = installed_versions.versions.get(&ver);
        let expected_sha256: Option<&str> = if let Some(item) = override_locked {
            if !item.sha256.is_empty() {
                Some(item.sha256.as_str())
            } else {
                None
            }
        } else if let Some(rec) = version_record {
            if !rec.sha256.is_empty() {
                Some(rec.sha256.as_str())
            } else {
                None
            }
        } else if let Some(item) = disk_entry {
            if item.version == ver && !item.sha256.is_empty() {
                Some(item.sha256.as_str())
            } else {
                None
            }
        } else {
            None
        };

        let actual_sha256 = hash_directory(&plugin_dir)?;
        if let Some(expected) = expected_sha256 {
            if actual_sha256 != expected {
                let reason = format!(
                    "插件「{name}@{ver}」SHA-256 校验失败：期望 {expected}，实际 {actual_sha256}"
                );
                if !already_running {
                    self.set_status(PluginStatus {
                        name: name.to_string(),
                        version: ver,
                        state: PluginState::Failed,
                        capabilities: vec![],
                        detail: reason.clone(),
                    });
                }
                return Err(PluginError::InvalidManifest(reason));
            }
        }
        let resolved_source = version_record
            .map(|r| r.source.clone())
            .or_else(|| override_locked.map(|p| p.source.clone()))
            .or_else(|| {
                disk_entry
                    .filter(|p| p.version == ver)
                    .map(|p| p.source.clone())
            })
            .unwrap_or_else(|| format!("local:{name}@{ver}"));
        let resolved_sha256 = expected_sha256.map(str::to_string).unwrap_or(actual_sha256);

        let data_dir = plugin_root.join("data");

        let manifest = load_manifest(&plugin_dir)?;
        if manifest.plugin.name != name {
            return Err(PluginError::InvalidManifest(format!(
                "目录插件名「{name}」与清单 plugin.name「{}」不一致",
                manifest.plugin.name
            )));
        }

        // 检查 requires.protocol 兼容性（02 第 6 节）
        if !protocol_req_matches(
            &manifest.requires.protocol,
            PLUGIN_PROTOCOL_MAJOR,
            PLUGIN_PROTOCOL_MINOR,
        ) {
            let reason = format!(
                "插件要求协议「{}」，当前宿主为 {}.{}",
                manifest.requires.protocol, PLUGIN_PROTOCOL_MAJOR, PLUGIN_PROTOCOL_MINOR
            );
            if !already_running {
                self.set_status(PluginStatus {
                    name: name.to_string(),
                    version: ver,
                    state: PluginState::Incompatible,
                    capabilities: vec![],
                    detail: reason.clone(),
                });
            }
            return Err(PluginError::Incompatible(reason));
        }

        let plugin_cfg = override_locked
            .map(|p| p.config.clone())
            .or_else(|| disk_entry.map(|p| p.config.clone()))
            .unwrap_or_default();

        // 全部前置校验已通过：取消旧监督定时器，等待任何故障退场实例彻底退出，
        // 若存在旧运行实例则保留回滚快照并优雅停机释放共享 data/ 目录（支持独占存储锁），
        // 若新版本启动/握手失败再自动重启旧实例回滚。
        self.cancel_restart_task_only(name);
        self.wait_for_retiring(name).await;
        let rollback = {
            let previous = {
                let mut running = self.inner.running.lock().unwrap();
                running.remove(name).inspect(|old| {
                    old.active.store(false, Ordering::SeqCst);
                })
            };
            if let Some(mut old) = previous {
                if let Some(rm) = old.resource_task.take() {
                    rm.abort();
                }
                old.undo.lock().unwrap().unwind(&self.inner.registry);
                for proc in &old.unique_processes {
                    proc.shutdown().await;
                }
                archive_process_logs(&self.inner, name, &old.unique_processes, None);
                for mcp in &old.mcp_servers {
                    mcp.server.retire().await;
                }
                if let Some(rt_dir) = &old.runtime_dir {
                    let _ = std::fs::remove_dir_all(rt_dir);
                }
                Some((old.version, old.plugin_dir, old.manifest, old.plugin_config))
            } else {
                None
            }
        };

        let new_generation = self.inner.next_instance_id.fetch_add(1, Ordering::Relaxed);
        let st = match self
            .spawn_and_register_plugin(
                name,
                &ver,
                &plugin_dir,
                &data_dir,
                &manifest,
                &plugin_cfg,
                new_generation,
                true,
            )
            .await
        {
            Ok(st) => st,
            Err(fail) => {
                if let Some((old_ver, old_dir, old_manifest, old_cfg)) = rollback {
                    let rb_gen = self.inner.next_instance_id.fetch_add(1, Ordering::Relaxed);
                    if let Ok(restored) = self
                        .spawn_and_register_plugin(
                            name,
                            &old_ver,
                            &old_dir,
                            &data_dir,
                            &old_manifest,
                            &old_cfg,
                            rb_gen,
                            false,
                        )
                        .await
                    {
                        self.set_status(restored);
                        return Err(fail.err);
                    }
                }
                // 首次启用时若进程已完成握手但在登记前崩溃退出，纳入监督退避恢复并计入熔断窗口；
                // 不兼容或前置失败仍直接标 Incompatible/Failed，不自动重试。
                if fail.post_handshake_crash && self.inner.config.fault_policy.auto_restart {
                    {
                        let mut sups = self.inner.supervisors.lock().unwrap();
                        let entry = sups.entry(name.to_string()).or_default();
                        entry.desired = Some(DesiredPluginSpec {
                            name: name.to_string(),
                            generation: new_generation,
                            version: ver.clone(),
                            plugin_dir,
                            data_dir,
                            manifest,
                            plugin_config: plugin_cfg,
                        });
                    }
                    schedule_failure_recovery(
                        self.inner.clone(),
                        name.to_string(),
                        ver,
                        new_generation,
                        fail.err.to_string(),
                    );
                    return Err(fail.err);
                }
                let state = match &fail.err {
                    PluginError::Incompatible(_) => PluginState::Incompatible,
                    _ => PluginState::Failed,
                };
                self.set_status(PluginStatus {
                    name: name.to_string(),
                    version: ver,
                    state,
                    capabilities: vec![],
                    detail: fail.err.to_string(),
                });
                return Err(fail.err);
            }
        };

        if persist_lock {
            let mut lock = load_lock(&self.inner.plugins_dir)?;
            if let Some(entry) = lock.plugin.iter_mut().find(|p| p.name == name) {
                entry.version = ver.clone();
                entry.source = resolved_source;
                entry.sha256 = resolved_sha256;
                entry.enabled = true;
            } else {
                lock.plugin.push(LockedPlugin {
                    name: name.to_string(),
                    version: ver.clone(),
                    source: resolved_source,
                    sha256: resolved_sha256,
                    enabled: true,
                    config: plugin_cfg,
                });
            }
            save_lock(&self.inner.plugins_dir, &lock)?;
        }

        self.set_status(st.clone());
        Ok(st)
    }

    fn cancel_restart_task_only(&self, name: &str) {
        let mut sups = self.inner.supervisors.lock().unwrap();
        if let Some(entry) = sups.get_mut(name) {
            if let Some(handle) = entry.restart_task.take() {
                handle.abort();
            }
        }
    }

    fn reset_supervisor(&self, name: &str) {
        let mut sups = self.inner.supervisors.lock().unwrap();
        if let Some(entry) = sups.get_mut(name) {
            if let Some(handle) = entry.restart_task.take() {
                handle.abort();
            }
            entry.desired = None;
            entry.breaker.reset();
        }
    }

    /// 等待指定插件所有正在后台收尾的退场进程全部结束并释放共享资源（如 `data/` 目录锁）。
    async fn wait_for_retiring(&self, name: &str) {
        let mut receivers: Vec<watch::Receiver<bool>> = {
            let mut sups = self.inner.supervisors.lock().unwrap();
            let Some(entry) = sups.get_mut(name) else {
                return;
            };
            entry.retiring.retain(|rx| !*rx.borrow());
            entry.retiring.clone()
        };
        for rx in &mut receivers {
            let _ = rx.wait_for(|&done| done).await;
        }
        let mut sups = self.inner.supervisors.lock().unwrap();
        if let Some(entry) = sups.get_mut(name) {
            entry.retiring.retain(|rx| !*rx.borrow());
        }
    }

    async fn attempt_supervised_restart(&self, spec: DesiredPluginSpec) {
        let _guard = self.inner.lifecycle_lock.lock().await;
        self.wait_for_retiring(&spec.name).await;
        let should_run = {
            let sups = self.inner.supervisors.lock().unwrap();
            let running = self.inner.running.lock().unwrap();
            !running.contains_key(&spec.name)
                && sups.get(&spec.name).is_some_and(|e| {
                    !e.breaker.is_tripped()
                        && e.desired
                            .as_ref()
                            .is_some_and(|d| d.generation == spec.generation)
                })
        };
        if !should_run {
            return;
        }
        match self
            .spawn_and_register_plugin(
                &spec.name,
                &spec.version,
                &spec.plugin_dir,
                &spec.data_dir,
                &spec.manifest,
                &spec.plugin_config,
                spec.generation,
                false,
            )
            .await
        {
            Ok(st) => {
                self.set_status(st);
            }
            Err(fail) => {
                schedule_failure_recovery(
                    self.inner.clone(),
                    spec.name,
                    spec.version,
                    spec.generation,
                    format!("自动重启失败：{}", fail.err),
                );
            }
        }
    }

    /// 启动并握手单个插件的全部进程型能力，随后登记纯数据资产、协商能力与运行表项。
    #[allow(clippy::too_many_arguments)]
    async fn spawn_and_register_plugin(
        &self,
        name: &str,
        ver: &str,
        plugin_dir: &Path,
        data_dir: &Path,
        manifest: &PluginManifest,
        plugin_cfg: &BTreeMap<String, Value>,
        generation: u64,
        reset_breaker: bool,
    ) -> std::result::Result<PluginStatus, SpawnFailure> {
        let instance_id = self.inner.next_instance_id.fetch_add(1, Ordering::Relaxed);
        let active = Arc::new(AtomicBool::new(true));
        let undo = Arc::new(Mutex::new(UndoTable::default()));
        let plugin_dir_abs = resolve_absolute_path(plugin_dir).map_err(|err| SpawnFailure {
            err,
            post_handshake_crash: false,
        })?;
        std::fs::create_dir_all(data_dir).map_err(|e| SpawnFailure {
            err: PluginError::Io(e),
            post_handshake_crash: false,
        })?;
        let data_dir_abs = resolve_absolute_path(data_dir).map_err(|err| SpawnFailure {
            err,
            post_handshake_crash: false,
        })?;

        // 0. 预先校验全部纯数据资产相对路径并确认不存在符号链接越界，防止纯数据插件借 skills 等路径暴露宿主任意文件。
        let mut validated_assets: Vec<(DataAssetKind, PathBuf)> = Vec::new();
        for (kind, rel) in [
            (DataAssetKind::Skills, manifest.provides.skills.as_deref()),
            (DataAssetKind::Prompts, manifest.provides.prompts.as_deref()),
            (
                DataAssetKind::Strategies,
                manifest.provides.strategies.as_deref(),
            ),
        ] {
            if let Some(rel_path) = rel {
                let abs =
                    resolve_contained_asset_path(&plugin_dir_abs, rel_path).map_err(|err| {
                        SpawnFailure {
                            err,
                            post_handshake_crash: false,
                        }
                    })?;
                validated_assets.push((kind, abs));
            }
        }

        // 1. 收集进程型能力入口并按相同 command 去重（02 第 6 节：同 command 共享同一子进程）
        let mut cap_commands: Vec<(&'static str, Vec<String>)> = Vec::new();
        if let Some(ep) = &manifest.provides.hooks {
            if let Some(cmd) = &ep.command {
                cap_commands.push(("hook", cmd.clone()));
            }
        }
        if let Some(ep) = &manifest.provides.observer {
            if let Some(cmd) = &ep.command {
                cap_commands.push(("observer", cmd.clone()));
            }
        }
        if let Some(ep) = &manifest.provides.channel {
            if let Some(cmd) = &ep.command {
                cap_commands.push(("channel", cmd.clone()));
            }
        }
        if let Some(ep) = &manifest.provides.model {
            if let Some(cmd) = &ep.command {
                cap_commands.push(("model", cmd.clone()));
            }
        }
        if let Some(ep) = &manifest.provides.memory {
            if let Some(cmd) = &ep.command {
                cap_commands.push(("memory", cmd.clone()));
            }
        }

        // 为任何本地子进程型能力准备隔离运行副本（`<plugins_dir>/<name>/.runtime/<ver>-<instance_id>/`），
        // 保持已校验安装包目录 `<ver>/` 绝对不可变，彻底杜绝 Python `__pycache__` 等运行期产物破坏下次校验和。
        let needs_local_runtime = !cap_commands.is_empty()
            || manifest
                .provides
                .tools
                .as_ref()
                .is_some_and(|t| t.command.is_some());
        let runtime_dir: Option<PathBuf> = if needs_local_runtime {
            let rt_dir = plugin_dir_abs
                .parent()
                .unwrap_or(&plugin_dir_abs)
                .join(".runtime")
                .join(format!("{ver}-{instance_id}"));
            copy_plugin_dir(&plugin_dir_abs, &rt_dir).map_err(|err| SpawnFailure {
                err,
                post_handshake_crash: false,
            })?;
            Some(rt_dir)
        } else {
            None
        };
        let exec_dir = runtime_dir.as_deref().unwrap_or(&plugin_dir_abs);
        let pycache_dir = data_dir_abs.join(".pycache");
        let _ = std::fs::create_dir_all(&pycache_dir);

        let approved_secrets = self
            .inner
            .config
            .approved_secrets
            .get(name)
            .cloned()
            .unwrap_or_default();

        let callbacks: Arc<dyn HostCallbacks> = Arc::new(HostCallbackBridge {
            inner: self.inner.clone(),
            instance_id,
            generation,
            active: active.clone(),
            plugin_name: name.to_string(),
            plugin_version: ver.to_string(),
            plugin_config: plugin_cfg.clone(),
            undo: undo.clone(),
        });

        let mut by_cmd: BTreeMap<Vec<String>, Arc<PluginProcess>> = BTreeMap::new();
        let mut processes: BTreeMap<String, Arc<PluginProcess>> = BTreeMap::new();
        let mut unique_processes: Vec<Arc<PluginProcess>> = Vec::new();
        let mut negotiated = PluginCapabilities::default();

        for (cap_name, cmd) in cap_commands {
            let proc = if let Some(existing) = by_cmd.get(&cmd) {
                existing.clone()
            } else {
                let mut proc_extra_env = self.inner.config.extra_env.clone();
                proc_extra_env
                    .entry("PYTHONDONTWRITEBYTECODE".into())
                    .or_insert_with(|| "1".into());
                proc_extra_env
                    .entry("PYTHONPYCACHEPREFIX".into())
                    .or_insert_with(|| pycache_dir.to_string_lossy().into_owned());
                proc_extra_env
                    .entry("MYRIAD_PLUGIN_DATA_DIR".into())
                    .or_insert_with(|| data_dir_abs.to_string_lossy().into_owned());
                let proc_cfg = ProcessConfig {
                    host_info: self.inner.config.host_info.clone(),
                    host_capabilities: default_host_capabilities(manifest.permissions.trace.read),
                    locale: self.inner.config.locale.clone(),
                    handshake_timeout: self.inner.config.handshake_timeout,
                    heartbeat_interval: self.inner.config.heartbeat_interval,
                    heartbeat_timeout: self.inner.config.heartbeat_timeout,
                    heartbeat_max_misses: self.inner.config.heartbeat_max_misses,
                    max_message_bytes: self.inner.config.max_message_bytes,
                    max_consecutive_protocol_errors: self
                        .inner
                        .config
                        .fault_policy
                        .max_consecutive_protocol_errors,
                    approved_secrets: approved_secrets.clone(),
                    extra_env: proc_extra_env,
                };
                match PluginProcess::spawn_and_handshake(
                    exec_dir,
                    &data_dir_abs,
                    &cmd,
                    manifest,
                    plugin_cfg.clone(),
                    proc_cfg,
                    callbacks.clone(),
                )
                .await
                {
                    Ok(p) => {
                        by_cmd.insert(cmd, p.clone());
                        unique_processes.push(p.clone());
                        p
                    }
                    Err(err) => {
                        let any_handshook_died = unique_processes.iter().any(|p| p.is_unhealthy());
                        {
                            let mut u = undo.lock().unwrap();
                            active.store(false, Ordering::SeqCst);
                            u.unwind(&self.inner.registry);
                        }
                        for p in &unique_processes {
                            p.shutdown().await;
                        }
                        if let Some(rt_dir) = &runtime_dir {
                            let _ = std::fs::remove_dir_all(rt_dir);
                        }
                        return Err(SpawnFailure {
                            err,
                            post_handshake_crash: any_handshook_died,
                        });
                    }
                }
            };

            let caps = &proc.initialize_result().capabilities;
            if cap_name == "hook" {
                if let Some(h) = &caps.hook {
                    negotiated.hook = Some(h.clone());
                }
            } else if cap_name == "observer" && caps.observer.is_some() {
                negotiated.observer = caps.observer.clone();
            } else if cap_name == "channel" && caps.channel.is_some() {
                negotiated.channel = caps.channel.clone();
            } else if cap_name == "model" && caps.model.is_some() {
                negotiated.model = caps.model.clone();
            } else if cap_name == "memory" && caps.memory.is_some() {
                negotiated.memory = caps.memory.clone();
            }
            processes.insert(cap_name.to_string(), proc);
        }

        // 1b. 若清单声明了 `[provides.tools]`，按标准 MCP 协议连接（02 第 1.2、6 节：工具能力原样使用 MCP，不加私有扩展）。
        let mut mcp_servers: Vec<PluginMcpInstance> = Vec::new();
        let mut pending_mcp_tools: Vec<Arc<dyn Tool>> = Vec::new();
        if let Some(tool_ep) = &manifest.provides.tools {
            let mut env: Vec<(String, String)> = Vec::new();
            for secret_var in &manifest.permissions.secrets {
                if approved_secrets.contains(secret_var) {
                    if let Ok(val) = std::env::var(secret_var) {
                        env.push((secret_var.clone(), val));
                    }
                }
            }
            for (k, v) in &self.inner.config.extra_env {
                env.push((k.clone(), v.clone()));
            }
            if !env.iter().any(|(k, _)| k == "PYTHONDONTWRITEBYTECODE") {
                env.push(("PYTHONDONTWRITEBYTECODE".into(), "1".into()));
            }
            if !env.iter().any(|(k, _)| k == "PYTHONPYCACHEPREFIX") {
                env.push((
                    "PYTHONPYCACHEPREFIX".into(),
                    pycache_dir.to_string_lossy().into_owned(),
                ));
            }
            if !env.iter().any(|(k, _)| k == "MYRIAD_PLUGIN_DATA_DIR") {
                env.push((
                    "MYRIAD_PLUGIN_DATA_DIR".into(),
                    data_dir_abs.to_string_lossy().into_owned(),
                ));
            }
            let mut headers: Vec<(String, String)> = Vec::new();
            if let Some(token_var) = &tool_ep.token_env {
                if manifest.permissions.secrets.contains(token_var)
                    && approved_secrets.contains(token_var)
                {
                    if let Ok(token) = std::env::var(token_var) {
                        headers.push(("Authorization".into(), format!("Bearer {token}")));
                    }
                } else {
                    tracing::warn!(
                        plugin = %name,
                        token_env = %token_var,
                        "插件 [provides.tools] 声明的 token_env 未获宿主授权，不注入认证头"
                    );
                }
            }
            let (url, command, args, cwd) = if let Some(u) = &tool_ep.url {
                let canonical_url =
                    match validate_url_against_network_permission(u, &manifest.permissions.network)
                    {
                        Ok(canon) => canon,
                        Err(reason) => {
                            let any_handshook_died =
                                unique_processes.iter().any(|p| p.is_unhealthy());
                            {
                                let mut u = undo.lock().unwrap();
                                active.store(false, Ordering::SeqCst);
                                u.unwind(&self.inner.registry);
                            }
                            for p in &unique_processes {
                                p.shutdown().await;
                            }
                            if let Some(rt_dir) = &runtime_dir {
                                let _ = std::fs::remove_dir_all(rt_dir);
                            }
                            return Err(SpawnFailure {
                                err: PluginError::Incompatible(reason),
                                post_handshake_crash: any_handshook_died,
                            });
                        }
                    };
                (Some(canonical_url), String::new(), Vec::new(), None)
            } else if let Some(cmd) = &tool_ep.command {
                if cmd.is_empty() || cmd[0].trim().is_empty() {
                    let any_handshook_died = unique_processes.iter().any(|p| p.is_unhealthy());
                    {
                        let mut u = undo.lock().unwrap();
                        active.store(false, Ordering::SeqCst);
                        u.unwind(&self.inner.registry);
                    }
                    for p in &unique_processes {
                        p.shutdown().await;
                    }
                    if let Some(rt_dir) = &runtime_dir {
                        let _ = std::fs::remove_dir_all(rt_dir);
                    }
                    return Err(SpawnFailure {
                        err: PluginError::InvalidManifest(
                            "插件 [provides.tools].command 不能为空".into(),
                        ),
                        post_handshake_crash: any_handshook_died,
                    });
                }
                let prog = resolve_program(exec_dir, &cmd[0]);
                (
                    None,
                    prog.to_string_lossy().into_owned(),
                    cmd[1..].to_vec(),
                    Some(exec_dir.to_path_buf()),
                )
            } else {
                let any_handshook_died = unique_processes.iter().any(|p| p.is_unhealthy());
                {
                    let mut u = undo.lock().unwrap();
                    active.store(false, Ordering::SeqCst);
                    u.unwind(&self.inner.registry);
                }
                for p in &unique_processes {
                    p.shutdown().await;
                }
                if let Some(rt_dir) = &runtime_dir {
                    let _ = std::fs::remove_dir_all(rt_dir);
                }
                return Err(SpawnFailure {
                    err: PluginError::InvalidManifest(
                        "插件 [provides.tools] 必须声明 command 或 url".into(),
                    ),
                    post_handshake_crash: any_handshook_died,
                });
            };
            let spec = McpSpec {
                name: name.to_string(),
                url,
                headers,
                command,
                args,
                env,
                pin_cwd_in_harness: cwd.is_some(),
                cwd,
                auto_approve: Vec::new(),
                trust_annotations: false,
            };
            let max_call_secs = self
                .inner
                .config
                .fault_policy
                .max_call_timeout
                .as_secs()
                .max(1);
            let default_call_secs = self
                .inner
                .config
                .default_call_timeout
                .as_secs()
                .max(1)
                .min(max_call_secs);
            let call_secs = manifest
                .limits
                .timeout_secs
                .map(u64::from)
                .unwrap_or(default_call_secs)
                .clamp(1, max_call_secs);
            let server = Arc::new(McpServer::new(spec.clone()).timeouts(McpTimeouts {
                start: self.inner.config.handshake_timeout,
                call: Duration::from_secs(call_secs),
            }));
            match server.connect().await {
                Ok(infos) => {
                    let built = server.tools(&infos);
                    let mut tool_names = Vec::with_capacity(built.len());
                    for tool in built {
                        tool_names.push(tool.remote_name().to_string());
                        pending_mcp_tools.push(Arc::new(tool));
                    }
                    mcp_servers.push(PluginMcpInstance {
                        server,
                        spec,
                        tools: tool_names,
                    });
                }
                Err(err) => {
                    server.retire().await;
                    let any_handshook_died = unique_processes.iter().any(|p| p.is_unhealthy());
                    {
                        let mut u = undo.lock().unwrap();
                        active.store(false, Ordering::SeqCst);
                        u.unwind(&self.inner.registry);
                    }
                    for p in &unique_processes {
                        p.shutdown().await;
                    }
                    if let Some(rt_dir) = &runtime_dir {
                        let _ = std::fs::remove_dir_all(rt_dir);
                    }
                    return Err(SpawnFailure {
                        err: PluginError::Process(format!("连接工具插件 MCP 服务失败：{err}")),
                        post_handshake_crash: any_handshook_died,
                    });
                }
            }
        }

        // 2. 登记纯数据资产与协商通过的能力
        let mut cap_labels = Vec::new();
        {
            let mut u = undo.lock().unwrap();
            for (kind, abs) in validated_assets {
                self.inner
                    .registry
                    .register_data_asset(name, kind, abs, &mut u);
            }

            if let Some(hook_cap) = &negotiated.hook {
                let manifest_hook = manifest.provides.hooks.as_ref();
                let priority = manifest_hook
                    .and_then(|h| h.priority)
                    .unwrap_or(DEFAULT_HOOK_PRIORITY);
                let manifest_events = manifest_hook.map(|h| h.events.as_slice()).unwrap_or(&[]);
                let handshake_events = hook_cap.events.as_slice();
                // 清单订阅列表与握手声明列表均显式给出时取严格交集；交集为空时不注册该钩子。
                let effective_events: Vec<HookEvent> =
                    match (manifest_events.is_empty(), handshake_events.is_empty()) {
                        (false, false) => manifest_events
                            .iter()
                            .copied()
                            .filter(|e| handshake_events.contains(e))
                            .collect(),
                        (false, true) => manifest_events.to_vec(),
                        (true, false) => handshake_events.to_vec(),
                        (true, true) => Vec::new(),
                    };
                if !effective_events.is_empty() {
                    self.inner
                        .registry
                        .register_hook(name, effective_events, priority, &mut u);
                    cap_labels.push("hook".to_string());
                }
            }
            if negotiated.observer.is_some() {
                self.inner.registry.register_observer(name, &mut u);
                cap_labels.push("observer".to_string());
            }
            if negotiated.channel.is_some() {
                cap_labels.push("channel".to_string());
            }
            if negotiated.model.is_some() {
                cap_labels.push("model".to_string());
            }
            if negotiated.memory.is_some() {
                cap_labels.push("memory".to_string());
            }
            if !pending_mcp_tools.is_empty() || !mcp_servers.is_empty() {
                for tool in pending_mcp_tools {
                    self.inner.registry.register_tool(name, tool, &mut u);
                }
                cap_labels.push("tools".to_string());
            }
            if manifest.provides.skills.is_some() {
                cap_labels.push("skills".to_string());
            }
            if manifest.provides.prompts.is_some() {
                cap_labels.push("prompts".to_string());
            }
            if manifest.provides.strategies.is_some() {
                cap_labels.push("strategies".to_string());
            }
        }

        {
            let mut running = self.inner.running.lock().unwrap();
            if unique_processes.iter().any(|p| p.is_unhealthy()) {
                drop(running);
                {
                    let mut u = undo.lock().unwrap();
                    active.store(false, Ordering::SeqCst);
                    u.unwind(&self.inner.registry);
                }
                for p in &unique_processes {
                    p.shutdown().await;
                }
                for mcp in &mcp_servers {
                    mcp.server.retire().await;
                }
                if let Some(rt_dir) = &runtime_dir {
                    let _ = std::fs::remove_dir_all(rt_dir);
                }
                return Err(SpawnFailure {
                    err: PluginError::Process("插件进程在握手完成后立即异常退出".into()),
                    post_handshake_crash: true,
                });
            }

            // 插件级聚合资源巡检：把同一插件去重后的所有能力进程树与本地 MCP 子进程树汇总到同一
            // memory_mb / max_processes 预算下执行；每轮巡检动态读取最新 PID 以追踪 MCP 重连后的新进程。
            let mem_limit = manifest
                .limits
                .memory_mb
                .map(|mb| u64::from(mb).saturating_mul(1024 * 1024));
            let proc_limit = manifest.limits.max_processes;
            let poll = self.inner.config.fault_policy.resource_poll_interval;
            let has_local_mcp = mcp_servers.iter().any(|m| m.spec.url.is_none());
            let has_local_procs =
                unique_processes.iter().any(|p| p.pid().is_some()) || has_local_mcp;
            let resource_task = if (mem_limit.is_some() || proc_limit.is_some())
                && !poll.is_zero()
                && has_local_procs
            {
                let procs_bg = unique_processes.clone();
                let mcps_bg: Vec<Arc<McpServer>> =
                    mcp_servers.iter().map(|m| m.server.clone()).collect();
                let active_bg = active.clone();
                let cb_bg = callbacks.clone();
                let plugin_name_bg = name.to_string();
                Some(tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(poll).await;
                        if !active_bg.load(Ordering::SeqCst) {
                            break;
                        }
                        let mut live_pids: Vec<u32> = procs_bg
                            .iter()
                            .filter_map(|p| p.pid())
                            .chain(mcps_bg.iter().filter_map(|m| m.pid()))
                            .collect();
                        live_pids.sort_unstable();
                        live_pids.dedup();
                        if live_pids.is_empty() {
                            if has_local_mcp {
                                continue;
                            }
                            break;
                        }
                        let usage =
                            tokio::task::spawn_blocking(move || measure_process_trees(&live_pids))
                                .await
                                .ok()
                                .flatten();
                        let Some(usage) = usage else {
                            if has_local_mcp {
                                continue;
                            }
                            break;
                        };
                        if !active_bg.load(Ordering::SeqCst) {
                            break;
                        }
                        if let Some(max_bytes) = mem_limit {
                            if usage.rss_bytes > max_bytes {
                                let rss_mb = usage.rss_bytes as f64 / (1024.0 * 1024.0);
                                let limit_mb = max_bytes as f64 / (1024.0 * 1024.0);
                                let reason = format!(
                                    "插件进程树聚合内存超限（当前 {rss_mb:.1} MiB > 上限 {limit_mb:.1} MiB），已强制停止"
                                );
                                for p in &procs_bg {
                                    p.force_kill(&reason).await;
                                }
                                for m in &mcps_bg {
                                    m.retire().await;
                                }
                                let cb_fire = cb_bg.clone();
                                let name_fire = plugin_name_bg.clone();
                                tokio::spawn(async move {
                                    cb_fire.on_unhealthy(&name_fire, reason).await;
                                });
                                break;
                            }
                        }
                        if let Some(max_procs) = proc_limit {
                            if usage.process_count > max_procs {
                                let reason = format!(
                                    "插件聚合进程数超限（当前 {} > 上限 {}），已强制停止",
                                    usage.process_count, max_procs
                                );
                                for p in &procs_bg {
                                    p.force_kill(&reason).await;
                                }
                                for m in &mcps_bg {
                                    m.retire().await;
                                }
                                let cb_fire = cb_bg.clone();
                                let name_fire = plugin_name_bg.clone();
                                tokio::spawn(async move {
                                    cb_fire.on_unhealthy(&name_fire, reason).await;
                                });
                                break;
                            }
                        }
                    }
                }))
            } else {
                None
            };

            // 先更新监督目标规格再写入 running，确保上线后任意时刻触发的 on_unhealthy 都能匹配到一致 generation。
            {
                let mut sups = self.inner.supervisors.lock().unwrap();
                let entry = sups.entry(name.to_string()).or_default();
                if let Some(handle) = entry.restart_task.take() {
                    handle.abort();
                }
                if reset_breaker {
                    entry.breaker.reset();
                }
                entry.desired = Some(DesiredPluginSpec {
                    name: name.to_string(),
                    generation,
                    version: ver.to_string(),
                    plugin_dir: plugin_dir.to_path_buf(),
                    data_dir: data_dir.to_path_buf(),
                    manifest: manifest.clone(),
                    plugin_config: plugin_cfg.clone(),
                });
            }
            running.insert(
                name.to_string(),
                RunningPlugin {
                    instance_id,
                    active,
                    version: ver.to_string(),
                    plugin_dir: plugin_dir_abs.clone(),
                    plugin_config: plugin_cfg.clone(),
                    manifest: manifest.clone(),
                    processes,
                    unique_processes,
                    mcp_servers,
                    runtime_dir,
                    resource_task,
                    negotiated,
                    undo,
                },
            );
        }

        Ok(PluginStatus {
            name: name.to_string(),
            version: ver.to_string(),
            state: PluginState::Running,
            capabilities: cap_labels,
            detail: "运行中".into(),
        })
    }

    /// 将老配置 `config.toml [[hooks]]` 自动登记为内置兼容钩子插件 `legacy-config-hooks`（总纲 §5.10，P2-4）：
    /// - 规则列表为空时自动撤销并移除兼容插件；
    /// - 与标准 v1.0 钩子插件共享同一注册表与 `priority` 调度链，老配置无需修改照常工作。
    pub fn register_legacy_hooks(&self, rules: Vec<sa_tools::HookRule>, default_workdir: PathBuf) {
        let mut slot = self.inner.legacy_hooks.lock().unwrap();
        if let Some(mut old) = slot.take() {
            old.undo.unwind(&self.inner.registry);
        }
        let events = legacy_rules_to_protocol_events(&rules);
        let rule_count = rules
            .iter()
            .filter(|r| !r.command.trim().is_empty())
            .count();
        if events.is_empty() {
            drop(slot);
            self.inner
                .statuses
                .lock()
                .unwrap()
                .remove(LEGACY_HOOKS_PLUGIN_NAME);
            return;
        }
        let mut undo = UndoTable::default();
        self.inner.registry.register_hook(
            LEGACY_HOOKS_PLUGIN_NAME,
            events,
            DEFAULT_HOOK_PRIORITY,
            &mut undo,
        );
        *slot = Some(LegacyHooksEntry {
            runner: sa_tools::HookRunner::new(rules, default_workdir),
            undo,
        });
        drop(slot);
        self.set_status(PluginStatus {
            name: LEGACY_HOOKS_PLUGIN_NAME.into(),
            version: LEGACY_HOOKS_VERSION.into(),
            state: PluginState::Running,
            capabilities: vec!["hook".into()],
            detail: format!("兼容内置钩子插件（config.toml [[hooks]]，共 {rule_count} 条规则）"),
        });
    }

    /// 当前宿主中是否注册了任意钩子（含标准 v1.0 钩子插件与 `[[hooks]]` 兼容插件）。
    pub fn has_hooks(&self) -> bool {
        !self.inner.registry.hooks().is_empty()
    }

    /// 为单次 Bot 轮次/任务节点构建委托给当前 `PluginHost` 的统一 `HookRunner`。
    /// 宿主内无任何钩子时返回 `None`，零额外开销。
    pub fn hook_runner(
        &self,
        workdir: PathBuf,
        ctx: sa_tools::HookInvocationContext,
    ) -> Option<sa_tools::HookRunner> {
        if !self.has_hooks() {
            return None;
        }
        let backend = Arc::new(PluginHookBackend::new(Arc::new(self.clone())));
        Some(sa_tools::HookRunner::from_backend(backend, workdir).with_context(ctx))
    }

    /// 将用户的技能目录（`<数据目录>/skills/`）自动登记为内置纯数据插件 `my-skills`（总纲 §5.10，P2-5）：
    /// 与标准 v1.0 清单声明 `[provides] skills = "skills/"` 的技能插件共享同一注册表与撤销表。
    pub fn register_my_skills(&self, dir: PathBuf) {
        *self.inner.legacy_skills_dir.lock().unwrap() = Some(dir.clone());
        let mut slot = self.inner.legacy_skills.lock().unwrap();
        if let Some(mut old) = slot.take() {
            old.undo.unwind(&self.inner.registry);
        }
        let mut undo = UndoTable::default();
        self.inner.registry.register_data_asset(
            MY_SKILLS_PLUGIN_NAME,
            DataAssetKind::Skills,
            dir.clone(),
            &mut undo,
        );
        let detail = format!("内置纯数据技能插件（我的技能：{}）", dir.display());
        *slot = Some(LegacySkillsEntry { undo });
        drop(slot);
        self.set_status(PluginStatus {
            name: MY_SKILLS_PLUGIN_NAME.into(),
            version: MY_SKILLS_VERSION.into(),
            state: PluginState::Running,
            capabilities: vec!["skills".into()],
            detail,
        });
    }

    /// 返回当前全部生效的技能目录列表（按优先级排列：内置「我的技能」优先，其余已启用技能插件按插件名排序；
    /// 对所有第三方技能插件目录做实时边界与符号链接复核，禁止越出已安装插件包根目录）。
    pub fn skill_dirs(&self) -> Vec<PathBuf> {
        let mut assets: Vec<_> = self
            .inner
            .registry
            .data_assets()
            .into_iter()
            .filter(|a| a.kind == DataAssetKind::Skills)
            .collect();
        assets.sort_by(|a, b| {
            let a_builtin = a.plugin_name == MY_SKILLS_PLUGIN_NAME;
            let b_builtin = b.plugin_name == MY_SKILLS_PLUGIN_NAME;
            b_builtin
                .cmp(&a_builtin)
                .then_with(|| a.plugin_name.cmp(&b.plugin_name))
                .then_with(|| a.id.cmp(&b.id))
        });
        let plugin_roots: BTreeMap<String, PathBuf> = self
            .inner
            .running
            .lock()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.plugin_dir.clone()))
            .collect();
        assets
            .into_iter()
            .filter(|a| {
                if a.plugin_name == MY_SKILLS_PLUGIN_NAME {
                    return true;
                }
                let Some(root) = plugin_roots.get(&a.plugin_name) else {
                    return false;
                };
                is_path_strictly_contained_without_symlinks(root, &a.path)
            })
            .map(|a| a.path)
            .collect()
    }

    /// 从当前所有已启用的技能插件（含内置「我的技能」目录）实时聚合加载技能集。
    pub fn load_skills(&self) -> sa_tools::SkillSet {
        let dirs = self.skill_dirs();
        if dirs.is_empty() {
            return sa_tools::SkillSet::default();
        }
        sa_tools::SkillSet::load_many(&dirs)
    }

    /// 返回当前兼容 `[mcp.*]` 注册表的代际号（用于后台并发连接与热重载防竞态）。
    pub fn legacy_mcp_generation(&self) -> u64 {
        self.inner.legacy_mcp.lock().unwrap().generation
    }

    /// 记录当前 `config.toml` 配置的兼容 `[mcp.*]` 服务规格（供外部 CLI Harness 透传）。
    pub fn set_legacy_mcp_specs(&self, specs: Vec<McpSpec>) {
        self.inner.legacy_mcp.lock().unwrap().specs = specs;
    }

    /// 开始一次兼容 `[mcp.*]` 热重载：递增代际、撤销并清空全部旧兼容 MCP 插件工具表，
    /// 返回 `(新代际号, 待退役的旧 McpServer 列表)` 供调用方在锁外异步 `retire().await`。
    pub fn begin_legacy_mcp_reload(&self, specs: Vec<McpSpec>) -> (u64, Vec<Arc<McpServer>>) {
        let (gen, previous) = {
            let mut state = self.inner.legacy_mcp.lock().unwrap();
            state.generation += 1;
            let gen = state.generation;
            state.specs = specs;
            let mut previous = Vec::with_capacity(state.entries.len());
            for mut entry in state.entries.drain(..) {
                entry.undo.unwind(&self.inner.registry);
                previous.push(entry.server);
            }
            (gen, previous)
        };
        {
            let mut statuses = self.inner.statuses.lock().unwrap();
            statuses.retain(|k, _| !k.starts_with(LEGACY_MCP_PLUGIN_PREFIX));
        }
        (gen, previous)
    }

    /// 将单个老配置 `[mcp.*]` 服务作为兼容内置工具插件接入 `PluginHost`（总纲 §5.10，P2-5）。
    pub async fn connect_legacy_mcp(
        &self,
        server: Arc<McpServer>,
        cancel: CancellationToken,
    ) -> std::result::Result<Vec<String>, McpError> {
        let gen = self.legacy_mcp_generation();
        self.connect_legacy_mcp_in_gen(server, gen, cancel).await
    }

    /// 在指定热重载代际内连接单个兼容 `[mcp.*]` 插件并原子发布其工具到 `PluginRegistry` + `UndoTable`。
    pub async fn connect_legacy_mcp_in_gen(
        &self,
        server: Arc<McpServer>,
        gen: u64,
        cancel: CancellationToken,
    ) -> std::result::Result<Vec<String>, McpError> {
        if cancel.is_cancelled() {
            return Err(McpError("服务正在关闭".into()));
        }
        let server_name = server.name().to_string();
        let plugin_name = {
            let mut state = self.inner.legacy_mcp.lock().unwrap();
            if state.generation != gen {
                return Err(McpError("MCP 配置已热重载，取消旧连接".into()));
            }
            if state.entries.iter().any(|e| e.info.name == server_name) {
                return Err(McpError(format!(
                    "已经有一个叫「{server_name}」的 MCP 服务了"
                )));
            }
            let mut pname = legacy_mcp_plugin_name(&server_name);
            let mut suffix = 2u32;
            while state.entries.iter().any(|e| e.plugin_name == pname) {
                pname = legacy_mcp_plugin_name(&format!("{server_name}#{suffix}"));
                suffix += 1;
            }
            state.entries.push(LegacyMcpEntry {
                plugin_name: pname.clone(),
                server: server.clone(),
                info: McpServerInfo {
                    name: server_name.clone(),
                    state: McpState::Connecting,
                    tools: vec![],
                    error: None,
                },
                undo: UndoTable::default(),
            });
            pname
        };

        let connected = tokio::select! {
            connected = server.connect() => connected,
            _ = cancel.cancelled() => Err(McpError("服务正在关闭".into())),
        };

        match connected {
            Ok(infos) => {
                let tools_to_add = server.tools(&infos);
                let published = {
                    let mut state = self.inner.legacy_mcp.lock().unwrap();
                    if state.generation != gen {
                        None
                    } else if let Some(entry) = state
                        .entries
                        .iter_mut()
                        .find(|e| Arc::ptr_eq(&e.server, &server))
                    {
                        let mut added = Vec::new();
                        let mut seen_names = BTreeSet::new();
                        for tool in tools_to_add {
                            let full_name = tool.name().to_string();
                            let remote = tool.remote_name().to_string();
                            if seen_names.insert(full_name) {
                                self.inner.registry.register_tool(
                                    &entry.plugin_name,
                                    Arc::new(tool),
                                    &mut entry.undo,
                                );
                                added.push(remote);
                            }
                        }
                        entry.info.state = McpState::Ready;
                        entry.info.tools = added.clone();
                        entry.info.error = None;
                        Some((entry.live_plugin_status(), added))
                    } else {
                        None
                    }
                };
                match published {
                    Some((st, added)) => {
                        self.set_status(st);
                        tracing::info!(
                            plugin = %plugin_name,
                            "MCP 服务「{server_name}」已作为插件就绪，{} 个工具",
                            added.len()
                        );
                        Ok(added)
                    }
                    None => {
                        server.retire().await;
                        Err(McpError("MCP 配置已热重载，丢弃旧连接".into()))
                    }
                }
            }
            Err(error) => {
                tracing::warn!(
                    plugin = %plugin_name,
                    "MCP 服务「{server_name}」没连上：{error}"
                );
                server.retire().await;
                let failed_status = {
                    let mut state = self.inner.legacy_mcp.lock().unwrap();
                    state
                        .entries
                        .iter_mut()
                        .find(|e| Arc::ptr_eq(&e.server, &server))
                        .map(|entry| {
                            entry.info.state = McpState::Failed;
                            entry.info.error = Some(error.0.clone());
                            entry.live_plugin_status()
                        })
                };
                if let Some(st) = failed_status {
                    self.set_status(st);
                }
                Err(error)
            }
        }
    }

    /// 返回所有生效 MCP 服务的连接规格（合并老配置 `[mcp.*]` 规格与已启用的标准 v1.0 `[provides.tools]` 插件规格），
    /// 供外部 CLI Harness（Claude Code / Codex / ACP）统一透传。
    pub fn mcp_specs(&self) -> Vec<McpSpec> {
        let mut out = self.inner.legacy_mcp.lock().unwrap().specs.clone();
        let mut seen: BTreeSet<String> = out.iter().map(|s| s.name.clone()).collect();
        let running = self.inner.running.lock().unwrap();
        for entry in running.values() {
            for mcp in &entry.mcp_servers {
                if seen.insert(mcp.spec.name.clone()) {
                    out.push(mcp.spec.clone());
                }
            }
        }
        out
    }

    /// 返回所有已登记 MCP 服务的实时状态列表（老配置 `[mcp.*]` 兼容插件 + 已启用的标准 v1.0 `[provides.tools]` 插件）。
    pub fn mcp_infos(&self) -> Vec<McpServerInfo> {
        let mut out: Vec<McpServerInfo> = {
            let state = self.inner.legacy_mcp.lock().unwrap();
            state
                .entries
                .iter()
                .map(LegacyMcpEntry::live_info)
                .collect()
        };
        let running = self.inner.running.lock().unwrap();
        for (name, entry) in running.iter() {
            for mcp in &entry.mcp_servers {
                let problem = mcp.server.problem();
                let (state, error) = match problem {
                    Some(err) => (McpState::Failed, Some(err)),
                    None => (McpState::Ready, None),
                };
                out.push(McpServerInfo {
                    name: name.clone(),
                    state,
                    tools: mcp.tools.clone(),
                    error,
                });
            }
        }
        out
    }

    /// 停用插件：按 LIFO 倒序执行撤销表（彻底撤销该插件注册的钩子、观察器、工具、卡片和数据资产），
    /// 并优雅关闭其子进程（`shutdown` → `exit` → 回收进程树）。
    pub async fn disable(&self, name: &str) -> Result<()> {
        let _guard = self.inner.lifecycle_lock.lock().await;
        self.disable_inner(name, true).await
    }

    async fn disable_inner(&self, name: &str, persist_lock: bool) -> Result<()> {
        if !is_valid_plugin_name(name) {
            return Err(PluginError::InvalidManifest(format!(
                "非法插件名称「{name}」"
            )));
        }
        if name == LEGACY_HOOKS_PLUGIN_NAME {
            let had_legacy = {
                let mut slot = self.inner.legacy_hooks.lock().unwrap();
                if let Some(mut old) = slot.take() {
                    old.undo.unwind(&self.inner.registry);
                    true
                } else {
                    false
                }
            };
            if had_legacy {
                self.set_status(PluginStatus {
                    name: LEGACY_HOOKS_PLUGIN_NAME.into(),
                    version: LEGACY_HOOKS_VERSION.into(),
                    state: PluginState::Disabled,
                    capabilities: vec![],
                    detail: "已停用".into(),
                });
            }
            return Ok(());
        }
        if name == MY_SKILLS_PLUGIN_NAME {
            let had_skills = {
                let mut slot = self.inner.legacy_skills.lock().unwrap();
                if let Some(mut old) = slot.take() {
                    old.undo.unwind(&self.inner.registry);
                    true
                } else {
                    false
                }
            };
            if had_skills {
                self.set_status(PluginStatus {
                    name: MY_SKILLS_PLUGIN_NAME.into(),
                    version: MY_SKILLS_VERSION.into(),
                    state: PluginState::Disabled,
                    capabilities: vec![],
                    detail: "已停用".into(),
                });
            }
            return Ok(());
        }
        if name.starts_with(LEGACY_MCP_PLUGIN_PREFIX) {
            let removed = {
                let mut state = self.inner.legacy_mcp.lock().unwrap();
                if let Some(pos) = state.entries.iter().position(|e| e.plugin_name == name) {
                    let mut entry = state.entries.remove(pos);
                    entry.undo.unwind(&self.inner.registry);
                    state.specs.retain(|s| s.name != entry.info.name);
                    Some(entry.server)
                } else {
                    None
                }
            };
            if let Some(server) = removed {
                server.retire().await;
                self.set_status(PluginStatus {
                    name: name.to_string(),
                    version: LEGACY_MCP_VERSION.into(),
                    state: PluginState::Disabled,
                    capabilities: vec![],
                    detail: "已停用".into(),
                });
            }
            return Ok(());
        }
        // 停用前立即终止监督重试任务并清除期望状态，防止退避定时器复活已停用插件。
        self.reset_supervisor(name);
        let removed = {
            let mut running = self.inner.running.lock().unwrap();
            running.remove(name).inspect(|entry| {
                entry.active.store(false, Ordering::SeqCst);
            })
        };
        let version = if let Some(mut entry) = removed {
            if let Some(rm) = entry.resource_task.take() {
                rm.abort();
            }
            {
                let mut u = entry.undo.lock().unwrap();
                u.unwind(&self.inner.registry);
            }
            for proc in &entry.unique_processes {
                proc.shutdown().await;
            }
            archive_process_logs(&self.inner, name, &entry.unique_processes, None);
            for mcp in &entry.mcp_servers {
                mcp.server.retire().await;
            }
            if let Some(rt_dir) = &entry.runtime_dir {
                let _ = std::fs::remove_dir_all(rt_dir);
            }
            Some(entry.version)
        } else {
            None
        };
        // 即使此前因崩溃已从 running 摘除，停用/卸载/关停也必须等待所有退场进程收尾完毕后再返回。
        self.wait_for_retiring(name).await;

        if persist_lock {
            let mut lock = load_lock(&self.inner.plugins_dir)?;
            if let Some(item) = lock.plugin.iter_mut().find(|p| p.name == name) {
                item.enabled = false;
                let ver = item.version.clone();
                save_lock(&self.inner.plugins_dir, &lock)?;
                self.set_status(PluginStatus {
                    name: name.to_string(),
                    version: version.unwrap_or(ver),
                    state: PluginState::Disabled,
                    capabilities: vec![],
                    detail: "已停用".into(),
                });
                return Ok(());
            }
        }

        if let Some(ver) = version {
            self.set_status(PluginStatus {
                name: name.to_string(),
                version: ver,
                state: PluginState::Disabled,
                capabilities: vec![],
                detail: "已停用".into(),
            });
        }
        Ok(())
    }

    /// 卸载插件：先停用并撤销全部注册资源，再从 `plugins.lock` 删除，清理版本目录（`purge_data` 控制是否同时删除 `data/`）。
    pub async fn remove(&self, name: &str, purge_data: bool) -> Result<()> {
        let _guard = self.inner.lifecycle_lock.lock().await;
        if !is_valid_plugin_name(name) {
            return Err(PluginError::InvalidManifest(format!(
                "非法插件名称「{name}」"
            )));
        }
        if is_reserved_builtin_plugin(name) {
            return Err(PluginError::Conflict(format!(
                "内置兼容插件「{name}」由核心配置自动管理，不可直接卸载"
            )));
        }
        self.disable_inner(name, false).await?;

        let mut lock = load_lock(&self.inner.plugins_dir)?;
        let before = lock.plugin.len();
        lock.plugin.retain(|p| p.name != name);
        let plugin_root = self.inner.plugins_dir.join(name);
        if before == lock.plugin.len() && !plugin_root.exists() {
            return Err(PluginError::NotFound(name.to_string()));
        }
        save_lock(&self.inner.plugins_dir, &lock)?;

        if plugin_root.exists() {
            if purge_data {
                remove_dir_all_retry(&plugin_root).await?;
            } else {
                for entry in std::fs::read_dir(&plugin_root)? {
                    let entry = entry?;
                    if entry.file_name() == "data" {
                        continue;
                    }
                    let path = entry.path();
                    if path.is_dir() {
                        remove_dir_all_retry(&path).await?;
                    } else {
                        remove_file_retry(&path).await?;
                    }
                }
            }
        }

        self.inner.statuses.lock().unwrap().remove(name);
        self.inner.supervisors.lock().unwrap().remove(name);
        self.inner.log_history.lock().unwrap().remove(name);
        Ok(())
    }

    /// 优雅关闭宿主内全部运行中或处于退避重启中的插件（核心退出时调用）。
    pub async fn shutdown_all(&self) {
        let _guard = self.inner.lifecycle_lock.lock().await;
        let _ = self.disable_inner(LEGACY_HOOKS_PLUGIN_NAME, false).await;
        let _ = self.disable_inner(MY_SKILLS_PLUGIN_NAME, false).await;
        let legacy_mcp_names: Vec<String> = self
            .inner
            .legacy_mcp
            .lock()
            .unwrap()
            .entries
            .iter()
            .map(|e| e.plugin_name.clone())
            .collect();
        for name in legacy_mcp_names {
            let _ = self.disable_inner(&name, false).await;
        }
        let mut names: BTreeSet<String> =
            self.inner.running.lock().unwrap().keys().cloned().collect();
        names.extend(self.inner.supervisors.lock().unwrap().keys().cloned());
        for name in names {
            let _ = self.disable_inner(&name, false).await;
        }
    }

    /// 按 `priority` 顺序执行订阅了该事件的全部钩子插件（02 第 4.1 节）：
    /// 任一返回 `block` 立即拦截；超时按 `allow` 处理；多条 `annotate` 合并消息。
    pub async fn run_hooks(
        &self,
        params: HookRunParams,
        cancel: CancellationToken,
    ) -> Result<HookRunResult> {
        self.run_hooks_with_workdir(params, None, cancel).await
    }

    /// 与 `run_hooks` 相同，但允许为兼容 `[[hooks]]` 插件传入当前任务/房间的精确工作目录（不污染协议 `params.input`）。
    pub async fn run_hooks_with_workdir(
        &self,
        params: HookRunParams,
        workdir: Option<&Path>,
        cancel: CancellationToken,
    ) -> Result<HookRunResult> {
        self.run_hooks_inner(params, workdir, cancel, true).await
    }

    /// 仅通知模式派发钩子（例如已取消节点的终态清理通知）：
    /// 按 `priority` 依次通知所有订阅者，忽略其决策且绝不因前序插件返回 `block` 而短路跳过后续订阅者；
    /// 取消令牌触发时由底层传输层发送 `$/cancel` 并清理挂起请求后返回。
    pub async fn notify_hooks_with_workdir(
        &self,
        params: HookRunParams,
        workdir: Option<&Path>,
        cancel: CancellationToken,
    ) -> Result<()> {
        let _ = self.run_hooks_inner(params, workdir, cancel, false).await?;
        Ok(())
    }

    async fn run_hooks_inner(
        &self,
        params: HookRunParams,
        workdir: Option<&Path>,
        cancel: CancellationToken,
        short_circuit_on_block: bool,
    ) -> Result<HookRunResult> {
        let hooks = self.inner.registry.hooks_for_event(params.event);
        let max_out = self.inner.config.fault_policy.max_output_bytes;
        let mut annotations: Vec<String> = Vec::new();
        for hook in hooks {
            if cancel.is_cancelled() {
                return Err(PluginError::Cancelled("钩子链执行已取消".into()));
            }
            if hook.plugin_name == LEGACY_HOOKS_PLUGIN_NAME {
                let runner = {
                    let slot = self.inner.legacy_hooks.lock().unwrap();
                    slot.as_ref().map(|e| e.runner.clone())
                };
                if let Some(runner) = runner {
                    let mut out = execute_legacy_hook(&runner, &params, workdir, &cancel).await;
                    if let Some(msg) = out.message.take() {
                        let (bounded, _) = truncate_output_text(&msg, max_out);
                        out.message = Some(bounded);
                    }
                    match out.decision {
                        HookDecision::Block if short_circuit_on_block => return Ok(out),
                        HookDecision::Block
                        | HookDecision::Annotate
                        | HookDecision::Allow
                        | HookDecision::Other => {
                            if short_circuit_on_block {
                                if let Some(msg) = out.message {
                                    if !msg.trim().is_empty() {
                                        annotations.push(msg);
                                    }
                                }
                            }
                        }
                    }
                }
                continue;
            }
            let proc = {
                let running = self.inner.running.lock().unwrap();
                running
                    .get(&hook.plugin_name)
                    .and_then(|r| r.processes.get("hook"))
                    .cloned()
            };
            let Some(proc) = proc else {
                continue;
            };
            let timeout = self.hook_timeout_for(&hook.plugin_name);
            let res = proc
                .call(
                    methods::HOOK_RUN,
                    serde_json::to_value(&params).unwrap(),
                    timeout,
                    cancel.clone(),
                )
                .await;
            match res {
                Ok(val) => match serde_json::from_value::<HookRunResult>(val) {
                    Ok(mut out) => {
                        if let Some(msg) = out.message.take() {
                            let (bounded, _) = truncate_output_text(&msg, max_out);
                            out.message = Some(bounded);
                        }
                        match out.decision {
                            HookDecision::Block if short_circuit_on_block => return Ok(out),
                            HookDecision::Block
                            | HookDecision::Annotate
                            | HookDecision::Allow
                            | HookDecision::Other => {
                                if short_circuit_on_block {
                                    if let Some(msg) = out.message {
                                        if !msg.trim().is_empty() {
                                            annotations.push(msg);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Err(err) => {
                        tracing::warn!(plugin = %hook.plugin_name, "钩子返回值不合法，按 allow 放行：{err}");
                    }
                },
                Err(PluginError::Cancelled(msg)) => return Err(PluginError::Cancelled(msg)),
                Err(PluginError::Timeout(msg)) => {
                    tracing::warn!(plugin = %hook.plugin_name, "钩子超时，按 allow 放行：{msg}");
                }
                Err(err) => {
                    tracing::warn!(plugin = %hook.plugin_name, "钩子执行失败，按 allow 放行：{err}");
                }
            }
        }
        if annotations.is_empty() {
            Ok(HookRunResult {
                decision: HookDecision::Allow,
                message: None,
            })
        } else {
            let joined = annotations.join("\n");
            let (bounded, _) = truncate_output_text(&joined, max_out);
            Ok(HookRunResult {
                decision: HookDecision::Annotate,
                message: Some(bounded),
            })
        }
    }

    /// 调用所有已注册的观察器插件对节点给出评审意见（02 第 4.2、11 节）。
    pub async fn judge(
        &self,
        params: ObserverJudgeParams,
        cancel: CancellationToken,
    ) -> Vec<(String, ObserverJudgeResult)> {
        let observers = self.inner.registry.observers();
        let mut results = Vec::new();
        for obs in observers {
            let proc = {
                let running = self.inner.running.lock().unwrap();
                running
                    .get(&obs.plugin_name)
                    .and_then(|r| r.processes.get("observer"))
                    .cloned()
            };
            let Some(proc) = proc else {
                continue;
            };
            let timeout = self.call_timeout_for(&obs.plugin_name);
            match proc
                .call(
                    methods::OBSERVER_JUDGE,
                    serde_json::to_value(&params).unwrap(),
                    timeout,
                    cancel.clone(),
                )
                .await
            {
                Ok(val) => match serde_json::from_value::<ObserverJudgeResult>(val) {
                    Ok(mut judgement) => {
                        // 02 第 4.2 节硬规则：若客观结论为 failure，插件给 success 无效。
                        if params.objective.verdict == sa_protocol::plugin::ObserverVerdict::Failure
                            && judgement.verdict == sa_protocol::plugin::ObserverVerdict::Success
                        {
                            judgement.verdict = sa_protocol::plugin::ObserverVerdict::Failure;
                        }
                        if let Some(notes) = judgement.notes.take() {
                            let (bounded, _) = truncate_output_text(
                                &notes,
                                self.inner.config.fault_policy.max_output_bytes,
                            );
                            judgement.notes = Some(bounded);
                        }
                        results.push((obs.plugin_name, judgement));
                    }
                    Err(err) => {
                        tracing::warn!(plugin = %obs.plugin_name, "观察器返回不合法，已忽略：{err}");
                    }
                },
                Err(err) => {
                    tracing::warn!(plugin = %obs.plugin_name, "观察器调用失败，已忽略：{err}");
                }
            }
        }
        results
    }

    /// 直接调用指定插件某能力的任意协议方法（供测试及上层适配器复用）。
    pub async fn call_plugin(
        &self,
        name: &str,
        capability: &str,
        method: &str,
        params: Value,
        timeout: Duration,
        cancel: CancellationToken,
    ) -> Result<Value> {
        let proc = {
            let running = self.inner.running.lock().unwrap();
            let entry = running
                .get(name)
                .ok_or_else(|| PluginError::NotFound(format!("插件「{name}」未运行")))?;
            entry.processes.get(capability).cloned().ok_or_else(|| {
                PluginError::Incompatible(format!("插件「{name}」未提供 {capability} 能力"))
            })?
        };
        let bounded_timeout = timeout.min(self.inner.config.fault_policy.max_call_timeout);
        let mut val = proc.call(method, params, bounded_timeout, cancel).await?;
        truncate_json_value(&mut val, self.inner.config.fault_policy.max_output_bytes);
        Ok(val)
    }

    /// 调用支持流式 `$/progress` 通知的插件能力方法（如 `model/complete`），
    /// 实时截断并转发每条流式载荷至 `progress_tx`，同时在返回前确保全部已到达帧投递完毕。
    #[allow(clippy::too_many_arguments)]
    pub async fn call_plugin_with_progress(
        &self,
        name: &str,
        capability: &str,
        method: &str,
        params: Value,
        timeout: Duration,
        cancel: CancellationToken,
        progress_tx: tokio::sync::mpsc::UnboundedSender<Value>,
    ) -> Result<Value> {
        let proc = {
            let running = self.inner.running.lock().unwrap();
            let entry = running
                .get(name)
                .ok_or_else(|| PluginError::NotFound(format!("插件「{name}」未运行")))?;
            entry.processes.get(capability).cloned().ok_or_else(|| {
                PluginError::Incompatible(format!("插件「{name}」未提供 {capability} 能力"))
            })?
        };
        let bounded_timeout = timeout.min(self.inner.config.fault_policy.max_call_timeout);
        let max_out = self.inner.config.fault_policy.max_output_bytes;
        let (raw_tx, mut raw_rx) = tokio::sync::mpsc::unbounded_channel();
        let forward = tokio::spawn(async move {
            while let Some(mut item) = raw_rx.recv().await {
                truncate_json_value(&mut item, max_out);
                if progress_tx.send(item).is_err() {
                    break;
                }
            }
        });
        let call_res = proc
            .call_with_progress(method, params, bounded_timeout, cancel, raw_tx)
            .await;
        let _ = forward.await;
        let mut val = call_res?;
        truncate_json_value(&mut val, max_out);
        Ok(val)
    }

    /// 主动对运行中插件发一次心跳 `ping`。
    pub async fn ping_plugin(&self, name: &str, timeout: Duration) -> Result<()> {
        let proc = {
            let running = self.inner.running.lock().unwrap();
            running
                .get(name)
                .and_then(|r| r.unique_processes.first().cloned())
                .ok_or_else(|| PluginError::NotFound(format!("插件「{name}」未运行")))?
        };
        proc.ping(timeout).await
    }

    fn hook_timeout_for(&self, name: &str) -> Duration {
        let running = self.inner.running.lock().unwrap();
        let secs = running
            .get(name)
            .and_then(|r| r.manifest.limits.timeout_secs)
            .map(u64::from)
            .unwrap_or(DEFAULT_HOOK_TIMEOUT_SECS)
            .clamp(1, MAX_HOOK_TIMEOUT_SECS);
        Duration::from_secs(secs)
    }

    fn call_timeout_for(&self, name: &str) -> Duration {
        let max_secs = self
            .inner
            .config
            .fault_policy
            .max_call_timeout
            .as_secs()
            .max(1);
        let default_secs = self
            .inner
            .config
            .default_call_timeout
            .as_secs()
            .max(1)
            .min(max_secs);
        let running = self.inner.running.lock().unwrap();
        let secs = running
            .get(name)
            .and_then(|r| r.manifest.limits.timeout_secs)
            .map(u64::from)
            .unwrap_or(default_secs)
            .clamp(1, max_secs);
        Duration::from_secs(secs)
    }

    fn set_status(&self, status: PluginStatus) {
        self.inner
            .statuses
            .lock()
            .unwrap()
            .insert(status.name.clone(), status.clone());
        let _ = self.inner.events.send(status);
    }

    /// 查询运行中插件已协商的能力（便于调试与测试断言）。
    pub fn negotiated_capabilities(&self, name: &str) -> Option<PluginCapabilities> {
        self.inner
            .running
            .lock()
            .unwrap()
            .get(name)
            .map(|r| r.negotiated.clone())
    }
}

struct HostCallbackBridge {
    inner: Arc<HostInner>,
    instance_id: u64,
    generation: u64,
    active: Arc<AtomicBool>,
    plugin_name: String,
    plugin_version: String,
    plugin_config: BTreeMap<String, Value>,
    undo: Arc<Mutex<UndoTable>>,
}

/// `host/artifact/get` 一次最多读这么多字节；不给 `limit` 时按协议的句柄阈值读。
const MAX_ARTIFACT_READ_BYTES: u64 = 1024 * 1024;
/// `host/artifact/put` 一次最多存这么多字节（单条消息本来就有 4 MiB 上限）。
const MAX_ARTIFACT_PUT_BYTES: usize = 4 * 1024 * 1024;

impl HostCallbackBridge {
    fn artifact_store(
        &self,
    ) -> std::result::Result<Arc<sa_tools::ArtifactStore>, sa_protocol::plugin::JsonRpcError> {
        if !self.active.load(Ordering::SeqCst) {
            return Err(sa_protocol::plugin::JsonRpcError {
                code: error_code::SHUTTING_DOWN,
                message: "插件已停用或正在关闭".into(),
                data: None,
            });
        }
        self.inner.artifacts.lock().unwrap().clone().ok_or_else(|| {
            sa_protocol::plugin::JsonRpcError {
                code: error_code::DEPENDENCY_UNAVAILABLE,
                message: "主控没有启用产物库".into(),
                data: None,
            }
        })
    }
}

fn artifact_error(message: String, code: i32) -> sa_protocol::plugin::JsonRpcError {
    sa_protocol::plugin::JsonRpcError {
        code,
        message,
        data: None,
    }
}

#[async_trait]
impl HostCallbacks for HostCallbackBridge {
    async fn artifact_get(
        &self,
        _plugin: &str,
        params: sa_protocol::plugin::HostArtifactGetParams,
    ) -> std::result::Result<
        sa_protocol::plugin::HostArtifactGetResult,
        sa_protocol::plugin::JsonRpcError,
    > {
        use base64::Engine as _;
        let store = self.artifact_store()?;
        if store.locate(&params.artifact).is_none() {
            return Err(artifact_error(
                format!("{} 不是产物句柄", params.artifact),
                error_code::INVALID_PARAMS,
            ));
        }
        let limit = params
            .limit
            .unwrap_or(sa_protocol::plugin::ARTIFACT_HANDLE_THRESHOLD_BYTES as u64)
            .clamp(1, MAX_ARTIFACT_READ_BYTES) as usize;
        let slice =
            tokio::task::spawn_blocking(move || store.read(&params.artifact, params.offset, limit))
                .await
                .map_err(|e| artifact_error(e.to_string(), error_code::INTERNAL_ERROR))?
                .map_err(|e| {
                    artifact_error(format!("读不了产物：{e}"), error_code::INVALID_PARAMS)
                })?;
        let base64 = |raw: &[u8]| base64::engine::general_purpose::STANDARD.encode(raw);
        // 控制字符转义成 JSON 后最多涨到 6 倍，会撑破消息上限；比 base64 还长就改用 base64。
        let (content, encoding) = match String::from_utf8(slice.bytes) {
            Ok(text)
                if Value::from(text.as_str()).to_string().len()
                    <= text.len().div_ceil(3) * 4 + 2 =>
            {
                (text, "utf8")
            }
            Ok(text) => (base64(text.as_bytes()), "base64"),
            Err(raw) => (base64(raw.as_bytes()), "base64"),
        };
        Ok(sa_protocol::plugin::HostArtifactGetResult {
            content,
            encoding: encoding.into(),
            total_size: slice.total,
            eof: slice.eof,
            mime: None,
        })
    }

    async fn artifact_put(
        &self,
        _plugin: &str,
        params: sa_protocol::plugin::HostArtifactPutParams,
    ) -> std::result::Result<
        sa_protocol::plugin::HostArtifactPutResult,
        sa_protocol::plugin::JsonRpcError,
    > {
        use base64::Engine as _;
        let store = self.artifact_store()?;
        let bytes = match params.encoding.as_deref().unwrap_or("utf8") {
            "utf8" => params.content.into_bytes(),
            "base64" => base64::engine::general_purpose::STANDARD
                .decode(params.content.as_bytes())
                .map_err(|e| {
                    artifact_error(format!("base64 不对：{e}"), error_code::INVALID_PARAMS)
                })?,
            other => {
                return Err(artifact_error(
                    format!("不认识的编码：{other}"),
                    error_code::INVALID_PARAMS,
                ))
            }
        };
        if bytes.len() > MAX_ARTIFACT_PUT_BYTES {
            return Err(artifact_error(
                format!(
                    "产物太大：{} 字节，上限 {MAX_ARTIFACT_PUT_BYTES}",
                    bytes.len()
                ),
                error_code::MESSAGE_TOO_LARGE,
            ));
        }
        let artifact = tokio::task::spawn_blocking(move || store.put(&bytes))
            .await
            .map_err(|e| artifact_error(e.to_string(), error_code::INTERNAL_ERROR))?
            .map_err(|e| artifact_error(format!("存不了产物：{e}"), error_code::INTERNAL_ERROR))?;
        Ok(sa_protocol::plugin::HostArtifactPutResult {
            artifact: artifact.id,
            size: artifact.size,
            mime: params.mime,
        })
    }

    async fn trace_query(
        &self,
        _plugin: &str,
        params: sa_protocol::plugin::HostTraceQueryParams,
    ) -> std::result::Result<
        sa_protocol::plugin::HostTraceQueryResult,
        sa_protocol::plugin::JsonRpcError,
    > {
        if !self.active.load(Ordering::SeqCst) {
            return Err(sa_protocol::plugin::JsonRpcError {
                code: error_code::SHUTTING_DOWN,
                message: "插件已停用或正在关闭".into(),
                data: None,
            });
        }
        let source = self.inner.trace_source.lock().unwrap().clone();
        let items = match source {
            Some(source) => tokio::task::spawn_blocking(move || source(params))
                .await
                .unwrap_or_default(),
            None => vec![],
        };
        Ok(sa_protocol::plugin::HostTraceQueryResult { items })
    }

    async fn notify(
        &self,
        plugin: &str,
        params: HostNotifyParams,
    ) -> std::result::Result<(), sa_protocol::plugin::JsonRpcError> {
        if !self.active.load(Ordering::SeqCst) {
            return Err(sa_protocol::plugin::JsonRpcError {
                code: error_code::SHUTTING_DOWN,
                message: "插件已停用或正在关闭".into(),
                data: None,
            });
        }
        self.inner
            .notifications
            .lock()
            .unwrap()
            .push((plugin.to_string(), params));
        Ok(())
    }

    async fn config_get(
        &self,
        _plugin: &str,
        params: HostConfigGetParams,
    ) -> std::result::Result<HostConfigGetResult, sa_protocol::plugin::JsonRpcError> {
        let config = match params.key {
            Some(k) => self
                .plugin_config
                .get(&k)
                .map(|v| BTreeMap::from([(k, v.clone())]))
                .unwrap_or_default(),
            None => self.plugin_config.clone(),
        };
        Ok(HostConfigGetResult { config })
    }

    async fn card_show(
        &self,
        plugin: &str,
        params: CardShowParams,
    ) -> std::result::Result<CardShowResult, sa_protocol::plugin::JsonRpcError> {
        if params.kind == CardKind::Other {
            return Err(sa_protocol::plugin::JsonRpcError {
                code: error_code::INVALID_PARAMS,
                message: "不支持的卡片类型".into(),
                data: None,
            });
        }
        let mut undo = self.undo.lock().unwrap();
        if !self.active.load(Ordering::SeqCst) {
            return Err(sa_protocol::plugin::JsonRpcError {
                code: error_code::SHUTTING_DOWN,
                message: "插件已停用或正在关闭，禁止注册新卡片".into(),
                data: None,
            });
        }
        let card = self.inner.registry.register_card(
            plugin,
            params.room,
            params.kind,
            params.title,
            params.data,
            &mut undo,
        );
        Ok(CardShowResult { card: card.id })
    }

    async fn card_update(
        &self,
        plugin: &str,
        params: CardUpdateParams,
    ) -> std::result::Result<(), sa_protocol::plugin::JsonRpcError> {
        if !self.active.load(Ordering::SeqCst) {
            return Err(sa_protocol::plugin::JsonRpcError {
                code: error_code::SHUTTING_DOWN,
                message: "插件已停用或正在关闭".into(),
                data: None,
            });
        }
        if self
            .inner
            .registry
            .update_card(plugin, &params.card, params.data)
        {
            Ok(())
        } else {
            Err(sa_protocol::plugin::JsonRpcError {
                code: error_code::INVALID_PARAMS,
                message: format!("未找到属于当前插件的卡片「{}」", params.card),
                data: None,
            })
        }
    }

    async fn on_unhealthy(&self, plugin: &str, reason: String) {
        let dead = {
            let mut running = self.inner.running.lock().unwrap();
            if !self.active.load(Ordering::SeqCst) {
                return;
            }
            match running.get(plugin) {
                Some(entry) if entry.instance_id == self.instance_id => {
                    running.remove(plugin).inspect(|e| {
                        e.active.store(false, Ordering::SeqCst);
                    })
                }
                // 若尚未插入 running（握手收尾期间退出由 spawn_and_register_plugin 直接检出）或已换新实例，直接返回
                _ => return,
            }
        };

        if let Some(mut entry) = dead {
            if let Some(rm) = entry.resource_task.take() {
                rm.abort();
            }
            entry.undo.lock().unwrap().unwind(&self.inner.registry);
            let procs = entry.unique_processes;
            let mcps: Vec<Arc<McpServer>> =
                entry.mcp_servers.into_iter().map(|m| m.server).collect();
            let runtime_dir = entry.runtime_dir;
            let inner_logs = self.inner.clone();
            let plugin_logs_name = self.plugin_name.clone();
            let diag_reason = reason.clone();
            let (tx, rx) = watch::channel(false);
            {
                let mut sups = self.inner.supervisors.lock().unwrap();
                sups.entry(self.plugin_name.clone())
                    .or_default()
                    .retiring
                    .push(rx);
            }
            // 先立即归档故障瞬间的已有 stderr 与宿主诊断原因，确保随后收到的 plugin.updated 就能立刻查到致命日志；
            // 退场 shutdown 结束后再补充收尾排空的新增 stderr 行（避免丢掉退出前最后一行致命日志且不重复）。
            let snapshot_lens: Vec<usize> = procs.iter().map(|p| p.logs().len()).collect();
            archive_process_logs(
                &inner_logs,
                &plugin_logs_name,
                &procs,
                Some(format!("[宿主诊断] {diag_reason}")),
            );
            tokio::spawn(async move {
                for proc in &procs {
                    proc.shutdown().await;
                }
                let tail: Vec<String> = procs
                    .iter()
                    .zip(snapshot_lens.iter().copied())
                    .flat_map(|(p, prev)| p.logs().into_iter().skip(prev))
                    .collect();
                append_log_lines(&inner_logs, &plugin_logs_name, tail);
                for server in &mcps {
                    server.retire().await;
                }
                if let Some(rt_dir) = &runtime_dir {
                    let _ = std::fs::remove_dir_all(rt_dir);
                }
                let _ = tx.send(true);
            });
        }

        schedule_failure_recovery(
            self.inner.clone(),
            self.plugin_name.clone(),
            self.plugin_version.clone(),
            self.generation,
            reason,
        );
    }
}

fn schedule_failure_recovery(
    inner: Arc<HostInner>,
    plugin_name: String,
    plugin_version: String,
    expected_generation: u64,
    reason: String,
) {
    let policy = inner.config.fault_policy.clone();
    let status = {
        let mut sups = inner.supervisors.lock().unwrap();
        let Some(entry) = sups.get_mut(&plugin_name) else {
            return;
        };
        // 若期间已被停用、卸载、切换版本或手动重启（generation 已变更或清空），直接忽略本次过期故障，
        // 避免把 Disabled/新 Running 状态错覆写为 Failed 或污染熔断计数。
        let Some(spec) = entry
            .desired
            .as_ref()
            .filter(|d| d.generation == expected_generation)
            .cloned()
        else {
            return;
        };
        if let Some(old_task) = entry.restart_task.take() {
            old_task.abort();
        }
        match entry.breaker.record_failure(Instant::now(), &policy) {
            FailureAction::TripCircuit { count } => {
                let detail = if policy.auto_restart {
                    format!("已熔断（窗口内失败 {count} 次，最近原因：{reason}），需手动重启")
                } else {
                    reason
                };
                PluginStatus {
                    name: plugin_name.clone(),
                    version: plugin_version,
                    state: PluginState::Failed,
                    capabilities: vec![],
                    detail,
                }
            }
            FailureAction::RestartAfter { delay, attempt } => {
                let inner_bg = inner.clone();
                let handle = tokio::spawn(async move {
                    tokio::time::sleep(delay).await;
                    let host = PluginHost { inner: inner_bg };
                    host.attempt_supervised_restart(spec).await;
                });
                entry.restart_task = Some(handle);
                PluginStatus {
                    name: plugin_name.clone(),
                    version: plugin_version,
                    state: PluginState::Degraded,
                    capabilities: vec![],
                    detail: format!(
                        "插件异常（{reason}），将在 {:?} 后第 {attempt} 次自动重启",
                        delay
                    ),
                }
            }
        }
    };

    inner
        .statuses
        .lock()
        .unwrap()
        .insert(status.name.clone(), status.clone());
    let _ = inner.events.send(status);
}

fn is_transient_windows_lock(err: &std::io::Error) -> bool {
    err.kind() == std::io::ErrorKind::PermissionDenied
        || matches!(err.raw_os_error(), Some(32) | Some(5))
}

async fn remove_path_retry<F>(mut op: F) -> std::io::Result<()>
where
    F: FnMut() -> std::io::Result<()>,
{
    for attempt in 0..10 {
        match op() {
            Ok(()) => return Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) if attempt < 9 && is_transient_windows_lock(&err) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

async fn remove_dir_all_retry(path: &Path) -> std::io::Result<()> {
    remove_path_retry(|| std::fs::remove_dir_all(path)).await
}

async fn remove_file_retry(path: &Path) -> std::io::Result<()> {
    remove_path_retry(|| std::fs::remove_file(path)).await
}

/// 校验并解析插件清单中纯数据资产路径（`skills`/`prompts`/`strategies`），确保：
/// 1. 为合法插件相对路径（无 `..`、无绝对路径、无盘符）；
/// 2. 沿途每一级目录及目标本身均不是符号链接；
/// 3. 目标存在时其规范化真实路径严格落在插件安装包根目录以内。
fn resolve_contained_asset_path(plugin_dir_abs: &Path, rel: &str) -> Result<PathBuf> {
    if !is_safe_plugin_rel_path(rel) {
        return Err(PluginError::InvalidManifest(format!(
            "纯数据资产路径「{rel}」越出插件包目录"
        )));
    }
    let candidate = plugin_dir_abs.join(rel);
    if !is_path_strictly_contained_without_symlinks(plugin_dir_abs, &candidate) {
        return Err(PluginError::InvalidManifest(format!(
            "纯数据资产路径「{rel}」包含符号链接或越出插件包根目录"
        )));
    }
    Ok(candidate)
}

/// 检查 `target` 是否在无符号链接跳出的前提下严格位于 `root` 内。
fn is_path_strictly_contained_without_symlinks(root: &Path, target: &Path) -> bool {
    let Ok(root_canon) = root.canonicalize() else {
        return false;
    };
    let Ok(rel) = target
        .strip_prefix(&root_canon)
        .or_else(|_| target.strip_prefix(root))
    else {
        return false;
    };
    let mut cur = root_canon.clone();
    for comp in rel.components() {
        match comp {
            std::path::Component::Normal(part) => {
                cur.push(part);
                if let Ok(meta) = std::fs::symlink_metadata(&cur) {
                    if meta.file_type().is_symlink() {
                        return false;
                    }
                }
            }
            std::path::Component::CurDir => {}
            _ => return false,
        }
    }
    if cur.exists() {
        let Ok(cur_canon) = cur.canonicalize() else {
            return false;
        };
        cur_canon.starts_with(&root_canon)
    } else {
        cur.starts_with(&root_canon)
    }
}

/// 校验远程 HTTP MCP 端点 URL 是否满足清单 `[permissions].network` 声明（总纲 §5.8）：
/// 复用与 `sa-tools::mcp::http` 完全一致的 `parse_http_mcp_url`（WHATWG `reqwest::Url`），
/// 返回规范化后的 URL 字符串，杜绝权限校验与实际请求目标之间的解析差异。
fn validate_url_against_network_permission(
    raw_url: &str,
    perm: &NetworkPermission,
) -> std::result::Result<String, String> {
    let (canonical_url, host) = sa_tools::mcp::parse_http_mcp_url(raw_url).map_err(|e| e.0)?;
    match perm {
        NetworkPermission::Flag(false) => Err(format!(
            "插件未声明 network 权限（network = false），禁止连接远程 MCP 地址「{raw_url}」"
        )),
        NetworkPermission::Flag(true) => Ok(canonical_url),
        NetworkPermission::Domains(domains) => {
            let allowed = domains.iter().any(|entry| {
                let d = entry.trim().trim_end_matches('.').to_ascii_lowercase();
                if d.is_empty() {
                    return false;
                }
                if let Some(suffix) = d.strip_prefix("*.") {
                    !suffix.is_empty() && (host == suffix || host.ends_with(&format!(".{suffix}")))
                } else {
                    host == d
                }
            });
            if allowed {
                Ok(canonical_url)
            } else {
                Err(format!(
                    "远程 MCP 主机「{host}」不在插件 permissions.network 允许域名列表中"
                ))
            }
        }
    }
}

fn archive_process_logs(
    inner: &HostInner,
    name: &str,
    procs: &[Arc<PluginProcess>],
    diagnostic: Option<String>,
) {
    let mut lines: Vec<String> = procs.iter().flat_map(|p| p.logs()).collect();
    if let Some(diag) = diagnostic {
        lines.push(diag);
    }
    append_log_lines(inner, name, lines);
}

fn append_log_lines(inner: &HostInner, name: &str, lines: impl IntoIterator<Item = String>) {
    let mut iter = lines.into_iter().peekable();
    if iter.peek().is_none() {
        return;
    }
    let mut history = inner.log_history.lock().unwrap();
    let q = history
        .entry(name.to_string())
        .or_insert_with(|| VecDeque::with_capacity(MAX_STDERR_LOG_LINES));
    for line in iter {
        if q.len() >= MAX_STDERR_LOG_LINES {
            q.pop_front();
        }
        q.push_back(line);
    }
}

fn compare_semver_desc(a: &str, b: &str) -> std::cmp::Ordering {
    fn parse_core(v: &str) -> Option<(u64, u64, u64, bool)> {
        let no_build = v.split('+').next().unwrap_or(v);
        let (core, pre) = match no_build.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (no_build, None),
        };
        let mut parts = core.split('.');
        let maj = parts.next()?.parse().ok()?;
        let min = parts.next()?.parse().ok()?;
        let pat = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        // 正式版（无 prerelease）排在同主次修订号的预发布版之前。
        Some((maj, min, pat, pre.is_none()))
    }
    match (parse_core(a), parse_core(b)) {
        (Some(pa), Some(pb)) => pb.cmp(&pa).then_with(|| b.cmp(a)),
        _ => b.cmp(a),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_permission_gates_http_mcp_urls() {
        assert!(validate_url_against_network_permission(
            "https://api.github.com/mcp",
            &NetworkPermission::Flag(false)
        )
        .is_err());
        assert!(validate_url_against_network_permission(
            "https://api.github.com/mcp",
            &NetworkPermission::Flag(true)
        )
        .is_ok());
        let domains =
            NetworkPermission::Domains(vec!["api.github.com".into(), "*.internal.example".into()]);
        assert!(validate_url_against_network_permission(
            "https://API.GITHUB.COM:8443/mcp",
            &domains
        )
        .is_ok());
        assert!(validate_url_against_network_permission(
            "https://mcp.internal.example/rpc",
            &domains
        )
        .is_ok());
        assert!(
            validate_url_against_network_permission("https://evil.example.org/mcp", &domains)
                .is_err()
        );
        assert!(validate_url_against_network_permission(
            "file:///etc/passwd",
            &NetworkPermission::Flag(true)
        )
        .is_err());
        assert!(validate_url_against_network_permission(
            "https://api.github.com@evil.example.org/mcp",
            &domains
        )
        .is_err());
        assert!(validate_url_against_network_permission(
            "https://evil.example.org\\@api.github.com/mcp",
            &domains
        )
        .is_err());
    }
}
