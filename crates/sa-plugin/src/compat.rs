//! 插件协议 v1.0 兼容检查引擎（02 插件协议 第 8.3、10 节）：
//!
//! 供 `sa plugin test <目录>` 与仓库内化石兼容测试 `fossil_compat` 共用，
//! 内嵌全部 `protocol/plugin/v1/*.schema.json` Draft 2020-12 Schema，确保独立 `sa` 可执行文件
//! 在任意工作目录下都能按与 CI 相同的标准严格检验插件。

use crate::admin::{manifest_config_schema, validate_config_values};
use crate::host::{HostConfig, PluginHost, PluginState};
use crate::manifest::{hash_directory, load_lock, load_manifest, save_lock, MANIFEST_FILENAME};
use crate::supervisor::{FaultPolicy, DEFAULT_MAX_OUTPUT_BYTES};
use crate::undo::DataAssetKind;
use crate::{PluginError, Result};
use sa_protocol::plugin::{
    error_code, methods, HookEvent, HookRunParams, ObjectiveSummary, ObjectiveTests,
    ObserverJudgeParams, ObserverVerdict,
};
use sa_protocol::McpState;
use sa_tools::{Fence, ToolCtx};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const EMBEDDED_SCHEMAS: &[(&str, &str)] = &[
    (
        "common.schema.json",
        include_str!("../../../protocol/plugin/v1/common.schema.json"),
    ),
    (
        "lifecycle.schema.json",
        include_str!("../../../protocol/plugin/v1/lifecycle.schema.json"),
    ),
    (
        "hook.schema.json",
        include_str!("../../../protocol/plugin/v1/hook.schema.json"),
    ),
    (
        "observer.schema.json",
        include_str!("../../../protocol/plugin/v1/observer.schema.json"),
    ),
    (
        "channel.schema.json",
        include_str!("../../../protocol/plugin/v1/channel.schema.json"),
    ),
    (
        "model.schema.json",
        include_str!("../../../protocol/plugin/v1/model.schema.json"),
    ),
    (
        "memory.schema.json",
        include_str!("../../../protocol/plugin/v1/memory.schema.json"),
    ),
    (
        "card.schema.json",
        include_str!("../../../protocol/plugin/v1/card.schema.json"),
    ),
    (
        "host.schema.json",
        include_str!("../../../protocol/plugin/v1/host.schema.json"),
    ),
    (
        "manifest.schema.json",
        include_str!("../../../protocol/plugin/v1/manifest.schema.json"),
    ),
    (
        "plugins-lock.schema.json",
        include_str!("../../../protocol/plugin/v1/plugins-lock.schema.json"),
    ),
    (
        "index.schema.json",
        include_str!("../../../protocol/plugin/v1/index.schema.json"),
    ),
];

/// 从内嵌 `protocol/plugin/v1/<filename>` 编译 Draft 2020-12 JSON Schema 校验器。
pub fn schema_validator(filename: &str, def_name: Option<&str>) -> Result<jsonschema::Validator> {
    let (_, raw) = EMBEDDED_SCHEMAS
        .iter()
        .find(|(name, _)| *name == filename)
        .ok_or_else(|| PluginError::InvalidManifest(format!("未知协议 Schema：{filename}")))?;
    let mut doc: Value = serde_json::from_str(raw)
        .map_err(|e| PluginError::InvalidManifest(format!("解析 Schema {filename} 失败：{e}")))?;
    if let Some(def) = def_name {
        let defs = doc.get("$defs").cloned().unwrap_or_else(|| json!({}));
        doc = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$defs": defs,
            "$ref": format!("#/$defs/{def}")
        });
    }
    jsonschema::draft202012::new(&doc).map_err(|e| {
        PluginError::InvalidManifest(format!("编译 Schema {filename} ({def_name:?}) 失败：{e}"))
    })
}

