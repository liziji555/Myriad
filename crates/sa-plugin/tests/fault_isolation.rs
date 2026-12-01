//! P2-3 故障隔离混沌测试套件（框架总纲 §5.7、路线图 `P2-3 故障隔离`）：
//!
//! 覆盖全部故障场景并验证核心不崩溃、同宿主其他健康插件（别的 Bot）照常工作：
//! 1. 插件崩溃 → 单次调用报错、状态进入 `Degraded`、按指数退避自动重启恢复；
//! 2. 窗口内连续失败 5 次 → 触发熔断进入 `Failed` 不再自动重启，人工调用 `restart()` 复位恢复；
//! 3. 插件彻底卡死（忽略 `$/cancel`）→ 调用按超时上限中止并返回错误，不影响同宿主健康插件；
//! 4. 插件狂输出（stdout 洪水 / 非法垃圾行）→ 宿主自动强杀失控进程，健康插件照常工作；
//! 5. 插件返回超大输出 → 宿主按 UTF-8 边界安全截断并附截断提示，不撑爆上下文；
//! 6. 插件吃内存超 `[limits].memory_mb` → 资源巡检自动强杀整棵进程树，健康插件照常工作；
//! 7. 插件狂派生子进程超 `[limits].max_processes` → 资源巡检自动强杀整棵进程树；
//! 8. 退避等待期间调用 `disable()` 绝不会在定时器到期后复活已停用插件。

use sa_plugin::{FaultPolicy, HostConfig, PluginError, PluginHost, PluginState};
use sa_protocol::plugin::{
    methods, HookDecision, HookEvent, HookRunParams, LockedPlugin, PluginsLock,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

fn test_plugin_bin() -> String {
    env!("CARGO_BIN_EXE_sa-test-plugin").to_string()
}

fn write_plugin(
    dir: &Path,
    name: &str,
    timeout_secs: Option<u32>,
    memory_mb: Option<u32>,
    max_processes: Option<u32>,
) {
    std::fs::create_dir_all(dir).unwrap();
    let bin_escaped = test_plugin_bin().replace('\\', "\\\\");
    let mut limits = String::new();
    if let Some(t) = timeout_secs {
        limits.push_str(&format!("timeout_secs = {t}\n"));
    }
    if let Some(m) = memory_mb {
        limits.push_str(&format!("memory_mb = {m}\n"));
    }
    if let Some(p) = max_processes {
        limits.push_str(&format!("max_processes = {p}\n"));
    }
    let manifest = format!(
        r#"[plugin]
name = "{name}"
version = "0.1.0"

[requires]
protocol = "^1.0"

[provides.hooks]
command = ["{bin_escaped}"]
events = ["pre_tool_use"]

[limits]
{limits}
"#
    );
    std::fs::write(dir.join("myriad-plugin.toml"), manifest).unwrap();
}

fn chaos_host_config() -> HostConfig {
    HostConfig {
        handshake_timeout: Duration::from_secs(5),
        heartbeat_interval: Duration::from_secs(60),
        fault_policy: FaultPolicy {
            initial_backoff: Duration::from_millis(40),
            max_backoff: Duration::from_millis(200),
            circuit_window: Duration::from_secs(30),
            circuit_threshold: 5,
            default_call_timeout: Duration::from_secs(5),
            max_call_timeout: Duration::from_secs(600),
            resource_poll_interval: Duration::from_millis(80),
            max_output_bytes: 4096,
            max_consecutive_protocol_errors: 5,
            auto_restart: true,
        },
        ..HostConfig::default()
    }
}

async fn assert_healthy_peer_works(host: &PluginHost, peer_name: &str) {
    let val = host
        .call_plugin(
            peer_name,
            "hook",
            methods::HOOK_RUN,
            json!({
                "event": "pre_tool_use",
                "room": "peer-room",
                "input": { "action": "annotate" }
            }),
            Duration::from_secs(3),
            CancellationToken::new(),
        )
        .await
        .expect("healthy sibling plugin must keep working during chaos");
    assert_eq!(val["decision"], json!("annotate"));
}

#[tokio::test]
async fn crash_triggers_backoff_auto_restart_and_healthy_peer_stays_unaffected() {
    let tmp = TempDir::new().unwrap();
    let bad_src = tmp.path().join("src-bad");
    let good_src = tmp.path().join("src-good");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin(&bad_src, "crasher", Some(5), None, None);
    write_plugin(&good_src, "healthy-peer", Some(5), None, None);

    let host = PluginHost::new(&plugins_dir, chaos_host_config());
    let mut rx = host.subscribe();
    host.install_dir(&bad_src).await.unwrap();
    host.install_dir(&good_src).await.unwrap();
    host.enable("crasher", None).await.unwrap();
    host.enable("healthy-peer", None).await.unwrap();

    // 触发 crasher 立即异常退出（exit 42）
    let err = host
        .call_plugin(
            "crasher",
            "hook",
            methods::HOOK_RUN,
            json!({ "event": "pre_tool_use", "input": { "action": "crash" } }),
            Duration::from_secs(3),
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::Process(_)));

    // 别的健康插件不受任何影响
    assert_healthy_peer_works(&host, "healthy-peer").await;

    // 监督器应先发 Degraded，再经退避自动重启回到 Running
    let mut saw_degraded = false;
    let mut saw_recovered = false;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !(saw_degraded && saw_recovered) {
            if let Ok(ev) = rx.recv().await {
                if ev.name == "crasher" {
                    if ev.state == PluginState::Degraded {
                        saw_degraded = true;
                    } else if saw_degraded && ev.state == PluginState::Running {
                        saw_recovered = true;
                    }
                }
            }
        }
    })
    .await
    .expect("crasher should transition Degraded -> Running via backoff auto-restart");

    // 重启后 crasher 恢复正常响应
    let ok = host
        .call_plugin(
            "crasher",
            "hook",
            methods::HOOK_RUN,
            json!({ "event": "pre_tool_use", "input": { "action": "annotate" } }),
            Duration::from_secs(3),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(ok["decision"], json!("annotate"));

    host.shutdown_all().await;
}

