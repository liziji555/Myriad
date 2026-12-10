//! P2-2 宿主骨架端到端验收测试（02 插件协议 §3、§4、§6、§7、§11；07 路线图 P2-2）：
//!
//! 1. 最小合规插件完成安装、SHA-256 锁定、启用、握手、能力调用、宿主回调（卡片/通知/配置）与干净卸载（撤销表全清零）；
//! 2. 取消协议 `$/cancel` 正确中止慢请求且保持插件存活；
//! 3. 心跳连续失败标记 `Failed` 而不拖垮宿主；
//! 4. 协议主版本不兼容（`-32003`）自动回滚已注册资产并标记 `Incompatible`；
//! 5. 宿主服务权限闸门（`permissions.trace.read` 返回 `-32001`，未声明方法返回 `-32601`）；
//! 6. 宿主重启后通过 `load()` 从 `plugins.lock` 恢复已启用插件，并拦截目录篡改。

use sa_plugin::{load_lock, save_lock, HostConfig, PluginError, PluginHost, PluginState};
use sa_protocol::plugin::{
    error_code, methods, HookDecision, HookEvent, HookRunParams, LockedPlugin, ObjectiveSummary,
    ObserverJudgeParams, ObserverVerdict, PluginsLock,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

fn test_plugin_bin() -> String {
    env!("CARGO_BIN_EXE_sa-test-plugin").to_string()
}

fn write_plugin_source(dir: &Path, name: &str, version: &str, trace_read: bool, secrets: &[&str]) {
    std::fs::create_dir_all(dir.join("skills")).unwrap();
    std::fs::write(
        dir.join("skills/demo.md"),
        "# Demo Skill\nUsed to verify data asset registration & clean undo.\n",
    )
    .unwrap();

    let bin = test_plugin_bin();
    let bin_escaped = bin.replace('\\', "\\\\");
    let secrets_toml = secrets
        .iter()
        .map(|s| format!("\"{s}\""))
        .collect::<Vec<_>>()
        .join(", ");

    let manifest = format!(
        r#"[plugin]
name = "{name}"
version = "{version}"
description = "P2-2 end-to-end test plugin"

[requires]
protocol = "^1.0"

[provides]
skills = "./skills"

[provides.hooks]
command = ["{bin_escaped}"]
events = ["pre_tool_use", "post_tool_use", "task_end"]
priority = 50

[provides.observer]
command = ["{bin_escaped}"]

[permissions]
secrets = [{secrets_toml}]

[permissions.trace]
read = {trace_read}

[limits]
timeout_secs = 10
"#
    );
    std::fs::write(dir.join("myriad-plugin.toml"), manifest).unwrap();
}

fn fast_host_config() -> HostConfig {
    HostConfig {
        handshake_timeout: Duration::from_secs(5),
        heartbeat_interval: Duration::from_secs(60),
        heartbeat_timeout: Duration::from_secs(2),
        heartbeat_max_misses: 3,
        ..HostConfig::default()
    }
}

fn hook_params(event: HookEvent, room: &str, action: serde_json::Value) -> HookRunParams {
    HookRunParams {
        event,
        room: Some(room.into()),
        bot: None,
        task: None,
        node: None,
        tool: Some("shell".into()),
        input: Some(action),
        output: None,
    }
}

#[tokio::test]
async fn minimal_plugin_install_enable_callbacks_and_clean_uninstall() {
    let tmp = TempDir::new().unwrap();
    let src_dir = tmp.path().join("src-demo");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin_source(&src_dir, "demo-plugin", "0.1.0", false, &[]);

    let mut cfg = fast_host_config();
    cfg.extra_env
        .insert("SA_TEST_PLUGIN_EXTRA_CAP".into(), "1".into());
    cfg.extra_env
        .insert("SA_TEST_PLUGIN_FORCE_SUCCESS".into(), "1".into());
    let host = PluginHost::new(&plugins_dir, cfg);

    // 1. 安装并校验 plugins.lock + SHA-256
    let manifest = host.install_dir(&src_dir).await.unwrap();
    assert_eq!(manifest.plugin.name, "demo-plugin");
    let mut lock = load_lock(&plugins_dir).unwrap();
    assert_eq!(lock.plugin.len(), 1);
    assert_eq!(lock.plugin[0].sha256.len(), 64);
    assert!(!lock.plugin[0].enabled);

    // 写入插件配置项，供 host/config/get 回调验证
    lock.plugin[0]
        .config
        .insert("greeting".into(), json!("你好Myriad"));
    save_lock(&plugins_dir, &lock).unwrap();

    // 2. 启用并握手协商（未知能力 future_cap_v2 被宽容忽略）
    let st = host.enable("demo-plugin", None).await.unwrap();
    assert_eq!(st.state, PluginState::Running);
    assert!(st.capabilities.contains(&"hook".to_string()));
    assert!(st.capabilities.contains(&"observer".to_string()));
    assert!(st.capabilities.contains(&"skills".to_string()));
    assert!(host.registry().has_any_for_plugin("demo-plugin"));
    assert_eq!(host.registry().data_assets().len(), 1);
    assert_eq!(host.registry().observers().len(), 1);

    // 3. 心跳探测
    host.ping_plugin("demo-plugin", Duration::from_secs(2))
        .await
        .unwrap();

    // 4. 运行钩子：block、annotate、以及触发宿主回调（card/show + card/update + host/notify + host/config/get）
    let block_res = host
        .run_hooks(
            hook_params(
                HookEvent::PreToolUse,
                "room-1",
                json!({ "action": "block" }),
            ),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(block_res.decision, HookDecision::Block);
    assert_eq!(block_res.message.as_deref(), Some("blocked by test plugin"));

    let cb_res = host
        .run_hooks(
            hook_params(
                HookEvent::PostToolUse,
                "room-1",
                json!({ "action": "show_and_update_card" }),
            ),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(cb_res.decision, HookDecision::Annotate);
    let msg = cb_res.message.unwrap();
    assert!(
        msg.contains("greeting=你好Myriad"),
        "expected host/config/get value, got: {msg}"
    );
    let cards = host.registry().cards();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].data["updated"], json!(true));
    assert!(!host.notifications().is_empty());

    // 5. 观察器评审：即使插件返回 success，客观 verdict=failure 也必须被宿主夹回 failure（02 §4.2）
    let judgements = host
        .judge(
            ObserverJudgeParams {
                node: "node-1".into(),
                goal: "run tests".into(),
                check: Some("cargo test".into()),
                objective: ObjectiveSummary {
                    verdict: ObserverVerdict::Failure,
                    exit_code: Some(1),
                    tests: None,
                },
                diff: None,
                trace: None,
            },
            CancellationToken::new(),
        )
        .await;
    assert_eq!(judgements.len(), 1);
    assert_eq!(judgements[0].1.verdict, ObserverVerdict::Failure);

    // 6. 干净卸载（保留 data/）：撤销表必须倒序清零该插件的全部钩子、观察器、卡片与纯数据资产！
    host.remove("demo-plugin", false).await.unwrap();
    assert!(!host.registry().has_any_for_plugin("demo-plugin"));
    assert!(host
        .registry()
        .hooks_for_event(HookEvent::PreToolUse)
        .is_empty());
    assert!(host.registry().observers().is_empty());
    assert!(host.registry().cards().is_empty());
    assert!(host.registry().data_assets().is_empty());
    assert!(load_lock(&plugins_dir).unwrap().plugin.is_empty());
    assert!(plugins_dir.join("demo-plugin/data").is_dir());
    assert!(!plugins_dir.join("demo-plugin/0.1.0").exists());

    // 7. 再次安装后带 purge_data=true 卸载，连同 data/ 一并删除
    host.install_dir(&src_dir).await.unwrap();
    host.remove("demo-plugin", true).await.unwrap();
    assert!(!plugins_dir.join("demo-plugin").exists());
}

#[tokio::test]
async fn cancellation_sends_cancel_notification_and_keeps_plugin_alive() {
    let tmp = TempDir::new().unwrap();
    let src_dir = tmp.path().join("src-cancel");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin_source(&src_dir, "cancel-plugin", "0.1.0", false, &[]);

    let host = PluginHost::new(&plugins_dir, fast_host_config());
    host.install_dir(&src_dir).await.unwrap();
    host.enable("cancel-plugin", None).await.unwrap();

    let cancel = CancellationToken::new();
    let cancel_trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        cancel_trigger.cancel();
    });

    let err = host
        .run_hooks(
            hook_params(
                HookEvent::PreToolUse,
                "room-c",
                json!({ "action": "sleep", "delay_ms": 5000 }),
            ),
            cancel,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, PluginError::Cancelled(_)),
        "expected Cancelled, got {err:?}"
    );

    // 取消后插件进程仍健康可用
    let ok = host
        .run_hooks(
            hook_params(
                HookEvent::PreToolUse,
                "room-c",
                json!({ "action": "annotate" }),
            ),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(ok.decision, HookDecision::Annotate);

    host.shutdown_all().await;
}

