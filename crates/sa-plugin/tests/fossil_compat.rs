//! P2-6 化石插件与协议兼容测试（docs/框架/02-插件协议.md 第 8.2、8.3 节 & 总纲第 5.7 节）：
//!
//! 自动扫描 `protocol/plugin/fossils/*/` 下的全部冻结化石插件，逐一验证五项必过验收条款：
//! 1. 清单通过 `protocol/plugin/v1/manifest.schema.json` 校验，握手成功且能力协商结果符合预期；
//! 2. 每个能力的每个方法调用一次，真实响应（含流式 `$/progress`）均严格通过 `protocol/plugin/v1/*.schema.json`
//!    Draft 2020-12 Schema 校验，且宿主回调（`card/show`/`card/update`/`host/notify`/`host/config/get`）
//!    与权限边界（`host/trace/query` `-32001`）、观察器不可推翻客观失败（§4.2）、MCP 工具和纯数据资产均正常；
//! 3. 故障注入（RPC 错误、超时与 `$/cancel`、超过 256 KiB 输出截断与超过 4 MiB 帧丢弃、进程崩溃自动重启恢复）
//!    均按总纲 §5.7 处理，核心进程不退出；
//! 4. 热停用/卸载后该化石插件注册的工具、钩子、观察器、界面卡片与纯数据技能资产全部清零，且运行期间永不污染化石源目录；
//! 5. 同时加载全部化石插件（不足两个版本时并行加载临时副本验证多插件并发隔离），单个崩溃或卸载互不影响。

use sa_plugin::{
    hash_directory, load_lock, load_manifest, save_lock, DataAssetKind, FaultPolicy, HostConfig,
    PluginError, PluginHost, PluginState, DEFAULT_MAX_OUTPUT_BYTES,
};
use sa_protocol::plugin::{
    error_code, methods, HookDecision, HookEvent, HookRunParams, ObjectiveSummary, ObjectiveTests,
    ObserverJudgeParams, ObserverVerdict,
};
use sa_protocol::McpState;
use sa_tools::{Fence, ToolCtx};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root should resolve")
}

fn schema_dir() -> PathBuf {
    workspace_root().join("protocol/plugin/v1")
}

fn fossils_root() -> PathBuf {
    workspace_root().join("protocol/plugin/fossils")
}

/// 扫描 `protocol/plugin/fossils/*/` 下的全部协议小版本化石目录（按目录名有序排列）。
fn discover_fossil_dirs() -> Vec<(String, PathBuf)> {
    let root = fossils_root();
    let entries = std::fs::read_dir(&root)
        .unwrap_or_else(|e| panic!("无法读取化石目录 {}：{e}", root.display()));
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_dir() && path.join("myriad-plugin.toml").is_file() {
            let label = entry.file_name().to_string_lossy().into_owned();
            found.push((label, path));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(
        !found.is_empty(),
        "protocol/plugin/fossils/ 下未找到任何化石插件（至少应包含 1.0/）"
    );
    assert!(
        found.iter().any(|(label, _)| label == "1.0"),
        "protocol/plugin/fossils/ 下缺少 1.0 化石插件"
    );
    found
}

/// 确认 Node.js 运行时可用：化石插件明确禁止静默跳过，缺失运行时直接失败告警。
fn assert_node_available() {
    let out = std::process::Command::new("node")
        .arg("--version")
        .output()
        .expect("运行化石插件兼容测试需要 PATH 中存在可用的 `node` 运行时");
    assert!(
        out.status.success(),
        "`node --version` 失败：{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// 从 `protocol/plugin/v1/<filename>` 构造 Draft 2020-12 JSON Schema 校验器。
fn validator_for(filename: &str, def_name: Option<&str>) -> jsonschema::Validator {
    let raw = std::fs::read_to_string(schema_dir().join(filename))
        .unwrap_or_else(|e| panic!("无法读取 Schema {filename}：{e}"));
    let mut doc: Value = serde_json::from_str(&raw).unwrap();
    if let Some(def) = def_name {
        let defs = doc.get("$defs").cloned().unwrap_or_else(|| json!({}));
        doc = json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "$defs": defs,
            "$ref": format!("#/$defs/{def}")
        });
    }
    jsonschema::draft202012::new(&doc)
        .unwrap_or_else(|e| panic!("编译 Schema {filename} ({def_name:?}) 失败：{e}"))
}

fn assert_matches_schema(validator: &jsonschema::Validator, value: &Value, context: &str) {
    let errors: Vec<String> = validator
        .iter_errors(value)
        .map(|e| format!("{}: {e}", e.instance_path))
        .collect();
    assert!(
        errors.is_empty(),
        "{context} 未通过 JSON Schema 校验：\n{}\n实际载荷：{value}",
        errors.join("\n")
    );
}

fn test_host_config() -> HostConfig {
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

/// 递归复制化石插件到临时目录并仅改写 `[plugin].name`，用于在当前仅有一个协议小版本时
/// 仍能完整验证多化石并发加载与故障隔离，且绝不触碰仓库内的受保护化石目录。
fn clone_fossil_as_peer(src: &Path, dst: &Path, peer_name: &str) {
    fn copy_recursive(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let src_path = entry.path();
            let dst_path = to.join(entry.file_name());
            if src_path.is_dir() {
                copy_recursive(&src_path, &dst_path);
            } else {
                std::fs::copy(&src_path, &dst_path).unwrap();
            }
        }
    }
    copy_recursive(src, dst);
    let manifest_path = dst.join("myriad-plugin.toml");
    let raw = std::fs::read_to_string(&manifest_path).unwrap();
    let mut doc: toml::Value = toml::from_str(&raw).unwrap();
    doc.as_table_mut()
        .unwrap()
        .get_mut("plugin")
        .unwrap()
        .as_table_mut()
        .unwrap()
        .insert("name".into(), toml::Value::String(peer_name.to_string()));
    std::fs::write(&manifest_path, toml::to_string_pretty(&doc).unwrap()).unwrap();
}

async fn wait_until_running(host: &PluginHost, name: &str, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        if host
            .status()
            .iter()
            .any(|s| s.name == name && s.state == PluginState::Running)
            && host.ping_plugin(name, Duration::from_secs(2)).await.is_ok()
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "等待插件「{name}」恢复至 Running 超时，当前状态：{:?}",
            host.status()
        );
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
}