/// 用 Draft 2020-12 校验器验证单个 JSON 载荷。
pub fn validate_schema_value(
    validator: &jsonschema::Validator,
    value: &Value,
    context: &str,
) -> Result<()> {
    let errors: Vec<String> = validator
        .iter_errors(value)
        .map(|e| format!("{}: {e}", e.instance_path))
        .collect();
    if !errors.is_empty() {
        return Err(PluginError::InvalidManifest(format!(
            "{context} 未通过 JSON Schema 校验：\n{}\n实际载荷：{value}",
            errors.join("\n")
        )));
    }
    Ok(())
}

/// 兼容测试使用的标准宿主配置。
pub fn default_compat_host_config() -> HostConfig {
    let fault_policy = FaultPolicy {
        default_call_timeout: Duration::from_secs(10),
        max_call_timeout: Duration::from_secs(30),
        initial_backoff: Duration::from_millis(150),
        max_backoff: Duration::from_millis(600),
        circuit_threshold: 5,
        circuit_window: Duration::from_secs(60),
        resource_poll_interval: Duration::from_secs(5),
        max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        max_consecutive_protocol_errors: 3,
        auto_restart: true,
    };
    HostConfig {
        handshake_timeout: Duration::from_secs(15),
        heartbeat_interval: Duration::from_secs(30),
        heartbeat_timeout: Duration::from_secs(5),
        default_call_timeout: fault_policy.default_call_timeout,
        fault_policy,
        ..HostConfig::default()
    }
}

/// 单项兼容检查结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompatCheckItem {
    pub id: String,
    pub label: String,
    pub passed: bool,
    pub detail: String,
}

/// 对整个插件目录运行兼容测试的报告。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompatReport {
    pub plugin_name: String,
    pub version: String,
    pub capabilities: Vec<String>,
    pub checks: Vec<CompatCheckItem>,
}

impl CompatReport {
    pub fn all_passed(&self) -> bool {
        !self.checks.is_empty() && self.checks.iter().all(|c| c.passed)
    }

    fn record(&mut self, id: &str, label: &str, result: std::result::Result<String, String>) {
        match result {
            Ok(detail) => self.checks.push(CompatCheckItem {
                id: id.into(),
                label: label.into(),
                passed: true,
                detail,
            }),
            Err(detail) => self.checks.push(CompatCheckItem {
                id: id.into(),
                label: label.into(),
                passed: false,
                detail,
            }),
        }
    }
}