#[tokio::test]
async fn heartbeat_misses_mark_plugin_failed_without_crashing_host() {
    let tmp = TempDir::new().unwrap();
    let src_dir = tmp.path().join("src-hb");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin_source(&src_dir, "hb-plugin", "0.1.0", false, &[]);

    let mut cfg = fast_host_config();
    cfg.heartbeat_interval = Duration::from_millis(40);
    cfg.heartbeat_timeout = Duration::from_millis(40);
    cfg.heartbeat_max_misses = 2;
    cfg.fault_policy.auto_restart = false;
    cfg.extra_env
        .insert("SA_TEST_PLUGIN_IGNORE_PING".into(), "1".into());

    let host = PluginHost::new(&plugins_dir, cfg);
    let mut rx = host.subscribe();

    host.install_dir(&src_dir).await.unwrap();
    host.enable("hb-plugin", None).await.unwrap();

    let failed = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(ev) = rx.recv().await {
                if ev.name == "hb-plugin" && ev.state == PluginState::Failed {
                    return ev;
                }
            }
        }
    })
    .await
    .expect("heartbeat failure should transition plugin to Failed");
    assert!(failed.detail.contains("心跳"));

    host.shutdown_all().await;
}

#[tokio::test]
async fn incompatible_protocol_version_rolls_back_and_marks_incompatible() {
    let tmp = TempDir::new().unwrap();
    let src_dir = tmp.path().join("src-v2");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin_source(&src_dir, "future-plugin", "0.1.0", false, &[]);

    let mut cfg = fast_host_config();
    cfg.extra_env
        .insert("SA_TEST_PLUGIN_PROTOCOL".into(), "2.0".into());

    let host = PluginHost::new(&plugins_dir, cfg);
    host.install_dir(&src_dir).await.unwrap();

    let err = host.enable("future-plugin", None).await.unwrap_err();
    assert!(
        matches!(err, PluginError::Incompatible(_)),
        "expected Incompatible, got {err:?}"
    );
    // 即便 skills 在握手前已登记，失败后撤销表也必须彻底回滚！
    assert!(!host.registry().has_any_for_plugin("future-plugin"));
    let st = host
        .status()
        .into_iter()
        .find(|s| s.name == "future-plugin")
        .unwrap();
    assert_eq!(st.state, PluginState::Incompatible);
}

