//! 插件管理辅助层（P2-7：总纲 §5.3、§5.8、§5.9 与 05-接口 第 3 节）：
//!
//! 为 HTTP 接口（`sa-server`）与命令行（`sa-cli`）提供统一的：
//! - 清单权限视图转换、升级权限增量比对（`diff_new_permissions`）、配置项类型校验；
//! - 两阶段安全安装器（`PendingInstallManager`）：先拉取/拷贝至 `.pending/<install_id>/` 并校验
//!   `myriad-plugin.toml` 与 SHA-256，返回权限清单给用户确认；确认时复核 SHA-256 再原子落盘，
//!   杜绝预检与确认之间的 TOCTOU 篡改。

use crate::legacy_hooks::LEGACY_HOOKS_PLUGIN_NAME;
use crate::legacy_mcp::LEGACY_MCP_PLUGIN_PREFIX;
use crate::legacy_skills::MY_SKILLS_PLUGIN_NAME;
use crate::manifest::{copy_plugin_dir, hash_directory, load_manifest, resolve_absolute_path};
use crate::{PluginError, PluginHost, PluginState, Result};
use sa_protocol::plugin::{
    is_valid_plugin_name, protocol_req_matches, ConfigFieldType, NetworkPermission, PluginManifest,
    PluginOrigin, PluginPermissions, PLUGIN_PROTOCOL_MAJOR, PLUGIN_PROTOCOL_MINOR,
};
use sa_protocol::{
    ConfirmPluginInstallRequest, PluginApiState, PluginConfigField, PluginInstallPreview,
    PluginPermissionView, PluginSummary, PreparePluginInstallRequest,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const PENDING_TTL: Duration = Duration::from_secs(15 * 60);
const MAX_PENDING_INSTALLS: usize = 32;
const GIT_CLONE_TIMEOUT: Duration = Duration::from_secs(60);

static PENDING_SEQ: AtomicU64 = AtomicU64::new(1);

pub fn is_reserved_builtin_plugin(name: &str) -> bool {
    name == LEGACY_HOOKS_PLUGIN_NAME
        || name == MY_SKILLS_PLUGIN_NAME
        || name.starts_with(LEGACY_MCP_PLUGIN_PREFIX)
}

pub fn api_state(state: PluginState) -> PluginApiState {
    match state {
        PluginState::Installed => PluginApiState::Installed,
        PluginState::Running => PluginApiState::Running,
        PluginState::Degraded => PluginApiState::Degraded,
        PluginState::Disabled => PluginApiState::Disabled,
        PluginState::Incompatible => PluginApiState::Incompatible,
        PluginState::Failed => PluginApiState::Failed,
    }
}

pub fn manifest_origin_label(origin: PluginOrigin) -> String {
    match origin {
        PluginOrigin::Human => "human".into(),
        PluginOrigin::Evolved => "evolved".into(),
        PluginOrigin::Other => "human".into(),
    }
}

pub fn manifest_capability_labels(manifest: &PluginManifest) -> Vec<String> {
    let mut caps = Vec::new();
    if manifest.provides.hooks.is_some() {
        caps.push("hook".into());
    }
    if manifest.provides.observer.is_some() {
        caps.push("observer".into());
    }
    if manifest.provides.channel.is_some() {
        caps.push("channel".into());
    }
    if manifest.provides.model.is_some() {
        caps.push("model".into());
    }
    if manifest.provides.memory.is_some() {
        caps.push("memory".into());
    }
    if manifest.provides.tools.is_some() {
        caps.push("tools".into());
    }
    if manifest.provides.harness.is_some() {
        caps.push("harness".into());
    }
    if manifest.provides.skills.is_some() {
        caps.push("skills".into());
    }
    if manifest.provides.prompts.is_some() {
        caps.push("prompts".into());
    }
    if manifest.provides.strategies.is_some() {
        caps.push("strategies".into());
    }
    caps
}

pub fn manifest_permissions_view(perms: &PluginPermissions) -> PluginPermissionView {
    let (network_mode, network_domains) = match &perms.network {
        NetworkPermission::Flag(false) => ("disabled".into(), Vec::new()),
        NetworkPermission::Flag(true) => ("all".into(), Vec::new()),
        NetworkPermission::Domains(domains) => {
            if domains.is_empty() {
                ("disabled".into(), Vec::new())
            } else {
                ("domains".into(), domains.clone())
            }
        }
    };
    PluginPermissionView {
        read: perms.read.clone(),
        write: perms.write.clone(),
        exec: perms.exec,
        network_mode,
        network_domains,
        secrets: perms.secrets.clone(),
        trace_read: perms.trace.read,
        artifact_read: perms.artifact.read,
        // 02 第 6 节：尚未启用操作系统级强制沙箱（Landlock/seccomp/受限令牌）时必须显式标明「仅声明，未强制」。
        enforcement: "declared_only".into(),
    }
}

pub fn manifest_config_schema(manifest: &PluginManifest) -> Vec<PluginConfigField> {
    manifest
        .config
        .iter()
        .map(|(key, spec)| {
            let field_type = match spec.field_type {
                ConfigFieldType::String => "string",
                ConfigFieldType::Integer => "integer",
                ConfigFieldType::Number => "number",
                ConfigFieldType::Boolean => "boolean",
                ConfigFieldType::Array => "array",
                ConfigFieldType::Object => "object",
                ConfigFieldType::Other => "string",
            };
            PluginConfigField {
                key: key.clone(),
                field_type: field_type.into(),
                label: spec.label.clone().unwrap_or_else(|| key.clone()),
                description: spec.description.clone().unwrap_or_default(),
                required: spec.required,
                default_value: spec.default.clone(),
            }
        })
        .collect()
}

/// 校验用户提交的插件配置值是否符合清单 `[config.<key>]` 的类型与必填要求。
pub fn validate_config_values(
    manifest: &PluginManifest,
    config: &BTreeMap<String, Value>,
) -> Result<()> {
    for (key, spec) in &manifest.config {
        match config.get(key) {
            None | Some(Value::Null) => {
                if spec.required && spec.default.is_none() {
                    return Err(PluginError::InvalidManifest(format!(
                        "配置项「{key}」为必填项"
                    )));
                }
            }
            Some(val) => {
                let ok = match spec.field_type {
                    ConfigFieldType::String => val.is_string(),
                    ConfigFieldType::Integer => val.as_i64().is_some() || val.as_u64().is_some(),
                    ConfigFieldType::Number => val.is_number(),
                    ConfigFieldType::Boolean => val.is_boolean(),
                    ConfigFieldType::Array => val.is_array(),
                    ConfigFieldType::Object => val.is_object(),
                    ConfigFieldType::Other => true,
                };
                if !ok {
                    return Err(PluginError::InvalidManifest(format!(
                        "配置项「{key}」类型不匹配，期望 {:?}",
                        spec.field_type
                    )));
                }
            }
        }
    }
    Ok(())
}

/// 比较旧版本与新版本权限：找出新版本比旧版本**多出来**的权限项，用于升级时显式提醒用户重新确认（总纲 §5.8）。
pub fn diff_new_permissions(old: &PluginPermissions, new: &PluginPermissions) -> Vec<String> {
    let mut added = Vec::new();
    let old_read: BTreeSet<&str> = old.read.iter().map(String::as_str).collect();
    for path in &new.read {
        if !old_read.contains(path.as_str()) {
            added.push(format!("新增读取目录：{path}"));
        }
    }
    let old_write: BTreeSet<&str> = old.write.iter().map(String::as_str).collect();
    for path in &new.write {
        if !old_write.contains(path.as_str()) {
            added.push(format!("新增写入目录：{path}"));
        }
    }
    if !old.exec && new.exec {
        added.push("新增命令执行权限（exec = true）".into());
    }
    match (&old.network, &new.network) {
        (NetworkPermission::Flag(true), _) => {}
        (_, NetworkPermission::Flag(true)) => {
            added.push("新增不限域名网络访问权限（network = true）".into());
        }
        (NetworkPermission::Flag(false), NetworkPermission::Domains(domains)) => {
            for d in domains {
                added.push(format!("新增网络访问域名：{d}"));
            }
        }
        (NetworkPermission::Domains(old_d), NetworkPermission::Domains(new_d)) => {
            let old_set: BTreeSet<String> = old_d.iter().map(|s| s.to_ascii_lowercase()).collect();
            for d in new_d {
                if !old_set.contains(&d.to_ascii_lowercase()) {
                    added.push(format!("新增网络访问域名：{d}"));
                }
            }
        }
        (_, NetworkPermission::Flag(false)) => {}
    }
    let old_secrets: BTreeSet<&str> = old.secrets.iter().map(String::as_str).collect();
    for secret in &new.secrets {
        if !old_secrets.contains(secret.as_str()) {
            added.push(format!("新增环境变量密钥声明：{secret}"));
        }
    }
    if !old.trace.read && new.trace.read {
        added.push("新增轨迹读取权限（trace.read = true）".into());
    }
    if !old.artifact.read && new.artifact.read {
        added.push("新增产物读取权限（artifact.read = true）".into());
    }
    added
}

pub fn builtin_metadata(name: &str) -> Option<(String, PluginPermissionView)> {
    if name == MY_SKILLS_PLUGIN_NAME {
        return Some((
            "内置纯数据插件：自动读取数据目录下的用户技能（skills/）".into(),
            PluginPermissionView {
                read: vec!["skills".into()],
                write: vec![],
                exec: false,
                network_mode: "disabled".into(),
                network_domains: vec![],
                secrets: vec![],
                trace_read: false,
                artifact_read: false,
                enforcement: "builtin".into(),
            },
        ));
    }
    if name == LEGACY_HOOKS_PLUGIN_NAME {
        return Some((
            "内置兼容插件：托管 config.toml 中的 [[hooks]] 生命周期钩子".into(),
            PluginPermissionView {
                read: vec!["workdir".into()],
                write: vec![],
                exec: true,
                network_mode: "disabled".into(),
                network_domains: vec![],
                secrets: vec![],
                trace_read: false,
                artifact_read: false,
                enforcement: "builtin".into(),
            },
        ));
    }
    if name.starts_with(LEGACY_MCP_PLUGIN_PREFIX) {
        return Some((
            "内置兼容插件：托管 config.toml 中的 [mcp.*] 外部工具服务".into(),
            PluginPermissionView {
                read: vec![],
                write: vec![],
                exec: true,
                network_mode: "disabled".into(),
                network_domains: vec![],
                secrets: vec![],
                trace_read: false,
                artifact_read: false,
                enforcement: "builtin".into(),
            },
        ));
    }
    None
}

struct PendingInstall {
    name: String,
    version: String,
    source: String,
    sha256: String,
    staged_dir: PathBuf,
    created_at: Instant,
}

/// 管理两阶段安装暂存区（`POST /api/plugins` 预检 → `POST /api/plugins/{name}/confirm` 确认落盘）。
pub struct PendingInstallManager {
    pending: Mutex<BTreeMap<String, PendingInstall>>,
}

impl Default for PendingInstallManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for PendingInstallManager {
    fn drop(&mut self) {
        if let Ok(mut map) = self.pending.lock() {
            for (_, entry) in std::mem::take(&mut *map) {
                let _ = std::fs::remove_dir_all(&entry.staged_dir);
            }
        }
    }
}

impl PendingInstallManager {
    pub fn new() -> Self {
        Self {
            pending: Mutex::new(BTreeMap::new()),
        }
    }

    /// 预检安装来源：解析清单、校验 SHA-256、拷贝到 `.pending/<install_id>/` 并返回权限预览。
    pub async fn prepare(
        &self,
        host: &PluginHost,
        req: &PreparePluginInstallRequest,
    ) -> Result<PluginInstallPreview> {
        self.prune_expired();
        let source_raw = req.source.trim();
        if source_raw.is_empty() {
            return Err(PluginError::InvalidManifest("插件来源不能为空".into()));
        }
        let expected_sha = normalize_expected_sha256(req.sha256.as_deref())?;

        let pending_root = host.plugins_dir().join(".pending");
        std::fs::create_dir_all(&pending_root)?;
        let install_id = format!(
            "inst-{}-{}",
            std::process::id(),
            PENDING_SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let staged_dir = pending_root.join(&install_id);

        let canonical_source =
            match stage_source_into(source_raw, expected_sha.as_deref(), &staged_dir).await {
                Ok(src) => src,
                Err(err) => {
                    let _ = std::fs::remove_dir_all(&staged_dir);
                    return Err(err);
                }
            };

        let manifest = match load_manifest(&staged_dir) {
            Ok(m) => m,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&staged_dir);
                return Err(err);
            }
        };
        if is_reserved_builtin_plugin(&manifest.plugin.name) {
            let _ = std::fs::remove_dir_all(&staged_dir);
            return Err(PluginError::InvalidManifest(format!(
                "插件名「{}」为内置兼容插件保留名称",
                manifest.plugin.name
            )));
        }
        if !protocol_req_matches(
            &manifest.requires.protocol,
            PLUGIN_PROTOCOL_MAJOR,
            PLUGIN_PROTOCOL_MINOR,
        ) {
            let _ = std::fs::remove_dir_all(&staged_dir);
            return Err(PluginError::Incompatible(format!(
                "插件要求协议「{}」，当前宿主为 {}.{}",
                manifest.requires.protocol, PLUGIN_PROTOCOL_MAJOR, PLUGIN_PROTOCOL_MINOR
            )));
        }

        let actual_sha = match hash_directory(&staged_dir) {
            Ok(h) => h,
            Err(err) => {
                let _ = std::fs::remove_dir_all(&staged_dir);
                return Err(err);
            }
        };
        if let Some(expected) = &expected_sha {
            if actual_sha != *expected {
                let _ = std::fs::remove_dir_all(&staged_dir);
                return Err(PluginError::InvalidManifest(format!(
                    "插件 SHA-256 校验失败：期望 {expected}，实际 {actual_sha}"
                )));
            }
        }

        let existing_manifest = host.plugin_manifest(&manifest.plugin.name, None);
        let already_installed = existing_manifest.is_some();
        let new_permissions = existing_manifest
            .as_ref()
            .map(|old| diff_new_permissions(&old.permissions, &manifest.permissions))
            .unwrap_or_default();

        let preview = PluginInstallPreview {
            install_id: install_id.clone(),
            name: manifest.plugin.name.clone(),
            version: manifest.plugin.version.clone(),
            description: manifest.plugin.description.clone().unwrap_or_default(),
            authors: manifest.plugin.authors.clone(),
            origin: manifest_origin_label(manifest.plugin.origin),
            protocol: manifest.requires.protocol.clone(),
            source: canonical_source.clone(),
            sha256: actual_sha.clone(),
            capabilities: manifest_capability_labels(&manifest),
            permissions: manifest_permissions_view(&manifest.permissions),
            already_installed,
            new_permissions,
            config_schema: manifest_config_schema(&manifest),
        };

        {
            let mut map = self.pending.lock().unwrap();
            while map.len() >= MAX_PENDING_INSTALLS {
                if let Some(oldest_key) = map
                    .iter()
                    .min_by_key(|(_, v)| v.created_at)
                    .map(|(k, _)| k.clone())
                {
                    if let Some(old) = map.remove(&oldest_key) {
                        let _ = std::fs::remove_dir_all(&old.staged_dir);
                    }
                } else {
                    break;
                }
            }
            map.insert(
                install_id,
                PendingInstall {
                    name: manifest.plugin.name,
                    version: manifest.plugin.version,
                    source: canonical_source,
                    sha256: actual_sha,
                    staged_dir,
                    created_at: Instant::now(),
                },
            );
        }

        Ok(preview)
    }

    /// 确认权限后完成安装（优先消费 `install_id` 暂存目录；也兼容直接传 `source` + `sha256` 的自动化调用）。
    pub async fn confirm(
        &self,
        host: &PluginHost,
        name: &str,
        req: &ConfirmPluginInstallRequest,
    ) -> Result<PluginSummary> {
        self.prune_expired();
        if !is_valid_plugin_name(name) {
            return Err(PluginError::InvalidManifest(format!(
                "非法插件名称「{name}」"
            )));
        }

        let pending = if let Some(install_id) = req
            .install_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let removed = self.pending.lock().unwrap().remove(install_id);
            let Some(entry) = removed else {
                return Err(PluginError::NotFound(format!(
                    "安装确认凭证「{install_id}」不存在或已过期，请重新预检插件权限"
                )));
            };
            if entry.created_at.elapsed() > PENDING_TTL {
                let _ = std::fs::remove_dir_all(&entry.staged_dir);
                return Err(PluginError::NotFound(
                    "安装确认凭证已过期，请重新预检插件权限".into(),
                ));
            }
            if entry.name != name {
                let _ = std::fs::remove_dir_all(&entry.staged_dir);
                return Err(PluginError::InvalidManifest(format!(
                    "确认路径插件名「{name}」与预检插件名「{}」不一致",
                    entry.name
                )));
            }
            entry
        } else if let Some(source) = req
            .source
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let preview = self
                .prepare(
                    host,
                    &PreparePluginInstallRequest {
                        source: source.to_string(),
                        sha256: req.sha256.clone(),
                    },
                )
                .await?;
            if preview.name != name {
                if let Some(old) = self.pending.lock().unwrap().remove(&preview.install_id) {
                    let _ = std::fs::remove_dir_all(&old.staged_dir);
                }
                return Err(PluginError::InvalidManifest(format!(
                    "确认路径插件名「{name}」与清单插件名「{}」不一致",
                    preview.name
                )));
            }
            self.pending
                .lock()
                .unwrap()
                .remove(&preview.install_id)
                .ok_or_else(|| PluginError::NotFound("暂存安装记录丢失".into()))?
        } else {
            return Err(PluginError::InvalidManifest(
                "确认安装必须提供 install_id（来自 POST /api/plugins 预检）或 source".into(),
            ));
        };

        let install_res: Result<()> = async {
            let current_sha = hash_directory(&pending.staged_dir)?;
            if current_sha != pending.sha256 {
                return Err(PluginError::InvalidManifest(format!(
                    "暂存插件内容在确认前被篡改：期望 {}，实际 {}",
                    pending.sha256, current_sha
                )));
            }
            let manifest = host
                .install_dir_with_source(&pending.staged_dir, &pending.source)
                .await?;
            if req.enable.unwrap_or(true) {
                host.enable(&manifest.plugin.name, Some(&manifest.plugin.version))
                    .await?;
            }
            Ok(())
        }
        .await;

        let _ = std::fs::remove_dir_all(&pending.staged_dir);
        install_res?;

        host.summary(&pending.name).ok_or_else(|| {
            PluginError::Process(format!(
                "插件「{}@{}」安装完成后未出现在宿主列表",
                pending.name, pending.version
            ))
        })
    }

    fn prune_expired(&self) {
        let mut expired = Vec::new();
        {
            let mut map = self.pending.lock().unwrap();
            let now = Instant::now();
            map.retain(|_, v| {
                if now.saturating_duration_since(v.created_at) > PENDING_TTL {
                    expired.push(v.staged_dir.clone());
                    false
                } else {
                    true
                }
            });
        }
        for dir in expired {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

fn normalize_expected_sha256(raw: Option<&str>) -> Result<Option<String>> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let lower = s.to_ascii_lowercase();
    if lower.len() != 64 || !lower.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(PluginError::InvalidManifest(
            "sha256 必须是 64 位十六进制字符串".into(),
        ));
    }
    Ok(Some(lower))
}

