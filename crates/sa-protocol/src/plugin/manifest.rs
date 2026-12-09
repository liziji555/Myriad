//! 插件清单 `myriad-plugin.toml` 类型与静态校验（02 插件协议 第 6 节）。

use crate::impl_extensible_enum_schema;
use crate::plugin::capabilities::HookEvent;
use schemars::{json_schema, JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::collections::BTreeMap;

/// 官方 SemVer 2.0.0 完整正则表达式（含 prerelease 无前导零规则与 build metadata 校验）。
pub const SEMVER_2_0_REGEX: &str = r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-((?:0|[1-9][0-9]*|[0-9]*[a-zA-Z-][0-9a-zA-Z-]*)(?:\.(?:0|[1-9][0-9]*|[0-9]*[a-zA-Z-][0-9a-zA-Z-]*))*))?(?:\+([0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*))?$";

/// 插件来源标记（02 第 6 节）：人工编写或自进化生成。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginOrigin {
    #[default]
    Human,
    Evolved,
    #[serde(other)]
    Other,
}

impl_extensible_enum_schema!(
    PluginOrigin,
    "PluginOrigin",
    "插件来源标记（02 第 6 节）。",
    ["human", "evolved"]
);

/// `[plugin]` 基础元信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginMeta {
    /// 必填，符合 `^[a-z][a-z0-9-]{1,40}$`。
    #[schemars(regex(pattern = r"^[a-z][a-z0-9-]{1,40}$"))]
    pub name: String,
    /// 必填，完整 SemVer 2.0.0 版本号（如 `1.3.0`、`1.3.0-beta.1+sha.5114f85`）。
    #[schemars(regex(
        pattern = r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-((?:0|[1-9][0-9]*|[0-9]*[a-zA-Z-][0-9a-zA-Z-]*)(?:\.(?:0|[1-9][0-9]*|[0-9]*[a-zA-Z-][0-9a-zA-Z-]*))*))?(?:\+([0-9a-zA-Z-]+(?:\.[0-9a-zA-Z-]+)*))?$"
    ))]
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    #[serde(default)]
    pub origin: PluginOrigin,
}

/// `[requires]` 协议与依赖声明。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginRequires {
    /// 必填，所需插件协议版本范围（如 `^1.0`、`>=1.0`、`1.0`，不允许前后空白）。
    #[schemars(regex(pattern = r"^(>=|\^|~|=)?(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$"))]
    pub protocol: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub myriad: Option<String>,
    #[serde(default)]
    pub services: Vec<String>,
}

fn command_array_schema() -> Value {
    serde_json::json!({
        "type": "array",
        "minItems": 1,
        "prefixItems": [
            { "type": "string", "minLength": 1, "pattern": r"\S" }
        ],
        "items": { "type": "string" }
    })
}

fn exclusive_transport_one_of() -> Value {
    let cmd = command_array_schema();
    serde_json::json!([
        {
            "required": ["command"],
            "properties": { "command": cmd },
            "not": { "required": ["url"] }
        },
        {
            "required": ["url"],
            "properties": {
                "url": { "type": "string", "minLength": 1, "pattern": r"\S" }
            },
            "not": { "required": ["command"] }
        }
    ])
}

fn deserialize_some<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// 进程型或 HTTP 型能力入口声明（同 `command` 共享同一子进程；`command` 与 `url` 必须且只能声明其一）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceEndpoint {
    /// 标准输入输出传输：启动命令与参数（缺省为 `None`，显式 `command: null` 直接反序列化报错以与 Schema 对齐）。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub command: Option<Vec<String>>,
    /// HTTP 远程传输地址（与 `command` 互斥二选一；显式 `url: null` 直接反序列化报错以与 Schema 对齐）。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub url: Option<String>,
    /// HTTP 传输认证令牌环境变量名（只写变量名，不写密钥本身）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_env: Option<String>,
}

impl JsonSchema for ServiceEndpoint {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("ServiceEndpoint")
    }

    fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
        let cmd = command_array_schema();
        let one_of = exclusive_transport_one_of();
        json_schema!({
            "type": "object",
            "description": "进程型或 HTTP 型能力入口声明（command 与 url 互斥，必须且只能声明其一）。",
            "properties": {
                "command": cmd,
                "url": { "type": "string", "minLength": 1, "pattern": r"\S" },
                "token_env": {
                    "type": ["string", "null"],
                    "pattern": r"^[A-Z_][A-Z0-9_]*$"
                }
            },
            "oneOf": one_of
        })
    }
}