#[tokio::test]
async fn five_failures_in_window_trip_circuit_breaker_and_manual_restart_recovers() {
    let tmp = TempDir::new().unwrap();
    let bad_src = tmp.path().join("src-loop");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin(&bad_src, "crash-loop", Some(5), None, None);

    let mut cfg = chaos_host_config();
    cfg.fault_policy.initial_backoff = Duration::from_millis(20);
    cfg.fault_policy.max_backoff = Duration::from_millis(60);
    cfg.fault_policy.circuit_threshold = 5;
    // 每次启动握手后 25ms 主动自毁，必然在窗口内连崩 5 次触发熔断
    cfg.extra_env
        .insert("SA_TEST_PLUGIN_CRASH_AFTER_INIT_MS".into(), "25".into());

    let host = PluginHost::new(&plugins_dir, cfg);
    let mut rx = host.subscribe();
    host.install_dir(&bad_src).await.unwrap();
    host.enable("crash-loop", None).await.unwrap();

    let mut degraded_count = 0u32;
    let tripped = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let Ok(ev) = rx.recv().await {
                if ev.name == "crash-loop" {
                    if ev.state == PluginState::Degraded {
                        degraded_count += 1;
                    } else if ev.state == PluginState::Failed {
                        return ev;
                    }
                }
            }
        }
    })
    .await
    .expect("5 failures in window must trip circuit breaker");

    assert_eq!(degraded_count, 4, "failures 1..=4 degrade, failure 5 trips");
    assert!(tripped.detail.contains("已熔断"));
    assert!(host.is_circuit_tripped("crash-loop"));

    // 熔断后等待 200ms，确认不会再自动重启
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(host.is_circuit_tripped("crash-loop"));
    assert!(!host.registry().has_any_for_plugin("crash-loop"));

    // 手动 restart() 必须复位熔断器并重新拉起
    let restarted = host.restart("crash-loop").await.unwrap();
    assert_eq!(restarted.state, PluginState::Running);
    assert!(!host.is_circuit_tripped("crash-loop"));

    host.shutdown_all().await;
}