/// 对任意插件目录执行与 CI 对齐的 v1.0 协议兼容测试（不修改源目录）。
pub async fn test_plugin_directory(plugin_dir: &Path) -> Result<CompatReport> {
    if !plugin_dir.is_dir() {
        return Err(PluginError::InvalidManifest(format!(
            "插件目录不存在：{}",
            plugin_dir.display()
        )));
    }
    let manifest_path = plugin_dir.join(MANIFEST_FILENAME);
    let raw_manifest = std::fs::read_to_string(&manifest_path).map_err(|e| {
        PluginError::InvalidManifest(format!("读取 {} 失败：{e}", manifest_path.display()))
    })?;
    let toml_val: toml::Value = toml::from_str(&raw_manifest).map_err(|e| {
        PluginError::InvalidManifest(format!("解析 {} TOML 失败：{e}", manifest_path.display()))
    })?;
    let json_manifest = serde_json::to_value(&toml_val)
        .map_err(|e| PluginError::InvalidManifest(format!("序列化清单 JSON 失败：{e}")))?;
    let manifest_validator = schema_validator("manifest.schema.json", None)?;
    validate_schema_value(&manifest_validator, &json_manifest, MANIFEST_FILENAME)?;

    let manifest = load_manifest(plugin_dir)?;
    let hash_before = hash_directory(plugin_dir)?;
    let name = manifest.plugin.name.clone();
    let version = manifest.plugin.version.clone();

    let mut report = CompatReport {
        plugin_name: name.clone(),
        version: version.clone(),
        capabilities: Vec::new(),
        checks: vec![CompatCheckItem {
            id: "manifest-schema".into(),
            label: "清单校验（manifest.schema.json）".into(),
            passed: true,
            detail: format!("{name}@{version} 清单结构与语义校验通过"),
        }],
    };

    let tmp = tempfile::tempdir()?;
    let plugins_dir = tmp.path().join("plugins");
    let workdir = tmp.path().join("work");
    std::fs::create_dir_all(&workdir)?;

    let host = PluginHost::new(&plugins_dir, default_compat_host_config());

    // 安装并注入 `[config]` 默认值，确保插件通过 host/config/get 与 initialize 收到完整默认配置。
    if let Err(err) = host.install_dir(plugin_dir).await {
        report.record(
            "install-and-handshake",
            "安装、握手与心跳",
            Err(err.to_string()),
        );
        host.shutdown_all().await;
        return Ok(report);
    }

    let config_fields = manifest_config_schema(&manifest);
    let mut default_cfg = BTreeMap::new();
    for field in &config_fields {
        if let Some(def) = &field.default_value {
            default_cfg.insert(field.key.clone(), def.clone());
        }
    }
    if !default_cfg.is_empty() {
        validate_config_values(&manifest, &default_cfg)?;
        let mut lock = load_lock(&plugins_dir)?;
        if let Some(entry) = lock.plugin.iter_mut().find(|p| p.name == name) {
            entry.config = default_cfg;
        }
        save_lock(&plugins_dir, &lock)?;
    }

    let enable_res = host.enable(&name, Some(&version)).await;
    let status = match enable_res {
        Ok(st) if st.state == PluginState::Running => st,
        Ok(st) => {
            report.record(
                "install-and-handshake",
                "安装、握手与心跳",
                Err(format!("插件状态为 {:?}：{}", st.state, st.detail)),
            );
            host.shutdown_all().await;
            return Ok(report);
        }
        Err(err) => {
            report.record(
                "install-and-handshake",
                "安装、握手与心跳",
                Err(err.to_string()),
            );
            host.shutdown_all().await;
            return Ok(report);
        }
    };
    report.capabilities = status.capabilities.clone();

    let has_process_rpc = manifest.provides.hooks.is_some()
        || manifest.provides.observer.is_some()
        || manifest.provides.channel.is_some()
        || manifest.provides.model.is_some()
        || manifest.provides.memory.is_some();

    let handshake_res: std::result::Result<String, String> = async {
        for expected in expected_capabilities(&manifest) {
            if !status.capabilities.iter().any(|c| c == expected) {
                return Err(format!(
                    "声明了 {expected} 但握手/注册能力中缺失（实际：{:?}）",
                    status.capabilities
                ));
            }
        }
        if has_process_rpc {
            host.ping_plugin(&name, Duration::from_secs(5))
                .await
                .map_err(|e| format!("ping 失败：{e}"))?;
        }
        Ok(format!("能力：{:?}", status.capabilities))
    }
    .await;
    report.record("install-and-handshake", "安装、握手与心跳", handshake_res);

    let timeout = Duration::from_secs(10);

    if has_process_rpc {
        let cap_for_unknown = first_process_cap(&manifest).unwrap_or("hook");
        let unknown_res = match host
            .call_plugin(
                &name,
                cap_for_unknown,
                "__compat__/nonexistent_method",
                json!({}),
                timeout,
                CancellationToken::new(),
            )
            .await
        {
            Err(PluginError::Rpc {
                code: error_code::METHOD_NOT_FOUND,
                ..
            }) => Ok("未声明方法按协议返回 -32601".into()),
            other => Err(format!("未声明方法应返回 -32601，实际：{other:?}")),
        };
        report.record("unknown-method", "未声明方法返回 -32601", unknown_res);
    }

    if let Some(hook_ep) = &manifest.provides.hooks {
        let res = check_hook(&host, &name, hook_ep.events.first().copied(), timeout).await;
        report.record("capability-hook", "hook 能力调用与 Schema 校验", res);
    }
    if manifest.provides.observer.is_some() {
        let res = check_observer(&host, &name, timeout).await;
        report.record(
            "capability-observer",
            "observer 能力调用与 Schema 校验",
            res,
        );
    }
    if manifest.provides.channel.is_some() {
        let res = check_channel(&host, &name, timeout).await;
        report.record("capability-channel", "channel 能力调用与 Schema 校验", res);
    }
    if manifest.provides.model.is_some() {
        let res = check_model(&host, &name, timeout).await;
        report.record("capability-model", "model 能力调用与流式 Schema 校验", res);
    }
    if manifest.provides.memory.is_some() {
        let res = check_memory(&host, &name, timeout).await;
        report.record(
            "capability-memory",
            "memory 能力写入/检索/删除与 Schema 校验",
            res,
        );
    }
    if manifest.provides.tools.is_some() {
        let res = check_tools(&host, &name, &workdir).await;
        report.record("capability-tools", "tools（MCP）工具列表与调用检查", res);
    }
    if manifest.provides.skills.is_some()
        || manifest.provides.prompts.is_some()
        || manifest.provides.strategies.is_some()
    {
        let res = check_data_assets(&host, &name, &manifest);
        report.record("capability-data", "纯数据资产登记与技能加载", res);
    }

    let uninstall_res: std::result::Result<String, String> = async {
        host.disable(&name)
            .await
            .map_err(|e| format!("热停用失败：{e}"))?;
        if host.registry().has_any_for_plugin(&name) {
            return Err("热停用后注册表中仍存在插件残留项".into());
        }
        if !host.tools().is_empty()
            || !host.mcp_infos().is_empty()
            || !host.registry().hooks().is_empty()
            || !host.registry().observers().is_empty()
            || !host.registry().cards().is_empty()
            || !host.load_skills().skills.is_empty()
        {
            return Err("热停用后仍有工具、钩子、观察器、卡片或技能未注销".into());
        }
        host.remove(&name, true)
            .await
            .map_err(|e| format!("卸载失败：{e}"))?;
        host.shutdown_all().await;
        let hash_after =
            hash_directory(plugin_dir).map_err(|e| format!("重算目录哈希失败：{e}"))?;
        if hash_before != hash_after {
            return Err("兼容测试不得修改插件源目录文件".into());
        }
        Ok("工具、钩子、观察器、卡片与数据资产已清零，源目录零改动".into())
    }
    .await;
    report.record(
        "hot-uninstall",
        "热卸载资源清零与源目录只读保证",
        uninstall_res,
    );

    Ok(report)
}