/// `[provides.hooks]` 钩子能力声明（`command` 与 `url` 互斥二选一）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookEndpoint {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub command: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_env: Option<String>,
    #[serde(default)]
    pub events: Vec<HookEvent>,
    /// 多个钩子的执行优先级，默认 100，小的先跑。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32>,
}

impl JsonSchema for HookEndpoint {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("HookEndpoint")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let event_schema = generator.subschema_for::<HookEvent>();
        let cmd = command_array_schema();
        let one_of = exclusive_transport_one_of();
        json_schema!({
            "type": "object",
            "description": "`[provides.hooks]` 钩子能力声明（command 与 url 互斥，必须且只能声明其一）。",
            "properties": {
                "command": cmd,
                "url": { "type": "string", "minLength": 1, "pattern": r"\S" },
                "token_env": {
                    "type": ["string", "null"],
                    "pattern": r"^[A-Z_][A-Z0-9_]*$"
                },
                "events": {
                    "type": "array",
                    "items": event_schema,
                    "default": []
                },
                "priority": {
                    "description": "多个钩子的执行优先级，默认 100，小的先跑。",
                    "type": ["integer", "null"],
                    "format": "int32"
                }
            },
            "oneOf": one_of
        })
    }
}

/// `[provides.harness]` 外部 Agent CLI（ACP）声明（`command` 与 `url` 互斥二选一）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessEndpoint {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub command: Option<Vec<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_env: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
}

impl JsonSchema for HarnessEndpoint {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("HarnessEndpoint")
    }

    fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
        let cmd = command_array_schema();
        let one_of = exclusive_transport_one_of();
        json_schema!({
            "type": "object",
            "description": "`[provides.harness]` 外部 Agent CLI（ACP）声明（command 与 url 互斥，必须且只能声明其一）。",
            "properties": {
                "command": cmd,
                "url": { "type": "string", "minLength": 1, "pattern": r"\S" },
                "token_env": {
                    "type": ["string", "null"],
                    "pattern": r"^[A-Z_][A-Z0-9_]*$"
                },
                "protocol": { "type": ["string", "null"] }
            },
            "oneOf": one_of
        })
    }
}

/// `[provides]` 插件提供的全部能力声明（未识别的未来能力键按 §8.1 保留忽略）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PluginProvides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<ServiceEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hooks: Option<HookEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observer: Option<ServiceEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<ServiceEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ServiceEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<ServiceEndpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessEndpoint>,
    /// 纯数据技能目录（相对插件根目录）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<String>,
    /// 纯数据提示词目录（相对插件根目录）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompts: Option<String>,
    /// 纯数据策略条目文件（相对插件根目录）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategies: Option<String>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

/// 网络访问权限：`false`（禁用）、`true`（不限）或允许访问的域名列表。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum NetworkPermission {
    Flag(bool),
    Domains(Vec<String>),
}

impl Default for NetworkPermission {
    fn default() -> Self {
        Self::Flag(false)
    }
}

/// 轨迹读取权限声明。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TracePermission {
    #[serde(default)]
    pub read: bool,
}

/// 产物读取权限声明：没有时只能读自己存进去的产物。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ArtifactPermission {
    #[serde(default)]
    pub read: bool,
}

/// `[permissions]` 插件权限声明（02 第 6 节）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginPermissions {
    /// `workdir` | `task` | `data` | 绝对路径。
    #[serde(default)]
    pub read: Vec<String>,
    #[serde(default)]
    pub write: Vec<String>,
    #[serde(default)]
    pub exec: bool,
    #[serde(default)]
    pub network: NetworkPermission,
    /// 允许注入的环境变量名列表（严禁写密钥值本身）。
    #[serde(default)]
    pub secrets: Vec<String>,
    #[serde(default)]
    pub trace: TracePermission,
    #[serde(default)]
    pub artifact: ArtifactPermission,
}

/// `[limits]` 插件资源限制。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PluginLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1))]
    pub memory_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1))]
    pub timeout_secs: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1))]
    pub max_processes: Option<u32>,
}

/// `[config.<key>]` 配置项字段类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigFieldType {
    String,
    Integer,
    Number,
    Boolean,
    Array,
    Object,
    #[serde(other)]
    Other,
}

impl_extensible_enum_schema!(
    ConfigFieldType,
    "ConfigFieldType",
    "`[config.<key>]` 配置项字段类型（02 第 6 节）。",
    ["string", "integer", "number", "boolean", "array", "object"]
);