#[tokio::test]
async fn hung_plugin_times_out_cleanly_while_healthy_peer_keeps_working() {
    let tmp = TempDir::new().unwrap();
    let hang_src = tmp.path().join("src-hang");
    let good_src = tmp.path().join("src-good");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin(&hang_src, "hanger", Some(1), None, None);
    write_plugin(&good_src, "peer-after-hang", Some(5), None, None);

    let host = PluginHost::new(&plugins_dir, chaos_host_config());
    host.install_dir(&hang_src).await.unwrap();
    host.install_dir(&good_src).await.unwrap();
    host.enable("hanger", None).await.unwrap();
    host.enable("peer-after-hang", None).await.unwrap();

    // 直接调用卡死动作：必须在超时时间（200ms）内返回 Timeout，不卡死宿主
    let err = host
        .call_plugin(
            "hanger",
            "hook",
            methods::HOOK_RUN,
            json!({ "event": "pre_tool_use", "input": { "action": "hang" } }),
            Duration::from_millis(200),
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::Timeout(_)));

    // 钩子链路遇到超时按 allow 放行，不拦截主流程（总纲 §5.7）
    let hook_res = host
        .run_hooks(
            HookRunParams {
                event: HookEvent::PreToolUse,
                room: Some("r-hang".into()),
                bot: None,
                task: None,
                node: None,
                tool: Some("shell".into()),
                input: Some(json!({ "action": "hang" })),
                output: None,
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(hook_res.decision, HookDecision::Allow);

    // 别的健康插件继续正常工作
    assert_healthy_peer_works(&host, "peer-after-hang").await;
    host.shutdown_all().await;
}

#[tokio::test]
async fn stdout_flood_is_killed_and_oversized_output_is_safely_truncated() {
    let tmp = TempDir::new().unwrap();
    let flood_src = tmp.path().join("src-flood");
    let verbose_src = tmp.path().join("src-verbose");
    let good_src = tmp.path().join("src-good");
    let plugins_dir = tmp.path().join("plugins");

    write_plugin(&flood_src, "flooder", Some(5), None, None);
    write_plugin(&verbose_src, "verbose", Some(5), None, None);
    write_plugin(&good_src, "peer-flood", Some(5), None, None);

    let mut cfg = chaos_host_config();
    cfg.fault_policy.auto_restart = false;
    cfg.fault_policy.max_output_bytes = 2048;

    let host = PluginHost::new(&plugins_dir, cfg);
    let mut rx = host.subscribe();
    host.install_dir(&flood_src).await.unwrap();
    host.install_dir(&verbose_src).await.unwrap();
    host.install_dir(&good_src).await.unwrap();
    host.enable("flooder", None).await.unwrap();
    host.enable("verbose", None).await.unwrap();
    host.enable("peer-flood", None).await.unwrap();

    // 1. 合法但超大输出（128 KiB 中文）被宿主按 2048 字节上限安全截断并附提示
    let big = host
        .call_plugin(
            "verbose",
            "hook",
            methods::HOOK_RUN,
            json!({ "event": "pre_tool_use", "input": { "action": "huge_output", "bytes": 131072 } }),
            Duration::from_secs(3),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let msg = big["message"].as_str().unwrap();
    assert!(
        msg.len() < 3000,
        "output should be truncated, len={}",
        msg.len()
    );
    assert!(msg.contains("已截断"));

    // 2. stdout 狂吐非法垃圾行触发连续协议违规上限，宿主自动强杀失控进程
    let err = host
        .call_plugin(
            "flooder",
            "hook",
            methods::HOOK_RUN,
            json!({ "event": "pre_tool_use", "input": { "action": "flood_stdout" } }),
            Duration::from_secs(3),
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, PluginError::Process(_)));

    let failed = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(ev) = rx.recv().await {
                if ev.name == "flooder" && ev.state == PluginState::Failed {
                    return ev;
                }
            }
        }
    })
    .await
    .expect("flooder must be killed and marked Failed");
    assert!(failed.detail.contains("协议违规") || failed.detail.contains("强制终止"));

    // 3. 健康同伴完全不受影响
    assert_healthy_peer_works(&host, "peer-flood").await;
    host.shutdown_all().await;
}