fn expected_capabilities(manifest: &sa_protocol::plugin::PluginManifest) -> Vec<&'static str> {
    let mut caps = Vec::new();
    if manifest.provides.hooks.is_some() {
        caps.push("hook");
    }
    if manifest.provides.observer.is_some() {
        caps.push("observer");
    }
    if manifest.provides.channel.is_some() {
        caps.push("channel");
    }
    if manifest.provides.model.is_some() {
        caps.push("model");
    }
    if manifest.provides.memory.is_some() {
        caps.push("memory");
    }
    if manifest.provides.tools.is_some() {
        caps.push("tools");
    }
    if manifest.provides.skills.is_some() {
        caps.push("skills");
    }
    if manifest.provides.prompts.is_some() {
        caps.push("prompts");
    }
    if manifest.provides.strategies.is_some() {
        caps.push("strategies");
    }
    caps
}

fn first_process_cap(manifest: &sa_protocol::plugin::PluginManifest) -> Option<&'static str> {
    if manifest.provides.hooks.is_some() {
        Some("hook")
    } else if manifest.provides.observer.is_some() {
        Some("observer")
    } else if manifest.provides.channel.is_some() {
        Some("channel")
    } else if manifest.provides.model.is_some() {
        Some("model")
    } else if manifest.provides.memory.is_some() {
        Some("memory")
    } else {
        None
    }
}