#[tokio::test]
async fn host_services_enforce_trace_permission_and_unknown_method() {
    let tmp = TempDir::new().unwrap();
    let src_denied = tmp.path().join("src-denied");
    let src_allowed = tmp.path().join("src-allowed");
    let plugins_dir = tmp.path().join("plugins");

    write_plugin_source(&src_denied, "no-trace", "0.1.0", false, &[]);
    write_plugin_source(&src_allowed, "with-trace", "0.1.0", true, &[]);

    let host = PluginHost::new(&plugins_dir, fast_host_config());
    host.install_dir(&src_denied).await.unwrap();
    host.enable("no-trace", None).await.unwrap();

    // 未声明 permissions.trace.read：必须返回 -32001
    let denied_val = host
        .call_plugin(
            "no-trace",
            "hook",
            methods::HOOK_RUN,
            json!({
                "event": "pre_tool_use",
                "room": "r1",
                "input": { "action": "query_trace" }
            }),
            Duration::from_secs(3),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let denied_msg = denied_val["message"].as_str().unwrap();
    assert!(
        denied_msg.contains(&error_code::PERMISSION_DENIED.to_string()),
        "expected -32001, got: {denied_msg}"
    );

    // 未知宿主方法：必须返回 -32601
    let unknown_val = host
        .call_plugin(
            "no-trace",
            "hook",
            methods::HOOK_RUN,
            json!({
                "event": "pre_tool_use",
                "room": "r1",
                "input": { "action": "unknown_host_method" }
            }),
            Duration::from_secs(3),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let unknown_msg = unknown_val["message"].as_str().unwrap();
    assert!(
        unknown_msg.contains(&error_code::METHOD_NOT_FOUND.to_string()),
        "expected -32601, got: {unknown_msg}"
    );

    // 声明了 permissions.trace.read = true：允许查询轨迹
    host.install_dir(&src_allowed).await.unwrap();
    host.enable("with-trace", None).await.unwrap();
    let allowed_val = host
        .call_plugin(
            "with-trace",
            "hook",
            methods::HOOK_RUN,
            json!({
                "event": "pre_tool_use",
                "room": "r1",
                "input": { "action": "query_trace" }
            }),
            Duration::from_secs(3),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let allowed_msg = allowed_val["message"].as_str().unwrap();
    assert!(
        allowed_msg.contains("\"items\":[]"),
        "expected trace query items, got: {allowed_msg}"
    );

    // 主控接上轨迹来源后，查询走到那里，参数原样传过去
    host.set_trace_source(std::sync::Arc::new(|params| {
        vec![json!({ "type": "header", "limit": params.limit })]
    }));
    let sourced_val = host
        .call_plugin(
            "with-trace",
            "hook",
            methods::HOOK_RUN,
            json!({
                "event": "pre_tool_use",
                "room": "r1",
                "input": { "action": "query_trace" }
            }),
            Duration::from_secs(3),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let sourced_msg = sourced_val["message"].as_str().unwrap();
    assert!(
        sourced_msg.contains(r#""items":[{"limit":5,"type":"header"}]"#),
        "expected sourced trace items, got: {sourced_msg}"
    );

    host.shutdown_all().await;
}

#[tokio::test]
async fn host_artifact_put_and_get_round_trip_through_the_store() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src-artifact");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin_source(&src, "artifact-plugin", "0.1.0", false, &[]);
    let host = PluginHost::new(&plugins_dir, fast_host_config());
    host.install_dir(&src).await.unwrap();
    host.enable("artifact-plugin", None).await.unwrap();
    let call = || {
        host.call_plugin(
            "artifact-plugin",
            "hook",
            methods::HOOK_RUN,
            json!({
                "event": "pre_tool_use",
                "room": "r1",
                "input": { "action": "artifact_roundtrip" }
            }),
            Duration::from_secs(3),
            CancellationToken::new(),
        )
    };

    // 没接产物库：依赖不可用
    let before = call().await.unwrap();
    let before = before["message"].as_str().unwrap();
    assert!(
        before.contains(&error_code::DEPENDENCY_UNAVAILABLE.to_string()),
        "{before}"
    );

    let store = std::sync::Arc::new(sa_tools::ArtifactStore::new(tmp.path().join("artifacts")));
    host.set_artifacts(store.clone());
    let after = call().await.unwrap();
    let after: Value = serde_json::from_str(after["message"].as_str().unwrap()).unwrap();
    let id = after["put"]["result"]["artifact"].as_str().unwrap();
    assert_eq!(after["put"]["result"]["size"], 14);
    assert_eq!(after["get"]["result"]["content"], "art");
    assert_eq!(after["get"]["result"]["encoding"], "utf8");
    assert_eq!(after["get"]["result"]["total_size"], 14);
    assert_eq!(after["get"]["result"]["eof"], false);
    assert_eq!(store.read(id, 0, 64).unwrap().bytes, b"hello artifact");

    host.shutdown_all().await;
}

#[tokio::test]
async fn host_artifact_get_needs_the_artifact_read_permission_for_others_artifacts() {
    let tmp = TempDir::new().unwrap();
    let plugins_dir = tmp.path().join("plugins");
    let src_denied = tmp.path().join("src-no-artifact");
    let src_allowed = tmp.path().join("src-with-artifact");
    write_plugin_source(&src_denied, "no-artifact", "0.1.0", false, &[]);
    write_plugin_source(&src_allowed, "with-artifact", "0.1.0", false, &[]);
    let manifest = src_allowed.join("myriad-plugin.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(
        &manifest,
        text.replace(
            "[limits]",
            "[permissions.artifact]\nread = true\n\n[limits]",
        ),
    )
    .unwrap();

    let host = PluginHost::new(&plugins_dir, fast_host_config());
    let store = std::sync::Arc::new(sa_tools::ArtifactStore::new(tmp.path().join("artifacts")));
    host.set_artifacts(store.clone());
    let core = store.put(b"core output").unwrap().id;
    for src in [&src_denied, &src_allowed] {
        host.install_dir(src).await.unwrap();
    }
    host.enable("no-artifact", None).await.unwrap();
    host.enable("with-artifact", None).await.unwrap();
    let call = |plugin: &'static str, input: Value| {
        host.call_plugin(
            plugin,
            "hook",
            methods::HOOK_RUN,
            json!({ "event": "pre_tool_use", "room": "r1", "input": input }),
            Duration::from_secs(3),
            CancellationToken::new(),
        )
    };
    let read_core = json!({ "action": "artifact_get", "artifact": core });

    let denied = call("no-artifact", read_core.clone()).await.unwrap();
    let denied = denied["message"].as_str().unwrap();
    assert!(
        denied.contains(&error_code::PERMISSION_DENIED.to_string()),
        "{denied}"
    );
    assert!(!denied.contains("core output"), "{denied}");

    // 自己存的产物不用权限也能读回来
    let own = call("no-artifact", json!({ "action": "artifact_roundtrip" }))
        .await
        .unwrap();
    let own: Value = serde_json::from_str(own["message"].as_str().unwrap()).unwrap();
    assert_eq!(own["get"]["result"]["content"], "art");

    let allowed = call("with-artifact", read_core).await.unwrap();
    let allowed: Value = serde_json::from_str(allowed["message"].as_str().unwrap()).unwrap();
    assert_eq!(allowed["result"]["content"], "core output");

    host.shutdown_all().await;
}

#[tokio::test]
async fn load_restores_enabled_plugins_from_lockfile_and_detects_tampering() {
    let tmp = TempDir::new().unwrap();
    let src_dir = tmp.path().join("src-reload");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin_source(&src_dir, "reload-plugin", "0.1.0", false, &[]);

    {
        let host1 = PluginHost::new(&plugins_dir, fast_host_config());
        host1.install_dir(&src_dir).await.unwrap();
        host1.enable("reload-plugin", None).await.unwrap();
        host1.shutdown_all().await;
    }

    // 模拟宿主重启：新 PluginHost 仅通过 load() 从 plugins.lock 恢复已启用插件
    let host2 = PluginHost::new(&plugins_dir, fast_host_config());
    let statuses = host2.load().await.unwrap();
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].state, PluginState::Running);

    let res = host2
        .run_hooks(
            hook_params(
                HookEvent::PreToolUse,
                "r-reload",
                json!({ "action": "annotate" }),
            ),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(res.decision, HookDecision::Annotate);
    host2.shutdown_all().await;

    // 篡改已安装目录文件后，SHA-256 校验必须拦截启用
    std::fs::write(
        plugins_dir.join("reload-plugin/0.1.0/skills/demo.md"),
        "tampered content",
    )
    .unwrap();
    let host3 = PluginHost::new(&plugins_dir, fast_host_config());
    let statuses3 = host3.load().await.unwrap();
    assert_eq!(statuses3[0].state, PluginState::Failed);
    assert!(statuses3[0].detail.contains("SHA-256"));
}

#[tokio::test]
async fn init_callbacks_register_cards_and_disable_unwinds_everything() {
    let tmp = TempDir::new().unwrap();
    let src_dir = tmp.path().join("src-init-cb");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin_source(&src_dir, "init-cb-plugin", "0.1.0", false, &[]);

    let mut cfg = fast_host_config();
    cfg.extra_env
        .insert("SA_TEST_PLUGIN_EMIT_ON_INIT".into(), "1".into());
    let host = PluginHost::new(&plugins_dir, cfg);
    host.install_dir(&src_dir).await.unwrap();
    host.enable("init-cb-plugin", None).await.unwrap();

    // 等待插件在 initialized 阶段异步发送的 card/show 和 host/notify 到达宿主
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if !host.registry().cards().is_empty() && !host.notifications().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("expected init callbacks to register card and notification");

    // 停用后撤销表必须清零卡片和能力，且 stderr 日志不再残留运行实例
    host.disable("init-cb-plugin").await.unwrap();
    assert!(!host.registry().has_any_for_plugin("init-cb-plugin"));
    assert!(host.registry().cards().is_empty());
    let st = host
        .status()
        .into_iter()
        .find(|s| s.name == "init-cb-plugin")
        .unwrap();
    assert_eq!(st.state, PluginState::Disabled);
}

#[tokio::test]
async fn reject_invalid_plugin_name_and_version_inputs() {
    let tmp = TempDir::new().unwrap();
    let host = PluginHost::new(tmp.path().join("plugins"), fast_host_config());

    assert!(matches!(
        host.enable("../escape", None).await,
        Err(PluginError::InvalidManifest(_))
    ));
    assert!(matches!(
        host.enable("valid-name", Some("../0.1.0")).await,
        Err(PluginError::InvalidManifest(_))
    ));
    assert!(matches!(
        host.disable("../escape").await,
        Err(PluginError::InvalidManifest(_))
    ));
    assert!(matches!(
        host.remove("../escape", true).await,
        Err(PluginError::InvalidManifest(_))
    ));
}

#[tokio::test]
async fn version_switch_persists_matching_checksum_and_failed_switch_keeps_running_instance() {
    let tmp = TempDir::new().unwrap();
    let src_v1 = tmp.path().join("src-v1");
    let src_v2 = tmp.path().join("src-v2");
    let plugins_dir = tmp.path().join("plugins");

    write_plugin_source(&src_v1, "switch-plugin", "1.0.0", false, &[]);
    write_plugin_source(&src_v2, "switch-plugin", "2.0.0", false, &[]);
    std::fs::write(src_v2.join("skills/demo.md"), "# v2 distinct content\n").unwrap();

    let host = PluginHost::new(&plugins_dir, fast_host_config());
    host.install_dir(&src_v1).await.unwrap();
    host.install_dir(&src_v2).await.unwrap();

    // 1. 显式切回 1.0.0：plugins.lock 必须把 1.0.0 与 1.0.0 的 sha256 成对落盘
    let st = host.enable("switch-plugin", Some("1.0.0")).await.unwrap();
    assert_eq!(st.version, "1.0.0");

    // 2. 尝试切换到不存在的 9.9.9：旧的 1.0.0 实例必须继续在线工作！
    let err = host
        .enable("switch-plugin", Some("9.9.9"))
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::NotFound(_)));
    let hook_res = host
        .run_hooks(
            hook_params(
                HookEvent::PreToolUse,
                "room-s",
                json!({ "action": "annotate" }),
            ),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(hook_res.decision, HookDecision::Annotate);
    host.shutdown_all().await;

    // 3. 模拟宿主重启：load() 使用 1.0.0 对应的正确校验和成功恢复
    let host2 = PluginHost::new(&plugins_dir, fast_host_config());
    let loaded = host2.load().await.unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].version, "1.0.0");
    assert_eq!(loaded[0].state, PluginState::Running);
    host2.shutdown_all().await;
}