#[tokio::test]
async fn memory_limit_violation_kills_runaway_plugin_while_peer_works() {
    let tmp = TempDir::new().unwrap();
    let hog_src = tmp.path().join("src-memhog");
    let good_src = tmp.path().join("src-good");
    let plugins_dir = tmp.path().join("plugins");

    // 声明上限 32 MiB，调用时主动吃掉 96 MiB 物理内存
    write_plugin(&hog_src, "mem-hog", Some(10), Some(32), None);
    write_plugin(&good_src, "peer-mem", Some(5), None, None);

    let mut cfg = chaos_host_config();
    cfg.fault_policy.auto_restart = false;
    cfg.fault_policy.resource_poll_interval = Duration::from_millis(60);

    let host = PluginHost::new(&plugins_dir, cfg);
    let mut rx = host.subscribe();
    host.install_dir(&hog_src).await.unwrap();
    host.install_dir(&good_src).await.unwrap();
    host.enable("mem-hog", None).await.unwrap();
    host.enable("peer-mem", None).await.unwrap();

    // 触发吃 96 MiB 物理内存
    let _ = host
        .call_plugin(
            "mem-hog",
            "hook",
            methods::HOOK_RUN,
            json!({ "event": "pre_tool_use", "input": { "action": "eat_memory", "mb": 96 } }),
            Duration::from_secs(5),
            CancellationToken::new(),
        )
        .await;

    let killed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(ev) = rx.recv().await {
                if ev.name == "mem-hog" && ev.state == PluginState::Failed {
                    return ev;
                }
            }
        }
    })
    .await
    .expect("mem-hog exceeding memory_mb must be killed by resource monitor");
    assert!(
        killed.detail.contains("内存超限"),
        "expected memory limit reason, got: {}",
        killed.detail
    );
    assert!(!host.registry().has_any_for_plugin("mem-hog"));

    assert_healthy_peer_works(&host, "peer-mem").await;
    host.shutdown_all().await;
}

#[tokio::test]
async fn max_processes_violation_kills_forking_plugin_tree() {
    let tmp = TempDir::new().unwrap();
    let fork_src = tmp.path().join("src-forker");
    let plugins_dir = tmp.path().join("plugins");

    // 声明最多 2 个进程，调用时派生 4 个子进程（总计 5 > 2）
    write_plugin(&fork_src, "fork-bomb", Some(10), None, Some(2));

    let mut cfg = chaos_host_config();
    cfg.fault_policy.auto_restart = false;
    cfg.fault_policy.resource_poll_interval = Duration::from_millis(80);

    let host = PluginHost::new(&plugins_dir, cfg);
    let mut rx = host.subscribe();
    host.install_dir(&fork_src).await.unwrap();
    host.enable("fork-bomb", None).await.unwrap();

    let _ = host
        .call_plugin(
            "fork-bomb",
            "hook",
            methods::HOOK_RUN,
            json!({ "event": "pre_tool_use", "input": { "action": "fork_children", "count": 4 } }),
            Duration::from_secs(5),
            CancellationToken::new(),
        )
        .await;

    let killed = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let Ok(ev) = rx.recv().await {
                if ev.name == "fork-bomb" && ev.state == PluginState::Failed {
                    return ev;
                }
            }
        }
    })
    .await
    .expect("fork-bomb exceeding max_processes must be killed");
    assert!(
        killed.detail.contains("进程数超限"),
        "expected process count limit reason, got: {}",
        killed.detail
    );

    host.shutdown_all().await;
}

#[tokio::test]
async fn disable_during_backoff_never_revives_plugin() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src-backoff-disable");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin(&src, "backoff-disable", Some(5), None, None);

    let mut cfg = chaos_host_config();
    cfg.fault_policy.initial_backoff = Duration::from_millis(200);

    let host = PluginHost::new(&plugins_dir, cfg);
    let mut rx = host.subscribe();
    host.install_dir(&src).await.unwrap();
    host.enable("backoff-disable", None).await.unwrap();

    let _ = host
        .call_plugin(
            "backoff-disable",
            "hook",
            methods::HOOK_RUN,
            json!({ "event": "pre_tool_use", "input": { "action": "crash" } }),
            Duration::from_secs(2),
            CancellationToken::new(),
        )
        .await;

    // 等进入 Degraded 退避状态
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Ok(ev) = rx.recv().await {
                if ev.name == "backoff-disable" && ev.state == PluginState::Degraded {
                    break;
                }
            }
        }
    })
    .await
    .unwrap();

    // 在退避等待期间停用插件
    host.disable("backoff-disable").await.unwrap();

    // 等超过原退避时长，确认不会被后台定时器复活
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert!(!host.registry().has_any_for_plugin("backoff-disable"));
    let st = host
        .status()
        .into_iter()
        .find(|s| s.name == "backoff-disable")
        .unwrap();
    assert_eq!(st.state, PluginState::Disabled);
}