async fn stage_source_into(
    source_raw: &str,
    expected_sha: Option<&str>,
    staged_dir: &Path,
) -> Result<String> {
    if let Some(git_spec) = source_raw.strip_prefix("git+") {
        if expected_sha.is_none() {
            return Err(PluginError::InvalidManifest(
                "从远程 Git 仓库安装插件必须提供 sha256 校验值（总纲 §5.3）".into(),
            ));
        }
        let (url, git_ref) = match git_spec.split_once('#') {
            Some((u, r)) => (u.trim(), Some(r.trim()).filter(|r| !r.is_empty())),
            None => (git_spec.trim(), None),
        };
        if !(url.starts_with("https://") || url.starts_with("http://"))
            || url.starts_with('-')
            || url.chars().any(char::is_whitespace)
        {
            return Err(PluginError::InvalidManifest(format!(
                "仅支持安全的 git+https:// 或 git+http:// 来源：{source_raw}"
            )));
        }
        if let Some(r) = git_ref {
            if r.starts_with('-') || r.chars().any(char::is_whitespace) {
                return Err(PluginError::InvalidManifest(format!(
                    "非法的 Git 引用名：{r}"
                )));
            }
        }

        let clone_parent = staged_dir
            .parent()
            .ok_or_else(|| PluginError::InvalidManifest("非法暂存目录".into()))?;
        let clone_dir = clone_parent.join(format!(
            ".git-clone-{}-{}",
            std::process::id(),
            PENDING_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let mut cmd = tokio::process::Command::new("git");
        cmd.arg("-c")
            .arg("core.symlinks=false")
            .arg("clone")
            .arg("--depth")
            .arg("1");
        if let Some(r) = git_ref {
            cmd.arg("--branch").arg(r);
        }
        cmd.arg("--").arg(url).arg(&clone_dir);
        cmd.env("GIT_TERMINAL_PROMPT", "0");

        let out = tokio::time::timeout(GIT_CLONE_TIMEOUT, cmd.output())
            .await
            .map_err(|_| {
                let _ = std::fs::remove_dir_all(&clone_dir);
                PluginError::Timeout("拉取 Git 插件仓库超时".into())
            })?
            .map_err(|e| {
                let _ = std::fs::remove_dir_all(&clone_dir);
                PluginError::Process(format!("执行 git clone 失败：{e}"))
            })?;
        if !out.status.success() {
            let _ = std::fs::remove_dir_all(&clone_dir);
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(PluginError::Process(format!("拉取 Git 插件失败：{stderr}")));
        }
        let dot_git = clone_dir.join(".git");
        if dot_git.exists() {
            let _ = std::fs::remove_dir_all(&dot_git);
        }
        let copy_res = copy_plugin_dir(&clone_dir, staged_dir);
        let _ = std::fs::remove_dir_all(&clone_dir);
        copy_res?;
        return Ok(source_raw.to_string());
    }

    if source_raw.starts_with("http://") || source_raw.starts_with("https://") {
        return Err(PluginError::InvalidManifest(
            "暂不支持直接从 HTTP 压缩包安装；请使用本地目录路径或 git+https://<仓库>#<标签> 并附带 sha256"
                .into(),
        ));
    }

    let local_raw = source_raw.strip_prefix("path:").unwrap_or(source_raw);
    let local_path = Path::new(local_raw);
    if !local_path.is_dir() {
        return Err(PluginError::InvalidManifest(format!(
            "本地插件目录不存在或不是目录：{}",
            local_path.display()
        )));
    }
    let abs = resolve_absolute_path(local_path)?;
    // 拷贝至暂存目录前先校验源目录内存在合法的 myriad-plugin.toml，防止误传大目录（如 / 或 $HOME）被整树复制。
    let _ = load_manifest(&abs)?;
    copy_plugin_dir(&abs, staged_dir)?;
    Ok(format!("path:{}", abs.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_protocol::plugin::{ArtifactPermission, TracePermission};

    #[test]
    fn diff_new_permissions_flags_every_elevation() {
        let old = PluginPermissions {
            read: vec!["data".into()],
            write: vec![],
            exec: false,
            network: NetworkPermission::Domains(vec!["api.example.com".into()]),
            secrets: vec!["TOKEN_A".into()],
            trace: TracePermission { read: false },
            artifact: ArtifactPermission { read: false },
        };
        let new = PluginPermissions {
            read: vec!["data".into(), "workdir".into()],
            write: vec!["workdir".into()],
            exec: true,
            network: NetworkPermission::Domains(vec![
                "api.example.com".into(),
                "cdn.example.com".into(),
            ]),
            secrets: vec!["TOKEN_A".into(), "TOKEN_B".into()],
            trace: TracePermission { read: true },
            artifact: ArtifactPermission { read: true },
        };
        let diff = diff_new_permissions(&old, &new);
        assert_eq!(diff.len(), 7, "diff was: {diff:?}");
        assert!(diff
            .iter()
            .any(|d| d.contains("workdir") && d.contains("读取")));
        assert!(diff
            .iter()
            .any(|d| d.contains("workdir") && d.contains("写入")));
        assert!(diff.iter().any(|d| d.contains("exec")));
        assert!(diff.iter().any(|d| d.contains("cdn.example.com")));
        assert!(diff.iter().any(|d| d.contains("TOKEN_B")));
        assert!(diff.iter().any(|d| d.contains("trace.read")));
        assert!(diff.iter().any(|d| d.contains("artifact.read")));
    }
}