#[test]
fn fossil_catalog_manifest_schema_is_valid() {
    assert_node_available();
    let manifest_validator = validator_for("manifest.schema.json", None);
    let mut seen_names = std::collections::BTreeSet::new();
    for (label, dir) in discover_fossil_dirs() {
        let raw = std::fs::read_to_string(dir.join("myriad-plugin.toml"))
            .unwrap_or_else(|e| panic!("化石 {label} 缺少 myriad-plugin.toml：{e}"));
        let toml_val: toml::Value =
            toml::from_str(&raw).unwrap_or_else(|e| panic!("化石 {label} 清单 TOML 非法：{e}"));
        let json_val = serde_json::to_value(&toml_val).unwrap();
        assert_matches_schema(
            &manifest_validator,
            &json_val,
            &format!("化石 {label} myriad-plugin.toml"),
        );

        let parsed = load_manifest(&dir)
            .unwrap_or_else(|e| panic!("化石 {label} 宿主 load_manifest 失败：{e}"));
        assert!(
            seen_names.insert(parsed.plugin.name.clone()),
            "化石 {label} 的插件名「{}」与其他化石冲突",
            parsed.plugin.name
        );
        assert!(
            parsed.provides.hooks.is_some()
                && parsed.provides.observer.is_some()
                && parsed.provides.channel.is_some()
                && parsed.provides.model.is_some()
                && parsed.provides.memory.is_some()
                && parsed.provides.tools.is_some()
                && parsed.provides.skills.is_some()
                && parsed.provides.prompts.is_some()
                && parsed.provides.strategies.is_some(),
            "化石 {label} 必须覆盖全部协议能力（02 §8.2）"
        );
    }
}