#[tokio::test]
async fn reinstall_from_installed_dir_is_rejected_without_deleting_package() {
    let tmp = TempDir::new().unwrap();
    let src_dir = tmp.path().join("src-inplace");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin_source(&src_dir, "inplace-plugin", "1.0.0", false, &[]);

    let host = PluginHost::new(&plugins_dir, fast_host_config());
    host.install_dir(&src_dir).await.unwrap();
    let installed_ver_dir = plugins_dir.join("inplace-plugin/1.0.0");
    assert!(installed_ver_dir.join("myriad-plugin.toml").is_file());

    // 传已安装目录本身作为源目录必须拒绝，且不得删除已有包文件
    let err = host.install_dir(&installed_ver_dir).await.unwrap_err();
    assert!(matches!(err, PluginError::InvalidManifest(_)));
    assert!(installed_ver_dir.join("myriad-plugin.toml").is_file());
    assert!(installed_ver_dir.join("skills/demo.md").is_file());
}

#[tokio::test]
async fn load_lock_snapshot_uses_snapshot_config_instead_of_disk_lock() {
    let tmp = TempDir::new().unwrap();
    let src_dir = tmp.path().join("src-snap");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin_source(&src_dir, "snap-plugin", "1.0.0", false, &[]);

    let host = PluginHost::new(&plugins_dir, fast_host_config());
    host.install_dir(&src_dir).await.unwrap();

    let mut disk_lock = load_lock(&plugins_dir).unwrap();
    disk_lock.plugin[0]
        .config
        .insert("greeting".into(), json!("from-disk"));
    save_lock(&plugins_dir, &disk_lock).unwrap();

    // 传入与磁盘配置不同的快照，必须以快照里的 config 为准
    let snapshot = PluginsLock {
        plugin: vec![LockedPlugin {
            name: "snap-plugin".into(),
            version: "1.0.0".into(),
            source: disk_lock.plugin[0].source.clone(),
            sha256: disk_lock.plugin[0].sha256.clone(),
            enabled: true,
            config: BTreeMap::from([("greeting".into(), json!("from-snapshot"))]),
        }],
    };
    let statuses = host.load_lock(&snapshot).await;
    assert_eq!(statuses[0].state, PluginState::Running);

    let res = host
        .run_hooks(
            hook_params(
                HookEvent::PostToolUse,
                "room-snap",
                json!({ "action": "show_and_update_card" }),
            ),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let msg = res.message.unwrap();
    assert!(
        msg.contains("greeting=from-snapshot"),
        "expected snapshot config, got: {msg}"
    );
    host.shutdown_all().await;
}

#[tokio::test]
async fn hook_events_are_strictly_intersected_with_manifest_subscriptions() {
    let tmp = TempDir::new().unwrap();
    let src_dir = tmp.path().join("src-narrow");
    let plugins_dir = tmp.path().join("plugins");
    std::fs::create_dir_all(&src_dir).unwrap();

    let bin_escaped = test_plugin_bin().replace('\\', "\\\\");
    // 清单仅订阅 post_tool_use，但 sa-test-plugin 握手会声明 pre_tool_use + post_tool_use + task_end
    std::fs::write(
        src_dir.join("myriad-plugin.toml"),
        format!(
            r#"[plugin]
name = "narrow-hook"
version = "0.1.0"

[requires]
protocol = "^1.0"

[provides.hooks]
command = ["{bin_escaped}"]
events = ["post_tool_use"]
"#
        ),
    )
    .unwrap();

    let host = PluginHost::new(&plugins_dir, fast_host_config());
    host.install_dir(&src_dir).await.unwrap();
    host.enable("narrow-hook", None).await.unwrap();

    assert!(host
        .registry()
        .hooks_for_event(HookEvent::PreToolUse)
        .is_empty());
    assert_eq!(
        host.registry()
            .hooks_for_event(HookEvent::PostToolUse)
            .len(),
        1
    );

    // pre_tool_use 不应触发 narrow-hook（即使传入 block 动作也会直接放行）
    let pre = host
        .run_hooks(
            hook_params(HookEvent::PreToolUse, "r1", json!({ "action": "block" })),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(pre.decision, HookDecision::Allow);

    // post_tool_use 正常命中
    let post = host
        .run_hooks(
            hook_params(HookEvent::PostToolUse, "r1", json!({ "action": "block" })),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(post.decision, HookDecision::Block);

    host.shutdown_all().await;
}

#[tokio::test]
async fn secrets_require_explicit_host_approval_and_relative_bundled_bin_works() {
    // 1. 验证权限隔离：CARGO_PKG_NAME 在 cargo test 进程中恒定存在但不在最小默认继承白名单里；
    //    即使清单声明 permissions.secrets = ["CARGO_PKG_NAME"]，未获宿主 approved_secrets 授权时
    //    插件拿不到该变量；授权后才能拿到。
    let secret_var = "CARGO_PKG_NAME";
    let expected_val =
        std::env::var(secret_var).expect("CARGO_PKG_NAME is always set under cargo test");

    let cwd = std::env::current_dir().unwrap();
    let rel_tmp = tempfile::Builder::new()
        .prefix(".sa-plugin-rel-test-")
        .tempdir_in(&cwd)
        .unwrap();
    let rel_plugins_dir = Path::new(rel_tmp.path().file_name().unwrap()).join("plugins");
    assert!(rel_plugins_dir.is_relative());

    let src_dir = rel_tmp.path().join("src-sec");
    // 同时测试相对宿主根目录 + 相对 bundled 可执行文件路径 `./bin/<exe>`
    let bin_dir = src_dir.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let src_exe = Path::new(&test_plugin_bin()).to_path_buf();
    let exe_name = src_exe.file_name().unwrap().to_string_lossy().into_owned();
    std::fs::copy(&src_exe, bin_dir.join(&exe_name)).unwrap();

    std::fs::write(
        src_dir.join("myriad-plugin.toml"),
        format!(
            r#"[plugin]
name = "sec-plugin"
version = "0.1.0"

[requires]
protocol = "^1.0"

[provides.hooks]
command = ["./bin/{exe_name}"]
events = ["pre_tool_use"]

[permissions]
secrets = ["{secret_var}"]
"#
        ),
    )
    .unwrap();

    // 1a. 未授权：必须为 absent（同时验证相对 plugins_dir + `./bin/<exe>` 能正常启动）
    let host_unapproved = PluginHost::new(&rel_plugins_dir, fast_host_config());
    host_unapproved.install_dir(&src_dir).await.unwrap();
    host_unapproved.enable("sec-plugin", None).await.unwrap();
    let res = host_unapproved
        .run_hooks(
            hook_params(
                HookEvent::PreToolUse,
                "r-sec",
                json!({ "action": "check_secret", "var": secret_var }),
            ),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(res.message.as_deref(), Some("absent"));
    host_unapproved.shutdown_all().await;

    // 1b. 宿主显式授权后：仅该插件可读到授权变量
    let mut approved_cfg = fast_host_config();
    approved_cfg.approved_secrets.insert(
        "sec-plugin".into(),
        BTreeSet::from([secret_var.to_string()]),
    );
    let host_approved = PluginHost::new(&rel_plugins_dir, approved_cfg);
    host_approved.load().await.unwrap();
    let res2 = host_approved
        .run_hooks(
            hook_params(
                HookEvent::PreToolUse,
                "r-sec",
                json!({ "action": "check_secret", "var": secret_var }),
            ),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(
        res2.message.as_deref(),
        Some(format!("present={expected_val}").as_str())
    );
    host_approved.shutdown_all().await;
}

#[tokio::test]
async fn blocked_stdin_pipe_times_out_and_allows_prompt_shutdown() {
    let tmp = TempDir::new().unwrap();
    let src_dir = tmp.path().join("src-blocked");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin_source(&src_dir, "blocked-plugin", "0.1.0", false, &[]);

    let mut cfg = fast_host_config();
    cfg.extra_env
        .insert("SA_TEST_PLUGIN_STOP_READING".into(), "1".into());
    let host = PluginHost::new(&plugins_dir, cfg);
    host.install_dir(&src_dir).await.unwrap();
    host.enable("blocked-plugin", None).await.unwrap();

    // 构造超过常见 OS 管道缓冲区（64 KiB）但合法（< 4 MiB）的大载荷，写满阻塞管道
    let big_payload = "x".repeat(512 * 1024);
    let err = host
        .call_plugin(
            "blocked-plugin",
            "hook",
            methods::HOOK_RUN,
            json!({
                "event": "pre_tool_use",
                "room": "r-block",
                "input": { "blob": big_payload }
            }),
            Duration::from_millis(250),
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, PluginError::Timeout(_) | PluginError::Process(_)),
        "expected Timeout/Process on blocked pipe, got {err:?}"
    );

    // 停用必须在短时间内完成强杀进程树，绝不能死锁在 stdin 锁上
    tokio::time::timeout(Duration::from_secs(3), host.disable("blocked-plugin"))
        .await
        .expect("disable must not hang on blocked plugin stdin")
        .unwrap();
    assert!(!host.registry().has_any_for_plugin("blocked-plugin"));
}

#[tokio::test]
async fn mid_write_cancellation_preserves_transport_when_plugin_resumes_reading() {
    let tmp = TempDir::new().unwrap();
    let src_dir = tmp.path().join("src-pause");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin_source(&src_dir, "pause-plugin", "0.1.0", false, &[]);

    let mut cfg = fast_host_config();
    cfg.extra_env
        .insert("SA_TEST_PLUGIN_PAUSE_READ_MS".into(), "350".into());
    let host = PluginHost::new(&plugins_dir, cfg);
    host.install_dir(&src_dir).await.unwrap();
    host.enable("pause-plugin", None).await.unwrap();

    // 在插件短暂暂停读取 stdin 期间发大载荷并中途取消
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(60)).await;
        trigger.cancel();
    });

    let big_payload = "y".repeat(512 * 1024);
    let err = host
        .call_plugin(
            "pause-plugin",
            "hook",
            methods::HOOK_RUN,
            json!({
                "event": "pre_tool_use",
                "room": "r-pause",
                "input": { "blob": big_payload }
            }),
            Duration::from_secs(5),
            cancel,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(err, PluginError::Cancelled(_)),
        "expected Cancelled, got {err:?}"
    );

    // 插件恢复读取后，独立写入任务应把在途帧完整写完，后续正常调用必须继续成功！
    let ok = host
        .run_hooks(
            hook_params(
                HookEvent::PreToolUse,
                "r-pause",
                json!({ "action": "annotate" }),
            ),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(ok.decision, HookDecision::Annotate);
    host.shutdown_all().await;
}

#[tokio::test]
async fn exclusive_data_dir_upgrade_succeeds_and_snapshot_failure_is_reported() {
    let tmp = TempDir::new().unwrap();
    let src_v1 = tmp.path().join("src-ex-v1");
    let src_v2 = tmp.path().join("src-ex-v2");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin_source(&src_v1, "ex-plugin", "1.0.0", false, &[]);
    write_plugin_source(&src_v2, "ex-plugin", "2.0.0", false, &[]);

    let mut cfg = fast_host_config();
    cfg.extra_env
        .insert("SA_TEST_PLUGIN_LOCK_DATA_DIR".into(), "1".into());
    let host = PluginHost::new(&plugins_dir, cfg);
    host.install_dir(&src_v1).await.unwrap();
    host.install_dir(&src_v2).await.unwrap();

    // 1. 启用 1.0.0（持有 data/exclusive.lock）
    let st1 = host.enable("ex-plugin", Some("1.0.0")).await.unwrap();
    assert_eq!(st1.version, "1.0.0");

    // 2. 在线升级到 2.0.0：宿主必须先停 1.0.0 释放锁再启 2.0.0，升级应直接成功
    let st2 = host.enable("ex-plugin", Some("2.0.0")).await.unwrap();
    assert_eq!(st2.version, "2.0.0");
    assert_eq!(st2.state, PluginState::Running);

    // 3. load_lock 传入请求缺失版本 3.0.0 的快照：返回结果必须如实报告 3.0.0 Failed，同时运行中的 2.0.0 保持在线
    let snap = PluginsLock {
        plugin: vec![LockedPlugin {
            name: "ex-plugin".into(),
            version: "3.0.0".into(),
            source: "local".into(),
            sha256: String::new(),
            enabled: true,
            config: BTreeMap::new(),
        }],
    };
    let batch = host.load_lock(&snap).await;
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].version, "3.0.0");
    assert_eq!(batch[0].state, PluginState::Failed);
    let live = host
        .status()
        .into_iter()
        .find(|s| s.name == "ex-plugin")
        .unwrap();
    assert_eq!(live.version, "2.0.0");
    assert_eq!(live.state, PluginState::Running);

    host.shutdown_all().await;
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_destination_install_is_rejected_without_touching_target() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().unwrap();
    let external_checkout = tmp.path().join("external-checkout");
    let src_dir = tmp.path().join("src-release");
    let plugins_dir = tmp.path().join("plugins");

    std::fs::create_dir_all(&external_checkout).unwrap();
    std::fs::write(external_checkout.join("precious.txt"), "do-not-delete").unwrap();
    write_plugin_source(&src_dir, "sym-plugin", "1.0.0", false, &[]);

    let link_parent = plugins_dir.join("sym-plugin");
    std::fs::create_dir_all(&link_parent).unwrap();
    symlink(&external_checkout, link_parent.join("1.0.0")).unwrap();

    let host = PluginHost::new(&plugins_dir, fast_host_config());
    let err = host.install_dir(&src_dir).await.unwrap_err();
    assert!(matches!(err, PluginError::InvalidManifest(_)));
    assert_eq!(
        std::fs::read_to_string(external_checkout.join("precious.txt")).unwrap(),
        "do-not-delete"
    );
}

