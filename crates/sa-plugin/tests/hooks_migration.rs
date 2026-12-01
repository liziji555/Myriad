//! P2-4 钩子归位端到端验收测试（框架总纲 §5.10，02 §4.1，07 路线图 P2-4）：
//!
//! 1. 老配置 `[[hooks]]` 自动作为内置兼容插件 `legacy-config-hooks` 挂载进 `PluginHost`，
//!    `PreToolUse` / `PostToolUse` / `Stop`（映射为 `TurnEnd`）语义、退出码 0/2 反馈与工具通配符完全保持兼容；
//! 2. 新写法的 v1.0 钩子插件与老配置 `[[hooks]]` 在同一 `PluginHost` 中按 `priority` 共存协作、
//!    合并 `annotate` 反馈并支持高优先级 `block` 短路；
//! 3. 热重载清空 `[[hooks]]` 或停用 `legacy-config-hooks` 时仅卸载兼容钩子，不影响其他已启用 v1.0 钩子插件；
//! 4. 通过 `PluginHost::hook_runner()` 构造的 `sa_tools::HookRunner` 透明驱动 `sa-kernel` 钩子调用点，
//!    并按当前任务 worktree 目录运行兼容命令、同时不污染发给 v1.0 插件的 `params.input`。

use sa_plugin::{HostConfig, PluginError, PluginHost, PluginState, LEGACY_HOOKS_PLUGIN_NAME};
use sa_protocol::plugin::{HookDecision, HookEvent as ProtoHookEvent, HookRunParams};
use sa_tools::{HookEvent as LegacyHookEvent, HookInvocationContext, HookOutcome, HookRule};
use serde_json::json;
use std::path::Path;
use std::time::Duration;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

fn test_plugin_bin() -> String {
    env!("CARGO_BIN_EXE_sa-test-plugin").to_string()
}

fn write_hook_plugin(dir: &Path, name: &str, priority: i32) {
    std::fs::create_dir_all(dir).unwrap();
    let bin_escaped = test_plugin_bin().replace('\\', "\\\\");
    std::fs::write(
        dir.join("myriad-plugin.toml"),
        format!(
            r#"[plugin]
name = "{name}"
version = "0.1.0"

[requires]
protocol = "^1.0"

[provides.hooks]
command = ["{bin_escaped}"]
events = ["pre_tool_use", "post_tool_use", "task_end"]
priority = {priority}
"#
        ),
    )
    .unwrap();
}

fn fast_config() -> HostConfig {
    HostConfig {
        handshake_timeout: Duration::from_secs(5),
        heartbeat_interval: Duration::from_secs(60),
        ..HostConfig::default()
    }
}