async fn check_hook(
    host: &PluginHost,
    name: &str,
    declared_event: Option<HookEvent>,
    timeout: Duration,
) -> std::result::Result<String, String> {
    let v =
        schema_validator("hook.schema.json", Some("HookRunResult")).map_err(|e| e.to_string())?;
    let event = declared_event.unwrap_or(HookEvent::PreToolUse);
    let mut params = serde_json::to_value(&HookRunParams {
        event,
        room: Some("r_compat".into()),
        bot: Some("b_compat".into()),
        task: Some("t_compat".into()),
        node: Some("n_compat".into()),
        tool: Some("read".into()),
        input: Some(json!({ "decision": "allow", "_compat_check": true })),
        output: None,
    })
    .map_err(|e| e.to_string())?;
    params
        .as_object_mut()
        .unwrap()
        .insert("_compat_future_field".into(), json!({ "ok": true }));
    let raw = host
        .call_plugin(
            name,
            "hook",
            methods::HOOK_RUN,
            params,
            timeout,
            CancellationToken::new(),
        )
        .await
        .map_err(|e| format!("hook/run 调用失败：{e}"))?;
    validate_schema_value(&v, &raw, "hook/run").map_err(|e| e.to_string())?;
    let host_out = host
        .run_hooks(
            HookRunParams {
                event,
                room: Some("r_compat".into()),
                bot: None,
                task: None,
                node: None,
                tool: Some("read".into()),
                input: Some(json!({ "decision": "allow" })),
                output: None,
            },
            CancellationToken::new(),
        )
        .await
        .map_err(|e| format!("宿主 run_hooks 调度失败：{e}"))?;
    Ok(format!("decision={:?}", host_out.decision))
}

async fn check_observer(
    host: &PluginHost,
    name: &str,
    timeout: Duration,
) -> std::result::Result<String, String> {
    let v = schema_validator("observer.schema.json", Some("ObserverJudgeResult"))
        .map_err(|e| e.to_string())?;
    let pass_params = ObserverJudgeParams {
        node: "n_compat".into(),
        goal: "compat verification".into(),
        check: Some("sa plugin test".into()),
        objective: ObjectiveSummary {
            verdict: ObserverVerdict::Success,
            exit_code: Some(0),
            tests: Some(ObjectiveTests {
                passed: 1,
                failed: 0,
            }),
        },
        diff: None,
        trace: None,
    };
    let raw = host
        .call_plugin(
            name,
            "observer",
            methods::OBSERVER_JUDGE,
            serde_json::to_value(&pass_params).map_err(|e| e.to_string())?,
            timeout,
            CancellationToken::new(),
        )
        .await
        .map_err(|e| format!("observer/judge 调用失败：{e}"))?;
    validate_schema_value(&v, &raw, "observer/judge").map_err(|e| e.to_string())?;

    let fail_params = ObserverJudgeParams {
        node: "n_compat_fail".into(),
        goal: "verify objective failure cannot be overridden".into(),
        check: Some("sa plugin test".into()),
        objective: ObjectiveSummary {
            verdict: ObserverVerdict::Failure,
            exit_code: Some(1),
            tests: Some(ObjectiveTests {
                passed: 0,
                failed: 1,
            }),
        },
        diff: None,
        trace: None,
    };
    let judgements = host.judge(fail_params, CancellationToken::new()).await;
    if judgements.is_empty() {
        return Err("宿主 judge 未返回该观察器结论".into());
    }
    if judgements[0].1.verdict == ObserverVerdict::Success {
        return Err("客观检查为 failure 时返回了 success（违反 02 §4.2）".into());
    }
    Ok(format!("verdict={}", raw["verdict"]))
}