#[tokio::test]
async fn fossil_handshake_all_capabilities_schema_and_hot_uninstall() {
    assert_node_available();

    let v_hook_res = validator_for("hook.schema.json", Some("HookRunResult"));
    let v_obs_res = validator_for("observer.schema.json", Some("ObserverJudgeResult"));
    let v_chan_send_res = validator_for("channel.schema.json", Some("ChannelSendResult"));
    let v_chan_status_res = validator_for("channel.schema.json", Some("ChannelStatusResult"));
    let v_model_list_res = validator_for("model.schema.json", Some("ModelListResult"));
    let v_model_progress = validator_for("model.schema.json", Some("ModelProgressData"));
    let v_model_complete_res = validator_for("model.schema.json", Some("ModelCompleteResult"));
    let v_memory_query_res = validator_for("memory.schema.json", Some("MemoryQueryResult"));

    for (label, fossil_dir) in discover_fossil_dirs() {
        let hash_before = hash_directory(&fossil_dir).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");
        let workdir = tmp.path().join("work");
        std::fs::create_dir_all(&workdir).unwrap();

        let host = PluginHost::new(&plugins_dir, test_host_config());
        let manifest = host.install_dir(&fossil_dir).await.unwrap();
        let name = manifest.plugin.name.clone();
        let version = manifest.plugin.version.clone();

        // 在 plugins.lock 里注入插件配置，验证 `host/config/get` 回调拿到真实配置。
        let mut lock = load_lock(&plugins_dir).unwrap();
        let entry = lock
            .plugin
            .iter_mut()
            .find(|p| p.name == name)
            .expect("installed fossil must exist in plugins.lock");
        entry.config = BTreeMap::from([("greeting".into(), json!("compat-test-greeting"))]);
        save_lock(&plugins_dir, &lock).unwrap();

        // 1. 握手成功，能力协商结果符合预期（02 §8.3.1）
        let status = host.enable(&name, Some(&version)).await.unwrap();
        assert_eq!(
            status.state,
            PluginState::Running,
            "化石 {label} 应为 Running"
        );
        for expected_cap in [
            "hook",
            "observer",
            "channel",
            "model",
            "memory",
            "tools",
            "skills",
            "prompts",
            "strategies",
        ] {
            assert!(
                status.capabilities.iter().any(|c| c == expected_cap),
                "化石 {label} 缺少协商能力 {expected_cap}：{:?}",
                status.capabilities
            );
        }
        let negotiated = host
            .negotiated_capabilities(&name)
            .expect("negotiated capabilities should be recorded");
        let hook_cap = negotiated.hook.expect("hook capability negotiated");
        assert_eq!(
            hook_cap.events.len(),
            6,
            "化石 {label} 应协商全部 6 类钩子事件"
        );
        assert!(negotiated.observer.is_some());
        assert!(negotiated.channel.is_some());
        assert!(negotiated.model.is_some());
        assert!(negotiated.memory.is_some());

        host.ping_plugin(&name, Duration::from_secs(5))
            .await
            .unwrap_or_else(|e| panic!("化石 {label} ping 失败：{e}"));

        let timeout = Duration::from_secs(10);

        // 2a. hook/run：普通 annotate（同时带未来次版本未知字段验证 02 §8.1 前向兼容）、allow、block、宿主回调与 trace 越权拒绝
        let mut hook_params_val = serde_json::to_value(&HookRunParams {
            event: HookEvent::PreToolUse,
            room: Some("r_compat".into()),
            bot: Some("b_compat".into()),
            task: Some("t_compat".into()),
            node: None,
            tool: Some("shell".into()),
            input: Some(json!({ "command": "echo hi" })),
            output: None,
        })
        .unwrap();
        hook_params_val
            .as_object_mut()
            .unwrap()
            .insert("future_v1_9_hint".into(), json!({ "experimental": true }));
        let raw_hook = host
            .call_plugin(
                &name,
                "hook",
                methods::HOOK_RUN,
                hook_params_val,
                timeout,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_matches_schema(&v_hook_res, &raw_hook, &format!("化石 {label} hook/run"));

        let allow_out = host
            .run_hooks(
                HookRunParams {
                    event: HookEvent::PostToolUse,
                    room: Some("r_compat".into()),
                    bot: None,
                    task: None,
                    node: None,
                    tool: Some("read".into()),
                    input: Some(json!({ "decision": "allow" })),
                    output: Some(json!({ "ok": true })),
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(allow_out.decision, HookDecision::Allow);
        assert_matches_schema(
            &v_hook_res,
            &serde_json::to_value(&allow_out).unwrap(),
            &format!("化石 {label} hook/run(allow)"),
        );

        let block_out = host
            .run_hooks(
                HookRunParams {
                    event: HookEvent::PreToolUse,
                    room: Some("r_compat".into()),
                    bot: None,
                    task: None,
                    node: None,
                    tool: Some("shell".into()),
                    input: Some(json!({ "fossil_fault": "block" })),
                    output: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(block_out.decision, HookDecision::Block);
        assert!(block_out
            .message
            .as_deref()
            .is_some_and(|m| !m.trim().is_empty()));
        assert_matches_schema(
            &v_hook_res,
            &serde_json::to_value(&block_out).unwrap(),
            &format!("化石 {label} hook/run(block)"),
        );

        // 触发宿主回调：host/config/get + host/notify + card/show + card/update
        let cb_out = host
            .run_hooks(
                HookRunParams {
                    event: HookEvent::TurnEnd,
                    room: Some("r_compat".into()),
                    bot: None,
                    task: None,
                    node: None,
                    tool: None,
                    input: Some(json!({ "fossil_fault": "host_callbacks" })),
                    output: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(cb_out.decision, HookDecision::Annotate);
        let cb_payload: Value =
            serde_json::from_str(cb_out.message.as_deref().unwrap()).expect("callback JSON");
        assert_eq!(
            cb_payload["config"]["greeting"],
            json!("compat-test-greeting")
        );
        let card_id = cb_payload["card"].as_str().expect("card id");
        let cards = host.registry().cards();
        let card = cards
            .iter()
            .find(|c| c.id == card_id && c.plugin_name == name)
            .expect("fossil card must be registered");
        assert_eq!(
            card.data["items"][1]["value"],
            json!("updated"),
            "card/update 应生效"
        );
        assert!(
            host.notifications()
                .iter()
                .any(|(p, n)| p == &name && n.message.contains("callback notify")),
            "host/notify 应被宿主记录"
        );

        // 权限边界：清单声明 permissions.trace.read = false 时 host/trace/query 必须返回 -32001
        let trace_out = host
            .run_hooks(
                HookRunParams {
                    event: HookEvent::NodeEnd,
                    room: None,
                    bot: None,
                    task: None,
                    node: Some("n_1".into()),
                    tool: None,
                    input: Some(json!({ "fossil_fault": "trace_denied" })),
                    output: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(
            trace_out.message.as_deref(),
            Some(format!("trace_denied:{}", error_code::PERMISSION_DENIED).as_str())
        );

        // 2b. observer/judge：原始响应通过 Schema，且客观 failure 不允许被插件推翻为 success（02 §4.2）
        let obs_params = ObserverJudgeParams {
            node: "n_compat".into(),
            goal: "验证化石观察器".into(),
            check: Some("cargo test".into()),
            objective: ObjectiveSummary {
                verdict: ObserverVerdict::Success,
                exit_code: Some(0),
                tests: Some(ObjectiveTests {
                    passed: 12,
                    failed: 0,
                }),
            },
            diff: None,
            trace: None,
        };
        let raw_obs = host
            .call_plugin(
                &name,
                "observer",
                methods::OBSERVER_JUDGE,
                serde_json::to_value(&obs_params).unwrap(),
                timeout,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_matches_schema(
            &v_obs_res,
            &raw_obs,
            &format!("化石 {label} observer/judge"),
        );

        let judgements = host.judge(obs_params, CancellationToken::new()).await;
        assert_eq!(judgements.len(), 1);
        assert_eq!(judgements[0].0, name);
        assert_eq!(judgements[0].1.verdict, ObserverVerdict::Partial);
        assert_eq!(judgements[0].1.score, Some(0.85));

        let forced_override = host
            .judge(
                ObserverJudgeParams {
                    node: "n_force_override".into(),
                    goal: "验证客观失败不可推翻".into(),
                    check: Some("cargo test".into()),
                    objective: ObjectiveSummary {
                        verdict: ObserverVerdict::Failure,
                        exit_code: Some(1),
                        tests: Some(ObjectiveTests {
                            passed: 10,
                            failed: 2,
                        }),
                    },
                    diff: None,
                    trace: None,
                },
                CancellationToken::new(),
            )
            .await;
        assert_eq!(forced_override.len(), 1);
        assert_eq!(
            forced_override[0].1.verdict,
            ObserverVerdict::Failure,
            "02 §4.2：客观检查为 failure 时，插件返回 success 必须被宿主纠正为 failure"
        );

        // 2c. channel/status & channel/send（含触发 channel/receive 通知）
        let raw_chan_status = host
            .call_plugin(
                &name,
                "channel",
                methods::CHANNEL_STATUS,
                json!({}),
                timeout,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_matches_schema(
            &v_chan_status_res,
            &raw_chan_status,
            &format!("化石 {label} channel/status"),
        );
        assert_eq!(raw_chan_status["state"], json!("connected"));

        let raw_chan_send = host
            .call_plugin(
                &name,
                "channel",
                methods::CHANNEL_SEND,
                json!({
                    "conversation": "trigger:receive",
                    "text": "hello channel",
                    "cards": []
                }),
                timeout,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_matches_schema(
            &v_chan_send_res,
            &raw_chan_send,
            &format!("化石 {label} channel/send"),
        );
        assert!(raw_chan_send["message_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty()));

        // 2d. model/list & model/complete（含流式 $/progress 载荷 Schema 校验）
        let raw_model_list = host
            .call_plugin(
                &name,
                "model",
                methods::MODEL_LIST,
                json!({}),
                timeout,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_matches_schema(
            &v_model_list_res,
            &raw_model_list,
            &format!("化石 {label} model/list"),
        );
        let models = raw_model_list["models"].as_array().unwrap();
        assert!(!models.is_empty());
        let model_id = models[0]["id"].as_str().unwrap();

        let (progress_tx, mut progress_rx) = tokio::sync::mpsc::unbounded_channel();
        let raw_complete = host
            .call_plugin_with_progress(
                &name,
                "model",
                methods::MODEL_COMPLETE,
                json!({
                    "model": model_id,
                    "messages": [{ "role": "user", "content": "ping model" }],
                    "tools": [],
                    "max_tokens": 128,
                    "thinking": true
                }),
                timeout,
                CancellationToken::new(),
                progress_tx,
            )
            .await
            .unwrap();
        let mut progress_frames = Vec::new();
        while let Ok(frame) = progress_rx.try_recv() {
            progress_frames.push(frame);
        }
        assert!(
            progress_frames.len() >= 2,
            "化石 {label} model/complete 应发出流式 $/progress 片段，实际：{}",
            progress_frames.len()
        );
        for (idx, frame) in progress_frames.iter().enumerate() {
            assert_matches_schema(
                &v_model_progress,
                frame,
                &format!("化石 {label} model/complete $/progress[{idx}]"),
            );
        }
        assert_matches_schema(
            &v_model_complete_res,
            &raw_complete,
            &format!("化石 {label} model/complete"),
        );
        assert_eq!(raw_complete["stop"], json!("end_turn"));

        // 2e. memory/put、memory/query、memory/delete
        let _ = host
            .call_plugin(
                &name,
                "memory",
                methods::MEMORY_PUT,
                json!({
                    "kind": "knowledge",
                    "id": "mem-fossil-1",
                    "text": "Myriad plugin protocol v1.0 stays backwards compatible",
                    "meta": { "source": "compat-test" }
                }),
                timeout,
                CancellationToken::new(),
            )
            .await
            .unwrap();

        let raw_mem_query = host
            .call_plugin(
                &name,
                "memory",
                methods::MEMORY_QUERY,
                json!({
                    "text": "backwards compatible",
                    "kind": "knowledge",
                    "k": 4,
                    "filter": { "source": "compat-test" }
                }),
                timeout,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_matches_schema(
            &v_memory_query_res,
            &raw_mem_query,
            &format!("化石 {label} memory/query"),
        );
        let items = raw_mem_query["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["id"], json!("mem-fossil-1"));
        assert!(items[0]["score"].as_f64().unwrap() >= 0.9);

        let _ = host
            .call_plugin(
                &name,
                "memory",
                methods::MEMORY_DELETE,
                json!({ "id": "mem-fossil-1" }),
                timeout,
                CancellationToken::new(),
            )
            .await
            .unwrap();

        let raw_mem_after = host
            .call_plugin(
                &name,
                "memory",
                methods::MEMORY_QUERY,
                json!({ "text": "backwards compatible", "k": 4 }),
                timeout,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_matches_schema(
            &v_memory_query_res,
            &raw_mem_after,
            &format!("化石 {label} memory/query(after delete)"),
        );
        assert!(raw_mem_after["items"].as_array().unwrap().is_empty());

        // 2f. tools（标准 MCP 2025-06-18）
        let mcp_infos = host.mcp_infos();
        assert!(
            mcp_infos
                .iter()
                .any(|i| i.name == name && i.state == McpState::Ready),
            "化石 {label} MCP 服务应处于 Ready：{mcp_infos:?}"
        );
        let tools = host.tools();
        let echo_name = format!("mcp__{name}__fossil_echo");
        let add_name = format!("mcp__{name}__fossil_add");
        let echo_tool = tools
            .iter()
            .find(|t| t.name() == echo_name)
            .unwrap_or_else(|| panic!("缺少 MCP 工具 {echo_name}"));
        let add_tool = tools
            .iter()
            .find(|t| t.name() == add_name)
            .unwrap_or_else(|| panic!("缺少 MCP 工具 {add_name}"));
        let ctx = ToolCtx::new(Fence::new(&workdir, &[]).unwrap());
        assert_eq!(
            echo_tool
                .call(json!({ "text": "hello-fossil" }), &ctx)
                .await
                .unwrap(),
            "fossil-echo:hello-fossil"
        );
        assert_eq!(
            add_tool
                .call(json!({ "a": 19, "b": 23 }), &ctx)
                .await
                .unwrap(),
            "42"
        );

        // 2g. 纯数据资产（skills / prompts / strategies）
        let skills = host.load_skills();
        assert!(
            skills.skills.iter().any(|s| s.name == "fossil-guide"),
            "化石 {label} 的纯数据技能 fossil-guide 应已加载"
        );
        let assets = host.registry().data_assets();
        for kind in [
            DataAssetKind::Skills,
            DataAssetKind::Prompts,
            DataAssetKind::Strategies,
        ] {
            assert!(
                assets
                    .iter()
                    .any(|a| a.plugin_name == name && a.kind == kind),
                "化石 {label} 缺少纯数据资产登记：{kind:?}"
            );
        }

        // 2h. 未声明方法返回 -32601（02 §3.1）
        let unknown_err = host
            .call_plugin(
                &name,
                "hook",
                "fossil/nonexistent_method",
                json!({}),
                timeout,
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(
                unknown_err,
                PluginError::Rpc {
                    code: error_code::METHOD_NOT_FOUND,
                    ..
                }
            ),
            "未声明方法应返回 -32601，实际：{unknown_err:?}"
        );

        // 4. 热卸载后工具、钩子、观察器、卡片与纯数据资产全部消失（02 §8.3.4）
        assert!(host.registry().has_any_for_plugin(&name));
        host.disable(&name).await.unwrap();
        assert!(
            !host.registry().has_any_for_plugin(&name),
            "停用后注册表中仍有残留条目"
        );
        assert!(host.tools().is_empty());
        assert!(host.mcp_infos().is_empty());
        assert!(host.registry().hooks().is_empty());
        assert!(host.registry().observers().is_empty());
        assert!(host.registry().cards().is_empty());
        assert!(host.load_skills().skills.is_empty());

        host.remove(&name, true).await.unwrap();
        host.shutdown_all().await;

        // 化石源目录在全流程结束后字节级不可变
        let hash_after = hash_directory(&fossil_dir).unwrap();
        assert_eq!(
            hash_before,
            hash_after,
            "运行兼容测试绝不能修改受保护化石目录 {}",
            fossil_dir.display()
        );
    }
}

#[tokio::test]
async fn fossil_fault_isolation_error_timeout_oversized_and_crash() {
    assert_node_available();

    for (label, fossil_dir) in discover_fossil_dirs() {
        let tmp = tempfile::tempdir().unwrap();
        let host = PluginHost::new(tmp.path().join("plugins"), test_host_config());
        let manifest = host.install_dir(&fossil_dir).await.unwrap();
        let name = manifest.plugin.name.clone();
        let version = manifest.plugin.version.clone();
        host.enable(&name, Some(&version)).await.unwrap();

        // 3a. 插件返回 RPC 错误：直接调用透传错误码与 retry_after_ms；钩子调用按 allow 放行
        let rpc_err = host
            .call_plugin(
                &name,
                "channel",
                methods::CHANNEL_SEND,
                json!({ "conversation": "fault:error", "text": "boom", "cards": [] }),
                Duration::from_secs(5),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(
                rpc_err,
                PluginError::Rpc {
                    code: error_code::DEPENDENCY_UNAVAILABLE,
                    retry_after_ms: Some(100),
                    ..
                }
            ),
            "化石 {label} RPC 错误应按协议透传：{rpc_err:?}"
        );
        let hook_err_fallback = host
            .run_hooks(
                HookRunParams {
                    event: HookEvent::PreToolUse,
                    room: None,
                    bot: None,
                    task: None,
                    node: None,
                    tool: Some("shell".into()),
                    input: Some(json!({ "fossil_fault": "error" })),
                    output: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(
            hook_err_fallback.decision,
            HookDecision::Allow,
            "钩子 RPC 错误应 fail-open 放行"
        );

        // 3b. 插件超时：触发超时并发送 $/cancel，随后进程仍然健康可响应 ping
        let timeout_err = host
            .call_plugin(
                &name,
                "channel",
                methods::CHANNEL_SEND,
                json!({ "conversation": "fault:timeout", "text": "hang", "cards": [] }),
                Duration::from_millis(400),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(timeout_err, PluginError::Timeout(_)),
            "化石 {label} 应触发超时错误，实际：{timeout_err:?}"
        );
        host.ping_plugin(&name, Duration::from_secs(5))
            .await
            .unwrap_or_else(|e| panic!("化石 {label} 超时取消后应继续保持存活：{e}"));

        // 3c. 输出超大（>256 KiB 输出截断 & >4 MiB 单帧超限丢弃），核心均不受影响
        let oversized_hook = host
            .run_hooks(
                HookRunParams {
                    event: HookEvent::PostToolUse,
                    room: None,
                    bot: None,
                    task: None,
                    node: None,
                    tool: Some("shell".into()),
                    input: Some(json!({ "fossil_fault": "oversized" })),
                    output: None,
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(oversized_hook.decision, HookDecision::Annotate);
        let msg = oversized_hook.message.expect("truncated message");
        assert!(
            msg.len() < 320 * 1024 && msg.len() <= DEFAULT_MAX_OUTPUT_BYTES + 128,
            "超过 256 KiB 的钩子输出必须被截断到上限附近，实际 {} 字节",
            msg.len()
        );
        assert!(msg.contains("已截断"), "截断后的钩子输出应带有明确截断提示");

        let oversized_chan = host
            .call_plugin(
                &name,
                "channel",
                methods::CHANNEL_SEND,
                json!({ "conversation": "fault:oversized", "text": "big", "cards": [] }),
                Duration::from_secs(5),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let msg_id = oversized_chan["message_id"].as_str().unwrap();
        assert!(
            msg_id.len() < 320 * 1024 && msg_id.len() <= DEFAULT_MAX_OUTPUT_BYTES + 128,
            "超过 256 KiB 的 JSON 输出字段必须被截断到上限附近，实际 {} 字节",
            msg_id.len()
        );
        assert!(
            msg_id.contains("已截断"),
            "截断后的 JSON 输出字段应带有明确截断提示"
        );

        let frame_overflow_err = host
            .call_plugin(
                &name,
                "hook",
                methods::HOOK_RUN,
                serde_json::to_value(&HookRunParams {
                    event: HookEvent::PostToolUse,
                    room: None,
                    bot: None,
                    task: None,
                    node: None,
                    tool: None,
                    input: Some(json!({ "fossil_fault": "frame_oversized" })),
                    output: None,
                })
                .unwrap(),
                Duration::from_millis(2500),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(
                frame_overflow_err,
                PluginError::Timeout(_) | PluginError::MessageTooLarge(_)
            ),
            "超过 4 MiB 的单条消息应被传输层丢弃而非 OOM：{frame_overflow_err:?}"
        );
        assert!(
            host.logs(&name)
                .iter()
                .any(|line| line.contains("-32004") || line.contains("字节上限")),
            "传输层丢弃超过 4 MiB 的消息时应在插件日志中记录协议违规：{:?}",
            host.logs(&name)
        );
        host.ping_plugin(&name, Duration::from_secs(5))
            .await
            .unwrap_or_else(|e| panic!("单次超长帧丢弃后化石 {label} 应仍可 ping：{e}"));

        // 3d. 进程崩溃：调用返回 Process 错误，宿主不退出且监督器按退避策略自动拉起恢复
        let crash_err = host
            .call_plugin(
                &name,
                "channel",
                methods::CHANNEL_SEND,
                json!({ "conversation": "fault:crash", "text": "die", "cards": [] }),
                Duration::from_secs(5),
                CancellationToken::new(),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(crash_err, PluginError::Process(_)),
            "化石 {label} 进程崩溃应返回 Process 错误，实际：{crash_err:?}"
        );

        wait_until_running(&host, &name, Duration::from_secs(12)).await;
        let recovered = host
            .call_plugin(
                &name,
                "channel",
                methods::CHANNEL_STATUS,
                json!({}),
                Duration::from_secs(5),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(recovered["state"], json!("connected"));

        host.shutdown_all().await;
    }
}

#[tokio::test]
async fn fossil_all_loaded_simultaneously_without_interference() {
    assert_node_available();

    let tmp = tempfile::tempdir().unwrap();
    let host = PluginHost::new(tmp.path().join("plugins"), test_host_config());

    let mut loaded_names: Vec<String> = Vec::new();
    let fossils = discover_fossil_dirs();
    for (_label, dir) in &fossils {
        let m = host.install_dir(dir).await.unwrap();
        host.enable(&m.plugin.name, Some(&m.plugin.version))
            .await
            .unwrap();
        loaded_names.push(m.plugin.name);
    }

    // 当前仓库若只有 1 个协议小版本（1.0），在临时目录派生一个同名同结构的对等副本共同加载，
    // 确保「多化石同时运行互不影响」在每个 PR 里都得到真实并发隔离验证。
    if loaded_names.len() < 2 {
        let peer_dir = tmp.path().join("fossil-peer-src");
        let peer_name = "fossil-v1-0-peer";
        clone_fossil_as_peer(&fossils[0].1, &peer_dir, peer_name);
        let m = host.install_dir(&peer_dir).await.unwrap();
        host.enable(&m.plugin.name, Some(&m.plugin.version))
            .await
            .unwrap();
        loaded_names.push(m.plugin.name);
    }

    assert!(loaded_names.len() >= 2);
    let primary = loaded_names[0].clone();
    let peers = loaded_names[1..].to_vec();

    // 所有化石同时在线，工具、钩子、观察器各自登记且都能独立写入自己的 data_dir 记忆。
    for (idx, pname) in loaded_names.iter().enumerate() {
        host.ping_plugin(pname, Duration::from_secs(5))
            .await
            .unwrap_or_else(|e| panic!("并发加载下 {pname} ping 失败：{e}"));
        let _ = host
            .call_plugin(
                pname,
                "memory",
                methods::MEMORY_PUT,
                json!({
                    "kind": "knowledge",
                    "id": format!("shared-key-{idx}"),
                    "text": format!("isolated memory for {pname}"),
                    "meta": { "owner": pname }
                }),
                Duration::from_secs(5),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let _ = host
            .call_plugin(
                pname,
                "hook",
                methods::HOOK_RUN,
                serde_json::to_value(&HookRunParams {
                    event: HookEvent::TurnEnd,
                    room: Some(format!("r_{pname}")),
                    bot: None,
                    task: None,
                    node: None,
                    tool: None,
                    input: Some(json!({ "fossil_fault": "host_callbacks" })),
                    output: None,
                })
                .unwrap(),
                Duration::from_secs(5),
                CancellationToken::new(),
            )
            .await
            .unwrap();
    }
    assert!(
        host.tools().len() >= loaded_names.len() * 2,
        "全部并发化石的 MCP 工具应同时可见"
    );

    // 刻意弄崩第一个化石：其余对等化石全程保持 Running，记忆目录与服务互不干扰。
    let _ = host
        .call_plugin(
            &primary,
            "channel",
            methods::CHANNEL_SEND,
            json!({ "conversation": "fault:crash", "text": "crash primary", "cards": [] }),
            Duration::from_secs(5),
            CancellationToken::new(),
        )
        .await;

    for peer in &peers {
        let st = host
            .status()
            .into_iter()
            .find(|s| &s.name == peer)
            .expect("peer status");
        assert_eq!(
            st.state,
            PluginState::Running,
            "主化石崩溃不应影响对等化石 {peer}"
        );
        host.ping_plugin(peer, Duration::from_secs(5))
            .await
            .unwrap();
        let mem = host
            .call_plugin(
                peer,
                "memory",
                methods::MEMORY_QUERY,
                json!({ "text": peer, "k": 4 }),
                Duration::from_secs(5),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let items = mem["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["meta"]["owner"], json!(peer));
    }

    // 等待第一个化石自动恢复，随后单独热停用第一个化石：
    // 只有它的注册资源被撤销，对等化石的钩子、观察器、卡片与 MCP 工具完好无损。
    wait_until_running(&host, &primary, Duration::from_secs(12)).await;
    host.disable(&primary).await.unwrap();
    assert!(!host.registry().has_any_for_plugin(&primary));
    for peer in &peers {
        assert!(
            host.registry().has_any_for_plugin(peer),
            "停用 {primary} 不得误删对等化石 {peer} 的注册资源"
        );
        assert!(host
            .registry()
            .cards()
            .iter()
            .any(|c| &c.plugin_name == peer));
        let peer_echo = format!("mcp__{peer}__fossil_echo");
        assert!(
            host.tools().iter().any(|t| t.name() == peer_echo),
            "停用 {primary} 不得影响对等化石 {peer} 的 MCP 工具"
        );
    }

    host.shutdown_all().await;
}