#[tokio::test]
async fn legacy_hooks_register_as_builtin_plugin_and_preserve_all_semantics() {
    let tmp = TempDir::new().unwrap();
    let workdir = tmp.path().join("workspace");
    std::fs::create_dir_all(&workdir).unwrap();
    let host = PluginHost::new(tmp.path().join("plugins"), fast_config());

    let pre_block_cmd = if cfg!(windows) {
        "[Console]::Error.WriteLine('老钩子禁止改密钥'); exit 2"
    } else {
        "echo '老钩子禁止改密钥' >&2; exit 2"
    };
    let post_note_cmd = if cfg!(windows) {
        "Write-Output 'legacy-fmt-ok'"
    } else {
        "printf 'legacy-fmt-ok'"
    };
    let stop_block_cmd = if cfg!(windows) {
        "[Console]::Error.WriteLine('请补充测试结果'); exit 2"
    } else {
        "echo '请补充测试结果' >&2; exit 2"
    };

    host.register_legacy_hooks(
        vec![
            HookRule {
                event: LegacyHookEvent::PreToolUse,
                tool: Some("edit".into()),
                command: pre_block_cmd.into(),
                timeout_secs: 10,
            },
            HookRule {
                event: LegacyHookEvent::PostToolUse,
                tool: Some("mcp__*".into()),
                command: post_note_cmd.into(),
                timeout_secs: 10,
            },
            HookRule {
                event: LegacyHookEvent::Stop,
                tool: None,
                command: stop_block_cmd.into(),
                timeout_secs: 10,
            },
        ],
        workdir.clone(),
    );

    assert!(host.has_hooks());
    let status = host
        .status()
        .into_iter()
        .find(|s| s.name == LEGACY_HOOKS_PLUGIN_NAME)
        .expect("legacy hooks must appear in PluginHost::status()");
    assert_eq!(status.state, PluginState::Running);
    assert_eq!(status.capabilities, vec!["hook".to_string()]);

    let runner = host
        .hook_runner(
            workdir.clone(),
            HookInvocationContext {
                room: Some("room-1".into()),
                bot: Some("coder".into()),
                task: Some("task-1".into()),
                node: None,
            },
        )
        .expect("hook_runner must be Some when legacy hooks exist");

    // 1. PreToolUse 精确匹配 edit -> exit 2 拦截；不匹配 read -> 放行
    let blocked = runner
        .run_pre_tool(
            "edit",
            &json!({ "path": ".env" }),
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(blocked, HookOutcome::Block("老钩子禁止改密钥".into()));

    let allowed = runner
        .run_pre_tool(
            "read",
            &json!({ "path": "README.md" }),
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(allowed, HookOutcome::Allow { feedback: None });

    // 2. PostToolUse 前缀通配符 mcp__* -> 返回 stdout 反馈
    let post_note = runner
        .run_post_tool(
            "mcp__github__issue",
            &json!({}),
            true,
            "done",
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(post_note.as_deref(), Some("legacy-fmt-ok"));

    // 3. Stop 规则自动映射到协议 v1.0 TurnEnd -> exit 2 拦截
    let stop = runner
        .run_stop("已经改完了", &CancellationToken::new())
        .await;
    assert_eq!(stop, HookOutcome::Block("请补充测试结果".into()));

    // 4. 停用兼容插件后彻底撤销
    host.disable(LEGACY_HOOKS_PLUGIN_NAME).await.unwrap();
    assert!(!host.has_hooks());
    assert!(host
        .hook_runner(workdir, HookInvocationContext::default())
        .is_none());
}

#[tokio::test]
async fn new_v1_hook_plugin_and_legacy_hooks_coexist_in_priority_order() {
    let tmp = TempDir::new().unwrap();
    let workdir = tmp.path().join("workspace");
    let task_worktree = tmp.path().join("task-worktree");
    std::fs::create_dir_all(&workdir).unwrap();
    std::fs::create_dir_all(&task_worktree).unwrap();

    let v1_src = tmp.path().join("src-v1-hook");
    // priority = 50，高于 legacy-config-hooks 默认 priority = 100
    write_hook_plugin(&v1_src, "v1-guard", 50);

    let host = PluginHost::new(tmp.path().join("plugins"), fast_config());
    host.install_dir(&v1_src).await.unwrap();
    host.enable("v1-guard", None).await.unwrap();

    // 老钩子打印当前工作目录基名，验证 task worktree 透传准确且不污染 v1 插件输入
    let legacy_pwd_cmd = if cfg!(windows) {
        "Split-Path -Leaf (Get-Location)"
    } else {
        "basename \"$PWD\""
    };
    host.register_legacy_hooks(
        vec![HookRule {
            event: LegacyHookEvent::PostToolUse,
            tool: Some("*".into()),
            command: legacy_pwd_cmd.into(),
            timeout_secs: 10,
        }],
        workdir.clone(),
    );

    let runner = host
        .hook_runner(
            task_worktree.clone(),
            HookInvocationContext {
                room: Some("room-mix".into()),
                bot: Some("dev".into()),
                task: Some("task-mix".into()),
                node: Some("node-1".into()),
            },
        )
        .unwrap();

    // 1. PostToolUse：v1 插件（priority 50）与老钩子（priority 100）按顺序合并反馈
    let merged = runner
        .run_post_tool(
            "shell",
            &json!({ "action": "annotate" }),
            true,
            "ok",
            &CancellationToken::new(),
        )
        .await
        .expect("expected merged annotations from both v1 plugin and legacy hook");
    let lines: Vec<&str> = merged.lines().collect();
    assert_eq!(lines.len(), 2, "expected 2 annotation lines, got: {merged}");
    assert_eq!(lines[0], "annotated by test plugin");
    assert_eq!(lines[1], "task-worktree");

    // 2. PreToolUse：高优先级 v1 插件返回 block 直接拦截
    let blocked = runner
        .run_pre_tool(
            "shell",
            &json!({ "action": "block" }),
            &CancellationToken::new(),
        )
        .await;
    assert_eq!(blocked, HookOutcome::Block("blocked by test plugin".into()));

    // 3. 热重载清空老配置 [[hooks]]，仅撤销 legacy-config-hooks，v1 钩子插件照常在线！
    host.register_legacy_hooks(vec![], workdir);
    assert!(host.has_hooks());
    let still_v1 = host
        .run_hooks(
            HookRunParams {
                event: ProtoHookEvent::PreToolUse,
                room: Some("room-mix".into()),
                bot: None,
                task: None,
                node: None,
                tool: Some("shell".into()),
                input: Some(json!({ "action": "annotate" })),
                output: None,
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(still_v1.decision, HookDecision::Annotate);

    // 4. 禁止外部插件占用保留名 legacy-config-hooks
    let reserved_src = tmp.path().join("src-reserved");
    write_hook_plugin(&reserved_src, LEGACY_HOOKS_PLUGIN_NAME, 10);
    let err = host.install_dir(&reserved_src).await.unwrap_err();
    assert!(matches!(err, PluginError::InvalidManifest(_)));

    host.shutdown_all().await;
}
