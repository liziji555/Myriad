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
    error_code, methods, HookDecision, HookEvent, HookRunParams, ObjectiveSummary,
    ObserverJudgeParams, ObserverVerdict,
};
use serde_json::json;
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