async fn check_channel(
    host: &PluginHost,
    name: &str,
    timeout: Duration,
) -> std::result::Result<String, String> {
    let v_status = schema_validator("channel.schema.json", Some("ChannelStatusResult"))
        .map_err(|e| e.to_string())?;
    let v_send = schema_validator("channel.schema.json", Some("ChannelSendResult"))
        .map_err(|e| e.to_string())?;
    let raw_status = host
        .call_plugin(
            name,
            "channel",
            methods::CHANNEL_STATUS,
            json!({}),
            timeout,
            CancellationToken::new(),
        )
        .await
        .map_err(|e| format!("channel/status 调用失败：{e}"))?;
    validate_schema_value(&v_status, &raw_status, "channel/status").map_err(|e| e.to_string())?;
    let raw_send = host
        .call_plugin(
            name,
            "channel",
            methods::CHANNEL_SEND,
            json!({
                "conversation": "compat-conv",
                "text": "hello from sa plugin test",
                "cards": []
            }),
            timeout,
            CancellationToken::new(),
        )
        .await
        .map_err(|e| format!("channel/send 调用失败：{e}"))?;
    validate_schema_value(&v_send, &raw_send, "channel/send").map_err(|e| e.to_string())?;
    Ok(format!(
        "state={}, message_id={}",
        raw_status["state"], raw_send["message_id"]
    ))
}

async fn check_model(
    host: &PluginHost,
    name: &str,
    timeout: Duration,
) -> std::result::Result<String, String> {
    let v_list = schema_validator("model.schema.json", Some("ModelListResult"))
        .map_err(|e| e.to_string())?;
    let v_progress = schema_validator("model.schema.json", Some("ModelProgressData"))
        .map_err(|e| e.to_string())?;
    let v_complete = schema_validator("model.schema.json", Some("ModelCompleteResult"))
        .map_err(|e| e.to_string())?;

    let raw_list = host
        .call_plugin(
            name,
            "model",
            methods::MODEL_LIST,
            json!({}),
            timeout,
            CancellationToken::new(),
        )
        .await
        .map_err(|e| format!("model/list 调用失败：{e}"))?;
    validate_schema_value(&v_list, &raw_list, "model/list").map_err(|e| e.to_string())?;
    let models = raw_list["models"]
        .as_array()
        .ok_or_else(|| "model/list 缺少 models 数组".to_string())?;
    if models.is_empty() {
        return Err("model/list 返回空模型列表，无法测试 model/complete".into());
    }
    let model_id = models[0]["id"]
        .as_str()
        .ok_or_else(|| "模型缺少 id".to_string())?;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let raw_complete = host
        .call_plugin_with_progress(
            name,
            "model",
            methods::MODEL_COMPLETE,
            json!({
                "model": model_id,
                "messages": [{ "role": "user", "content": "compat check ping" }],
                "tools": [],
                "max_tokens": 64,
                "thinking": false
            }),
            timeout,
            CancellationToken::new(),
            tx,
        )
        .await
        .map_err(|e| format!("model/complete 调用失败：{e}"))?;

    let mut progress_count = 0usize;
    while let Ok(frame) = rx.try_recv() {
        validate_schema_value(&v_progress, &frame, "model/complete $/progress")
            .map_err(|e| e.to_string())?;
        progress_count += 1;
    }
    validate_schema_value(&v_complete, &raw_complete, "model/complete")
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "model={model_id}, stop={}, progress_frames={progress_count}",
        raw_complete["stop"]
    ))
}

async fn check_memory(
    host: &PluginHost,
    name: &str,
    timeout: Duration,
) -> std::result::Result<String, String> {
    let v_query = schema_validator("memory.schema.json", Some("MemoryQueryResult"))
        .map_err(|e| e.to_string())?;
    let key = "compat-mem-probe";
    host.call_plugin(
        name,
        "memory",
        methods::MEMORY_PUT,
        json!({
            "kind": "knowledge",
            "id": key,
            "text": "Myriad compat check memory entry",
            "meta": { "source": "sa-plugin-test" }
        }),
        timeout,
        CancellationToken::new(),
    )
    .await
    .map_err(|e| format!("memory/put 调用失败：{e}"))?;

    let raw_query = host
        .call_plugin(
            name,
            "memory",
            methods::MEMORY_QUERY,
            json!({
                "text": "compat check memory",
                "kind": "knowledge",
                "k": 4,
                "filter": { "source": "sa-plugin-test" }
            }),
            timeout,
            CancellationToken::new(),
        )
        .await
        .map_err(|e| format!("memory/query 调用失败：{e}"))?;
    validate_schema_value(&v_query, &raw_query, "memory/query").map_err(|e| e.to_string())?;

    host.call_plugin(
        name,
        "memory",
        methods::MEMORY_DELETE,
        json!({ "id": key }),
        timeout,
        CancellationToken::new(),
    )
    .await
    .map_err(|e| format!("memory/delete 调用失败：{e}"))?;

    Ok(format!(
        "query_hits={}",
        raw_query["items"].as_array().map_or(0, Vec::len)
    ))
}