/// `[config.<key>]` 在插件页渲染的单个配置项定义。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ConfigFieldSpec {
    #[serde(rename = "type")]
    pub field_type: ConfigFieldType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub required: bool,
}

/// 完整的 `myriad-plugin.toml` 插件清单（02 第 6 节）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PluginManifest {
    pub plugin: PluginMeta,
    pub requires: PluginRequires,
    #[serde(default)]
    pub provides: PluginProvides,
    #[serde(default)]
    pub permissions: PluginPermissions,
    #[serde(default)]
    pub limits: PluginLimits,
    #[serde(default)]
    pub config: BTreeMap<String, ConfigFieldSpec>,
}

impl PluginManifest {
    /// 静态校验清单字段是否符合 02 第 6 节规范（名称正则、完整 SemVer 2.0.0、协议要求、环境变量名与资源限制）。
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        if !is_valid_plugin_name(&self.plugin.name) {
            errors.push(format!(
                "plugin.name「{}」不符合 ^[a-z][a-z0-9-]{{1,40}}$",
                self.plugin.name
            ));
        }
        if !is_valid_semver(&self.plugin.version) {
            errors.push(format!(
                "plugin.version「{}」不是合法的 SemVer 2.0.0 版本号",
                self.plugin.version
            ));
        }
        if parse_protocol_req(&self.requires.protocol).is_none() {
            errors.push(format!(
                "requires.protocol「{}」格式不合法（示例：^1.0、>=1.0、1.0）",
                self.requires.protocol
            ));
        }
        for (label, rel) in [
            ("provides.skills", self.provides.skills.as_deref()),
            ("provides.prompts", self.provides.prompts.as_deref()),
            ("provides.strategies", self.provides.strategies.as_deref()),
        ] {
            if let Some(p) = rel {
                if !is_safe_plugin_rel_path(p) {
                    errors.push(format!(
                        "{label}「{p}」必须是插件目录内的相对路径，不能越界"
                    ));
                }
            }
        }
        for secret in &self.permissions.secrets {
            if !is_valid_env_var_name(secret) {
                errors.push(format!(
                    "permissions.secrets「{secret}」必须是环境变量名（^[A-Z_][A-Z0-9_]*$），不能直接写密钥值"
                ));
            }
        }
        if self.limits.memory_mb == Some(0) {
            errors.push("limits.memory_mb 必须大于 0".into());
        }
        if self.limits.timeout_secs == Some(0) {
            errors.push("limits.timeout_secs 必须大于 0".into());
        }
        if self.limits.max_processes == Some(0) {
            errors.push("limits.max_processes 必须大于 0".into());
        }
        for (label, ep) in [
            ("provides.tools", self.provides.tools.as_ref()),
            ("provides.observer", self.provides.observer.as_ref()),
            ("provides.channel", self.provides.channel.as_ref()),
            ("provides.model", self.provides.model.as_ref()),
            ("provides.memory", self.provides.memory.as_ref()),
        ] {
            if let Some(ep) = ep {
                validate_endpoint(
                    label,
                    ep.command.as_deref(),
                    ep.url.as_deref(),
                    ep.token_env.as_deref(),
                    &mut errors,
                );
            }
        }
        if let Some(ep) = &self.provides.hooks {
            validate_endpoint(
                "provides.hooks",
                ep.command.as_deref(),
                ep.url.as_deref(),
                ep.token_env.as_deref(),
                &mut errors,
            );
        }
        if let Some(ep) = &self.provides.harness {
            validate_endpoint(
                "provides.harness",
                ep.command.as_deref(),
                ep.url.as_deref(),
                ep.token_env.as_deref(),
                &mut errors,
            );
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

fn validate_endpoint(
    label: &str,
    command: Option<&[String]>,
    url: Option<&str>,
    token_env: Option<&str>,
    errors: &mut Vec<String>,
) {
    match (command, url) {
        (None, None) => errors.push(format!("{label} 必须声明 command 或 url 之一")),
        (Some(_), Some(_)) => errors.push(format!("{label} 不能同时声明 command 和 url")),
        (Some(cmd), None) => {
            if cmd.is_empty() || cmd[0].trim().is_empty() {
                errors.push(format!(
                    "{label}.command 不能为空且首项可执行程序名必须非空"
                ));
            }
        }
        (None, Some(u)) => {
            if u.trim().is_empty() {
                errors.push(format!("{label}.url 不能为空"));
            }
        }
    }
    if let Some(env_name) = token_env {
        if !is_valid_env_var_name(env_name) {
            errors.push(format!("{label}.token_env「{env_name}」必须是环境变量名"));
        }
    }
}

pub fn is_valid_plugin_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.len() < 2 || bytes.len() > 41 {
        return false;
    }
    bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// 完整校验 SemVer 2.0.0 版本字符串（核心三段无前导零 + 可选 `-prerelease` + 可选 `+build`）。
pub fn is_valid_semver(ver: &str) -> bool {
    // 1. 分离可选 +build metadata
    let (before_build, build) = match ver.split_once('+') {
        Some((head, b)) => (head, Some(b)),
        None => (ver, None),
    };
    if let Some(b) = build {
        if b.is_empty() {
            return false;
        }
        for ident in b.split('.') {
            if ident.is_empty()
                || !ident
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            {
                return false;
            }
        }
    }

    // 2. 分离可选 -prerelease
    let (core, pre) = match before_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (before_build, None),
    };
    if let Some(p) = pre {
        if p.is_empty() {
            return false;
        }
        for ident in p.split('.') {
            if ident.is_empty()
                || !ident
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            {
                return false;
            }
            // 纯数字预发布标识符禁止前导零（SemVer 2.0.0 第 9 条）
            if ident.bytes().all(|c| c.is_ascii_digit())
                && ident.len() > 1
                && ident.starts_with('0')
            {
                return false;
            }
        }
    }

    // 3. 校验 MAJOR.MINOR.PATCH
    let mut parts = core.split('.');
    let Some(major) = parts.next() else {
        return false;
    };
    let Some(minor) = parts.next() else {
        return false;
    };
    let Some(patch) = parts.next() else {
        return false;
    };
    let valid_num = |p: &str| {
        !p.is_empty()
            && p.bytes().all(|b| b.is_ascii_digit())
            && (p.len() == 1 || !p.starts_with('0'))
    };
    parts.next().is_none() && valid_num(major) && valid_num(minor) && valid_num(patch)
}

/// 解析协议版本要求（如 `^1.0`、`~1.0`、`>=1.0`、`=1.0`、`1.0`，禁止前后或中间空白），返回 `(操作符, major, minor)`。
pub fn parse_protocol_req(req: &str) -> Option<(&str, u32, u32)> {
    let (op, rest) = if let Some(r) = req.strip_prefix(">=") {
        (">=", r)
    } else if let Some(r) = req.strip_prefix('^') {
        ("^", r)
    } else if let Some(r) = req.strip_prefix('~') {
        ("~", r)
    } else if let Some(r) = req.strip_prefix('=') {
        ("=", r)
    } else {
        ("", req)
    };
    let (maj_s, min_s) = rest.split_once('.')?;
    let valid_num = |p: &str| {
        !p.is_empty()
            && p.bytes().all(|b| b.is_ascii_digit())
            && (p.len() == 1 || !p.starts_with('0'))
    };
    if !valid_num(maj_s) || !valid_num(min_s) {
        return None;
    }
    let maj = maj_s.parse::<u32>().ok()?;
    let min = min_s.parse::<u32>().ok()?;
    Some((op, maj, min))
}

/// 判断宿主协议版本 `(host_major, host_minor)` 是否满足清单里的 `requires.protocol`。
pub fn protocol_req_matches(req: &str, host_major: u32, host_minor: u32) -> bool {
    let Some((op, req_major, req_minor)) = parse_protocol_req(req) else {
        return false;
    };
    match op {
        "^" | "~" | "" => host_major == req_major && host_minor >= req_minor,
        "=" => host_major == req_major && host_minor == req_minor,
        ">=" => (host_major, host_minor) >= (req_major, req_minor),
        _ => false,
    }
}

pub fn is_safe_plugin_rel_path(path: &str) -> bool {
    if path.trim().is_empty()
        || path.contains('\0')
        || path.contains(':')
        || path.starts_with('/')
        || path.starts_with('\\')
    {
        return false;
    }
    if path.split(['/', '\\']).any(|seg| seg == "..") {
        return false;
    }
    use std::path::{Component, Path};
    let mut has_normal = false;
    for comp in Path::new(path).components() {
        match comp {
            Component::Normal(_) => has_normal = true,
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
        }
    }
    has_normal
}

pub fn is_valid_env_var_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && (bytes[0].is_ascii_uppercase() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
}