#[tokio::test]
async fn incompatible_candidate_releases_exclusive_lock_so_previous_version_rolls_back() {
    let tmp = TempDir::new().unwrap();
    let src_v1 = tmp.path().join("src-rb-v1");
    let src_v2 = tmp.path().join("src-rb-v2");
    let plugins_dir = tmp.path().join("plugins");

    // V1 正常协议 1.0 + 独占数据目录锁；V2 也声明独占数据目录锁，但在 initialize 返回不兼容协议 2.0
    write_plugin_source(&src_v1, "rb-plugin", "1.0.0", false, &[]);
    std::fs::create_dir_all(&src_v2).unwrap();
    let bin_escaped = test_plugin_bin().replace('\\', "\\\\");
    std::fs::write(
        src_v2.join("myriad-plugin.toml"),
        format!(
            r#"[plugin]
name = "rb-plugin"
version = "2.0.0"

[requires]
protocol = "^1.0"

[provides.hooks]
command = ["{bin_escaped}"]
events = ["pre_tool_use"]
"#
        ),
    )
    .unwrap();

    // 使用 marker 文件让 V2（仅有无 skills 的目录特征）返回协议 2.0：改为用命令行参数不合适，
    // 直接通过 V1 与 V2 的 extra_env 不好区分，改为在 sa-test-plugin 读取同目录 protocol.txt！
    std::fs::write(src_v2.join("protocol.txt"), "2.0").unwrap();

    let mut cfg = fast_host_config();
    cfg.extra_env
        .insert("SA_TEST_PLUGIN_LOCK_DATA_DIR".into(), "1".into());
    let host = PluginHost::new(&plugins_dir, cfg);
    host.install_dir(&src_v1).await.unwrap();
    host.install_dir(&src_v2).await.unwrap();

    host.enable("rb-plugin", Some("1.0.0")).await.unwrap();

    // 尝试升级到 2.0.0：V2 拿到 exclusive.lock 后返回协议 2.0 被拒，宿主必须优雅关闭 V2 释放锁并回滚重启 V1！
    let err = host.enable("rb-plugin", Some("2.0.0")).await.unwrap_err();
    assert!(matches!(err, PluginError::Incompatible(_)));

    // V1 必须成功回滚在线并能正常响应钩子
    let live = host
        .status()
        .into_iter()
        .find(|s| s.name == "rb-plugin")
        .unwrap();
    assert_eq!(live.version, "1.0.0");
    assert_eq!(live.state, PluginState::Running);
    let ok = host
        .run_hooks(
            hook_params(
                HookEvent::PreToolUse,
                "r-rb",
                json!({ "action": "annotate" }),
            ),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(ok.decision, HookDecision::Annotate);

    // 同时验证：正在运行的同版本 1.0.0 禁止被 install_dir 覆盖破坏
    let broken_v1 = tmp.path().join("src-broken-v1");
    std::fs::create_dir_all(&broken_v1).unwrap();
    std::fs::write(
        broken_v1.join("myriad-plugin.toml"),
        r#"[plugin]
name = "rb-plugin"
version = "1.0.0"

[requires]
protocol = "^1.0"

[provides.hooks]
command = ["./missing-binary"]
events = ["pre_tool_use"]
"#,
    )
    .unwrap();
    let overwrite_err = host.install_dir(&broken_v1).await.unwrap_err();
    assert!(matches!(overwrite_err, PluginError::InvalidManifest(_)));

    // 原运行中的 1.0.0 钩子仍正常工作
    let still_ok = host
        .run_hooks(
            hook_params(
                HookEvent::PreToolUse,
                "r-rb",
                json!({ "action": "annotate" }),
            ),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(still_ok.decision, HookDecision::Annotate);
    host.shutdown_all().await;
}