async fn check_tools(
    host: &PluginHost,
    name: &str,
    workdir: &Path,
) -> std::result::Result<String, String> {
    let ready = host
        .mcp_infos()
        .into_iter()
        .any(|info| info.name == name && info.state == McpState::Ready);
    if !ready {
        return Err("MCP 工具服务未达到 Ready 状态".into());
    }
    let prefix = format!("mcp__{name}__");
    let tools = host.tools();
    let plugin_tools: Vec<_> = tools
        .into_iter()
        .filter(|t| t.name().starts_with(&prefix))
        .collect();
    if plugin_tools.is_empty() {
        return Err("MCP tools/list 未返回任何工具".into());
    }
    let first = &plugin_tools[0];
    let sample_args = synthesize_sample_object(&first.input_schema());
    let fence = Fence::new(workdir, &[]).map_err(|e| e.to_string())?;
    let ctx = ToolCtx::new(fence);
    let out = first
        .call(sample_args, &ctx)
        .await
        .map_err(|e| format!("调用工具 {} 失败：{e}", first.name()))?;
    Ok(format!(
        "tools={}, first_call={} => {}",
        plugin_tools.len(),
        first.name(),
        out.chars().take(60).collect::<String>()
    ))
}

fn check_data_assets(
    host: &PluginHost,
    name: &str,
    manifest: &sa_protocol::plugin::PluginManifest,
) -> std::result::Result<String, String> {
    let assets = host.registry().data_assets();
    let mut kinds = Vec::new();
    if manifest.provides.skills.is_some() {
        if !assets
            .iter()
            .any(|a| a.plugin_name == name && a.kind == DataAssetKind::Skills)
        {
            return Err("skills 纯数据资产未登记".into());
        }
        let _ = host.load_skills();
        kinds.push("skills");
    }
    if manifest.provides.prompts.is_some() {
        if !assets
            .iter()
            .any(|a| a.plugin_name == name && a.kind == DataAssetKind::Prompts)
        {
            return Err("prompts 纯数据资产未登记".into());
        }
        kinds.push("prompts");
    }
    if manifest.provides.strategies.is_some() {
        if !assets
            .iter()
            .any(|a| a.plugin_name == name && a.kind == DataAssetKind::Strategies)
        {
            return Err("strategies 纯数据资产未登记".into());
        }
        kinds.push("strategies");
    }
    Ok(format!("已加载资产：{kinds:?}"))
}

fn synthesize_sample_object(schema: &Value) -> Value {
    let mut map = Map::new();
    let Some(props) = schema.get("properties").and_then(Value::as_object) else {
        return Value::Object(map);
    };
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    for (k, prop) in props {
        if !required.is_empty() && !required.contains(&k.as_str()) {
            continue;
        }
        map.insert(k.clone(), synthesize_sample_value(prop));
    }
    Value::Object(map)
}

fn synthesize_sample_value(schema: &Value) -> Value {
    if let Some(enum_vals) = schema.get("enum").and_then(Value::as_array) {
        if let Some(first) = enum_vals.first() {
            return first.clone();
        }
    }
    let ty = schema
        .get("type")
        .and_then(|t| {
            t.as_str()
                .or_else(|| t.as_array().and_then(|a| a.first()?.as_str()))
        })
        .unwrap_or("string");
    match ty {
        "string" => json!("compat-test"),
        "integer" | "number" => json!(1),
        "boolean" => json!(true),
        "array" => json!([]),
        "object" => synthesize_sample_object(schema),
        _ => json!("compat-test"),
    }
}