#[tokio::test]
async fn aggregate_max_processes_enforces_limit_across_distinct_capability_commands() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src-multi-cmd");
    let plugins_dir = tmp.path().join("plugins");
    std::fs::create_dir_all(&src).unwrap();

    let bin_escaped = test_plugin_bin().replace('\\', "\\\\");
    // hook 与 observer 使用不同 command（产生 2 个独立进程），但清单声明 max_processes = 1
    // 聚合资源监控必须汇总两者（2 > 1）并强杀整个插件实例！
    std::fs::write(
        src.join("myriad-plugin.toml"),
        format!(
            r#"[plugin]
name = "multi-proc-plugin"
version = "0.1.0"

[requires]
protocol = "^1.0"

[provides.hooks]
command = ["{bin_escaped}", "--role-hook"]
events = ["pre_tool_use"]

[provides.observer]
command = ["{bin_escaped}", "--role-observer"]

[limits]
max_processes = 1
"#
        ),
    )
    .unwrap();

    let mut cfg = chaos_host_config();
    cfg.fault_policy.auto_restart = false;
    cfg.fault_policy.resource_poll_interval = Duration::from_millis(80);

    let host = PluginHost::new(&plugins_dir, cfg);
    let mut rx = host.subscribe();
    host.install_dir(&src).await.unwrap();
    host.enable("multi-proc-plugin", None).await.unwrap();

    let killed = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            if let Ok(ev) = rx.recv().await {
                if ev.name == "multi-proc-plugin" && ev.state == PluginState::Failed {
                    return ev;
                }
            }
        }
    })
    .await
    .expect("aggregate max_processes = 1 across 2 distinct commands must trigger kill");
    assert!(
        killed.detail.contains("进程数超限"),
        "expected aggregate process count violation, got: {}",
        killed.detail
    );

    host.shutdown_all().await;
}

#[tokio::test]
async fn snapshot_disabling_plugin_in_backoff_never_revives_it() {
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src-snap-disable");
    let plugins_dir = tmp.path().join("plugins");
    write_plugin(&src, "snap-backoff", Some(5), None, None);

    let mut cfg = chaos_host_config();
    cfg.fault_policy.initial_backoff = Duration::from_millis(200);

    let host = PluginHost::new(&plugins_dir, cfg);
    let mut rx = host.subscribe();
    host.install_dir(&src).await.unwrap();
    host.enable("snap-backoff", None).await.unwrap();

    let _ = host
        .call_plugin(
            "snap-backoff",
            "hook",
            methods::HOOK_RUN,
            json!({ "event": "pre_tool_use", "input": { "action": "crash" } }),
            Duration::from_secs(2),
            CancellationToken::new(),
        )
        .await;

    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Ok(ev) = rx.recv().await {
                if ev.name == "snap-backoff" && ev.state == PluginState::Degraded {
                    break;
                }
            }
        }
    })
    .await
    .unwrap();

    // 在退避期间通过 load_lock 快照将其停用（enabled = false）
    let disabled_snap = PluginsLock {
        plugin: vec![LockedPlugin {
            name: "snap-backoff".into(),
            version: "0.1.0".into(),
            source: "local".into(),
            sha256: String::new(),
            enabled: false,
            config: BTreeMap::new(),
        }],
    };
    let batch = host.load_lock(&disabled_snap).await;
    assert_eq!(batch[0].state, PluginState::Disabled);

    // 等超过退避时长后，绝不能被旧退避任务复活
    tokio::time::sleep(Duration::from_millis(350)).await;
    assert!(!host.registry().has_any_for_plugin("snap-backoff"));
    let st = host
        .status()
        .into_iter()
        .find(|s| s.name == "snap-backoff")
        .unwrap();
    assert_eq!(st.state, PluginState::Disabled);
}
