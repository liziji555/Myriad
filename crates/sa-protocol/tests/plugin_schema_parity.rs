//! P2-1 插件协议 v1 规范与 Schema 严格比对测试（docs/框架/02-插件协议.md & 07-路线图与验收.md）：
//! 1. 仓库内 `protocol/plugin/v1/*.schema.json` 必须与 `sa_protocol::plugin` Rust 类型完全一致，
//!    多出、缺失或任一字段/类型/枚举漂移都会导致测试失败；
//! 2. `02-插件协议.md` 中的全部消息、清单 `myriad-plugin.toml` 与 `plugins.lock` 示例均能严格反序列化并通过校验；
//! 3. 前向兼容规则（02 第 8.1 节）：收到未知字段、未知能力与未知枚举值不报错。

use sa_protocol::plugin::{
    error_code, methods, protocol_schemas, ArtifactHandle, CancelNotification, CardKind,
    CardShowParams, CardShowResult, CardUpdateParams, ChannelConnectionState,
    ChannelReceiveNotification, ChannelSendParams, ChannelSendResult, ChannelStatusResult,
    HookDecision, HookEvent, HookRunParams, HookRunResult, HostArtifactGetParams,
    HostArtifactPutParams, HostConfigGetParams, HostNotifyParams, HostTraceQueryParams,
    InitializeParams, InitializeResult, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse,
    MemoryDeleteParams, MemoryKind, MemoryPutParams, MemoryQueryParams, MemoryQueryResult,
    ModelCompleteParams, ModelCompleteResult, ModelListResult, ModelProgressData,
    ObserverJudgeParams, ObserverJudgeResult, ObserverVerdict, PluginManifest, PluginsLock,
    ProgressNotification,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn schema_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("protocol/plugin/v1")
}

/// 递归把 JSON 对象的键按字典序排好，确保跨平台比对稳定、不依赖序列化插入顺序。
fn canonicalize(val: &Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k.clone(), canonicalize(v));
            }
            let mut out = serde_json::Map::new();
            for (k, v) in sorted {
                out.insert(k, v);
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(canonicalize).collect()),
        other => other.clone(),
    }
}

fn check_schema_parity(
    expected: &[(&str, Value)],
    actual_files: &BTreeMap<String, Value>,
) -> Result<(), Vec<String>> {
    let mut diffs = Vec::new();
    let expected_names: std::collections::BTreeSet<&str> =
        expected.iter().map(|(name, _)| *name).collect();

    for name in actual_files.keys() {
        if !expected_names.contains(name.as_str()) {
            diffs.push(format!("发现未登记的多余 Schema 文件：{name}"));
        }
    }

    for (name, expected_val) in expected {
        match actual_files.get(*name) {
            None => diffs.push(format!("缺少协议 Schema 文件：protocol/plugin/v1/{name}")),
            Some(actual_val) => {
                let lhs = canonicalize(expected_val);
                let rhs = canonicalize(actual_val);
                if lhs != rhs {
                    diffs.push(format!(
                        "Rust 类型与 protocol/plugin/v1/{name} 不一致！请核对 02-插件协议.md 并同步更新 Schema 或类型定义。"
                    ));
                }
            }
        }
    }

    if diffs.is_empty() {
        Ok(())
    } else {
        Err(diffs)
    }
}

#[test]
fn protocol_v1_schemas_match_rust_types_exactly() {
    let dir = schema_dir();
    let expected = protocol_schemas();

    if std::env::var("MYRIAD_UPDATE_PLUGIN_SCHEMAS").as_deref() == Ok("1") {
        std::fs::create_dir_all(&dir).unwrap();
        for (name, schema) in &expected {
            let pretty = serde_json::to_string_pretty(&canonicalize(schema)).unwrap();
            std::fs::write(dir.join(name), format!("{pretty}\n")).unwrap();
        }
    }

    assert!(dir.is_dir(), "协议目录 {} 不存在", dir.display());

    let mut actual_files = BTreeMap::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) == Some("json") {
            let filename = entry.file_name().to_string_lossy().to_string();
            let raw = std::fs::read_to_string(&path).unwrap();
            let parsed: Value = serde_json::from_str(&raw)
                .unwrap_or_else(|e| panic!("{} 不是合法 JSON：{e}", path.display()));
            // 每个 Schema 文件都必须声明 Draft 2020-12、$id 和 title
            assert_eq!(
                parsed.get("$schema").and_then(Value::as_str),
                Some("https://json-schema.org/draft/2020-12/schema"),
                "{filename} 必须使用 JSON Schema Draft 2020-12"
            );
            assert!(
                parsed
                    .get("$id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.ends_with(&filename)),
                "{filename} 必须声明匹配的 $id"
            );
            assert!(
                parsed
                    .get("title")
                    .and_then(Value::as_str)
                    .is_some_and(|t| !t.trim().is_empty()),
                "{filename} 必须声明非空 title"
            );
            actual_files.insert(filename, parsed);
        }
    }

    if let Err(diffs) = check_schema_parity(&expected, &actual_files) {
        panic!(
            "插件协议 v1 Schema 与 Rust 类型比对失败：\n{}",
            diffs.join("\n")
        );
    }

    // 反向验证：任意篡改 Schema 中的某个字段，比对器必须报错（验收标准：Schema 和类型不一致时测试失败）。
    let mut mutated = actual_files.clone();
    mutated
        .get_mut("hook.schema.json")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .insert("title".into(), Value::String("DRIFTED".into()));
    assert!(
        check_schema_parity(&expected, &mutated).is_err(),
        "篡改 Schema 后比对测试必须失败"
    );

    let mut missing = actual_files;
    missing.remove("manifest.schema.json");
    assert!(
        check_schema_parity(&expected, &missing).is_err(),
        "缺失 Schema 文件后比对测试必须失败"
    );
}

#[test]
fn doc_02_json_examples_deserialize_and_round_trip() {
    // 3.1 initialize 请求与响应（原文示例）
    let init_req: JsonRpcRequest = serde_json::from_value(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": methods::INITIALIZE,
        "params": {
            "protocol": "1.0",
            "host": { "name": "myriad", "version": "1.2.0" },
            "capabilities": {
                "host/notify": {},
                "host/artifact": {},
                "host/trace": { "read": false },
                "card": { "kinds": ["markdown", "table", "kv", "progress", "image"] }
            },
            "config": { "lint_command": "cargo fmt --check" },
            "data_dir": "/tmp/plugins/git-helper/data",
            "locale": "zh-CN"
        }
    }))
    .unwrap();
    let init_params: InitializeParams = serde_json::from_value(init_req.params.unwrap()).unwrap();
    assert_eq!(init_params.protocol, "1.0");
    assert_eq!(init_params.host.name, "myriad");
    assert_eq!(
        init_params.capabilities.card.as_ref().unwrap().kinds,
        vec![
            CardKind::Markdown,
            CardKind::Table,
            CardKind::Kv,
            CardKind::Progress,
            CardKind::Image
        ]
    );

    let init_resp: JsonRpcResponse = serde_json::from_value(json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "protocol": "1.0",
            "plugin": { "name": "git-helper", "version": "1.3.0" },
            "capabilities": {
                "hook": { "events": ["post_tool_use", "task_end"] },
                "observer": {}
            }
        }
    }))
    .unwrap();
    let init_result: InitializeResult = serde_json::from_value(init_resp.result.unwrap()).unwrap();
    assert_eq!(init_result.plugin.name, "git-helper");
    assert_eq!(
        init_result.capabilities.hook.as_ref().unwrap().events,
        vec![HookEvent::PostToolUse, HookEvent::TaskEnd]
    );

    // 3.2 $/cancel & $/progress
    let cancel_notif: JsonRpcNotification = serde_json::from_value(json!({
        "jsonrpc": "2.0",
        "method": methods::CANCEL,
        "params": { "id": 7 }
    }))
    .unwrap();
    let cancel: CancelNotification = serde_json::from_value(cancel_notif.params.unwrap()).unwrap();
    assert_eq!(cancel.id, sa_protocol::plugin::JsonRpcId::Number(7));

    let progress: ProgressNotification = serde_json::from_value(json!({
        "id": "req_1",
        "data": { "delta": { "text": "hello" } }
    }))
    .unwrap();
    let model_prog: ModelProgressData = serde_json::from_value(progress.data).unwrap();
    assert_eq!(model_prog.delta.text.as_deref(), Some("hello"));

    // 4.1 hook/run
    let hook_in: HookRunParams = serde_json::from_value(json!({
        "event": "pre_tool_use",
        "room": "r_1",
        "bot": "b_2",
        "task": "t_3",
        "tool": "shell",
        "input": { "command": "git push" }
    }))
    .unwrap();
    assert_eq!(hook_in.event, HookEvent::PreToolUse);
    let hook_out: HookRunResult = serde_json::from_value(json!({
        "decision": "allow",
        "message": "可选，附给模型的话"
    }))
    .unwrap();
    assert_eq!(hook_out.decision, HookDecision::Allow);

    // 4.2 observer/judge
    let obs_in: ObserverJudgeParams = serde_json::from_value(json!({
        "node": "n_9",
        "goal": "修复并补测试",
        "check": "cargo test -p sa-engine handoffs",
        "objective": {
            "verdict": "success",
            "exit_code": 0,
            "tests": { "passed": 41, "failed": 0 }
        },
        "diff": { "artifact": "a_77" },
        "trace": { "artifact": "a_78" }
    }))
    .unwrap();
    assert_eq!(obs_in.objective.tests.unwrap().passed, 41);
    let obs_out: ObserverJudgeResult = serde_json::from_value(json!({
        "verdict": "partial",
        "signatures": [{ "code": "F-SCOPE", "detail": "改了 Cargo.lock" }],
        "score": 0.7,
        "notes": "测试过了，但顺手升级了依赖"
    }))
    .unwrap();
    assert_eq!(obs_out.verdict, ObserverVerdict::Partial);

    // 4.3 channel/*
    let ch_send: ChannelSendParams = serde_json::from_value(json!({
        "conversation": "tg:123",
        "text": "部署完成",
        "cards": []
    }))
    .unwrap();
    assert_eq!(ch_send.conversation, "tg:123");
    let ch_sent: ChannelSendResult =
        serde_json::from_value(json!({ "message_id": "m_1" })).unwrap();
    assert_eq!(ch_sent.message_id, "m_1");
    let ch_recv: ChannelReceiveNotification = serde_json::from_value(json!({
        "conversation": "tg:123",
        "sender": { "id": "u_1", "name": "Alice" },
        "text": "帮我修一下测试",
        "attachments": [{ "artifact": "a_99" }]
    }))
    .unwrap();
    assert_eq!(ch_recv.attachments.len(), 1);
    let ch_status: ChannelStatusResult = serde_json::from_value(json!({
        "state": "connected",
        "detail": "ok"
    }))
    .unwrap();
    assert_eq!(ch_status.state, ChannelConnectionState::Connected);

    // 4.4 model/*
    let model_list: ModelListResult = serde_json::from_value(json!({
        "models": [{ "id": "deepseek-chat", "context": 128000, "tools": true, "vision": false }]
    }))
    .unwrap();
    assert_eq!(model_list.models[0].context, 128000);
    let model_req: ModelCompleteParams = serde_json::from_value(json!({
        "model": "deepseek-chat",
        "messages": [
            { "role": "system", "content": "你是助手" },
            { "role": "user", "content": "你好" }
        ],
        "tools": [{ "name": "read", "description": "读文件", "parameters": { "type": "object" } }],
        "max_tokens": 4096,
        "thinking": true
    }))
    .unwrap();
    assert_eq!(model_req.messages.len(), 2);
    let model_res: ModelCompleteResult = serde_json::from_value(json!({
        "text": "你好！",
        "stop": "end_turn",
        "usage": { "input": 120, "cached_input": 80, "cache_write": 0, "output": 16 }
    }))
    .unwrap();
    assert_eq!(model_res.usage.cached_input, 80);

    // 4.5 memory/*
    let mem_put: MemoryPutParams = serde_json::from_value(json!({
        "kind": "strategy",
        "id": "exp_1",
        "text": "先跑单测再改接口",
        "meta": { "score": 0.9 }
    }))
    .unwrap();
    assert_eq!(mem_put.kind, MemoryKind::Strategy);
    let mem_q: MemoryQueryParams = serde_json::from_value(json!({
        "text": "测试失败",
        "kind": "strategy",
        "k": 8,
        "filter": {}
    }))
    .unwrap();
    assert_eq!(mem_q.k, 8);
    let mem_res: MemoryQueryResult = serde_json::from_value(json!({
        "items": [{ "id": "exp_1", "text": "先跑单测", "score": 0.92, "meta": {} }]
    }))
    .unwrap();
    assert_eq!(mem_res.items.len(), 1);
    let mem_del: MemoryDeleteParams = serde_json::from_value(json!({ "id": "exp_1" })).unwrap();
    assert_eq!(mem_del.id, "exp_1");

    // 4.6 card/*
    let card_show: CardShowParams = serde_json::from_value(json!({
        "room": "r_1",
        "kind": "table",
        "title": "检查结果",
        "data": { "rows": [] }
    }))
    .unwrap();
    assert_eq!(card_show.kind, CardKind::Table);
    let card_res: CardShowResult = serde_json::from_value(json!({ "card": "c_1" })).unwrap();
    assert_eq!(card_res.card, "c_1");
    let card_upd: CardUpdateParams = serde_json::from_value(json!({
        "card": "c_1",
        "data": { "rows": [["ok"]] }
    }))
    .unwrap();
    assert_eq!(card_upd.card, "c_1");

    // 4.7 host/* & 7.3 artifact handle
    let _: HostNotifyParams = serde_json::from_value(json!({ "message": "同步完毕" })).unwrap();
    let _: HostArtifactGetParams =
        serde_json::from_value(json!({ "artifact": "a_77", "offset": 0, "limit": 65536 })).unwrap();
    let _: HostArtifactPutParams = serde_json::from_value(
        json!({ "content": "hello", "encoding": "utf8", "mime": "text/plain" }),
    )
    .unwrap();
    let _: HostTraceQueryParams =
        serde_json::from_value(json!({ "failure_code": "F-TEST", "limit": 20 })).unwrap();
    let _: HostConfigGetParams = serde_json::from_value(json!({})).unwrap();
    let handle: ArtifactHandle = serde_json::from_value(json!({
        "artifact": "a_77",
        "size": 1048576,
        "mime": "text/plain"
    }))
    .unwrap();
    assert_eq!(handle.size, Some(1048576));

    // 5 错误码含 retry_after_ms
    let err_resp: JsonRpcResponse = serde_json::from_value(json!({
        "jsonrpc": "2.0",
        "id": 9,
        "error": {
            "code": error_code::TIMEOUT,
            "message": "插件响应超时",
            "data": { "retry_after_ms": 1000 }
        }
    }))
    .unwrap();
    assert_eq!(
        err_resp.error.unwrap().data.unwrap().retry_after_ms,
        Some(1000)
    );
}

#[test]
fn doc_02_manifest_and_plugins_lock_toml_parse_and_validate() {
    let manifest_toml = r#"
[plugin]
name = "git-helper"
version = "1.3.0"
description = "提交前自动检查和整理 Git 改动"
authors = ["liziji555"]
license = "MIT"
homepage = "https://github.com/liziji555/myriad"
origin = "human"

[requires]
protocol = "^1.0"
myriad = ">=1.2"
services = ["memory"]

[provides]
tools = { command = ["./bin/git-helper", "mcp"] }
hooks = { command = ["./bin/git-helper", "hook"], events = ["post_tool_use"], priority = 50 }
observer = { command = ["./bin/git-helper", "observe"] }
skills = "skills/"
prompts = "prompts/"
strategies = "strategies.toml"
harness = { command = ["my-agent", "acp"], protocol = "acp" }

[permissions]
read = ["workdir"]
write = ["workdir"]
exec = true
network = ["api.github.com"]
secrets = ["GITHUB_TOKEN"]
trace = { read = false }

[limits]
memory_mb = 512
timeout_secs = 60
max_processes = 16

[config]
lint_command = { type = "string", default = "cargo fmt --check", label = "检查命令" }
"#;
    let manifest: PluginManifest = toml::from_str(manifest_toml).unwrap();
    assert_eq!(manifest.validate(), Ok(()));
    assert_eq!(manifest.plugin.name, "git-helper");
    assert_eq!(manifest.provides.hooks.as_ref().unwrap().priority, Some(50));

    // 校验非法清单会被静态拒绝
    let mut bad = manifest.clone();
    bad.plugin.name = "Invalid_Name".into();
    bad.plugin.version = "01.2.3".into();
    bad.requires.protocol = "not-a-version".into();
    bad.provides.skills = Some("../escape".into());
    bad.permissions.secrets = vec!["ghp_secret_value_not_env".into()];
    bad.limits.memory_mb = Some(0);
    let errs = bad.validate().unwrap_err();
    assert!(errs.len() >= 6, "应检出全部 6 处违规，实际: {errs:?}");

    assert!(sa_protocol::plugin::protocol_req_matches("^1.0", 1, 0));
    assert!(sa_protocol::plugin::protocol_req_matches("^1.0", 1, 3));
    assert!(!sa_protocol::plugin::protocol_req_matches("^1.0", 2, 0));
    assert!(!sa_protocol::plugin::protocol_req_matches("^1.2", 1, 0));
    assert!(sa_protocol::plugin::protocol_req_matches("=1.0", 1, 0));
    assert!(!sa_protocol::plugin::protocol_req_matches("=1.0", 1, 1));
    assert!(sa_protocol::plugin::protocol_req_matches(">=1.0", 2, 0));

    // 7.2 plugins.lock
    let lock_toml = r#"
[[plugin]]
name = "git-helper"
version = "1.3.0"
source = "git+https://github.com/liziji555/git-helper#v1.3.0"
sha256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
enabled = true
config = { lint_command = "cargo fmt --check" }
"#;
    let lock: PluginsLock = toml::from_str(lock_toml).unwrap();
    assert_eq!(lock.plugin.len(), 1);
    assert!(lock.plugin[0].enabled);
}

#[test]
fn forward_compatibility_ignores_unknown_fields_capabilities_and_enum_values() {
    // 02 第 8.1 节：收到不认识的字段、能力、枚举值必须忽略，不能报错（枚举值按「其他」处理）。
    let init_res: InitializeResult = serde_json::from_value(json!({
        "protocol": "1.4",
        "plugin": { "name": "future-plugin", "version": "2.0.0", "future_meta": true },
        "capabilities": {
            "hook": { "events": ["pre_tool_use", "future_v1_4_event"], "batch": true },
            "future_capability_v1_4": { "enabled": true }
        },
        "unknown_top_level": 42
    }))
    .unwrap();
    assert_eq!(
        init_res.capabilities.hook.as_ref().unwrap().events,
        vec![HookEvent::PreToolUse, HookEvent::Other]
    );
    assert!(init_res
        .capabilities
        .extra
        .contains_key("future_capability_v1_4"));

    let hook_out: HookRunResult = serde_json::from_value(json!({
        "decision": "defer_to_human",
        "extra_hint": "v1.2"
    }))
    .unwrap();
    assert_eq!(hook_out.decision, HookDecision::Other);

    let obs_out: ObserverJudgeResult = serde_json::from_value(json!({
        "verdict": "inconclusive",
        "future_metric": 0.99
    }))
    .unwrap();
    assert_eq!(obs_out.verdict, ObserverVerdict::Other);

    let card: CardShowParams = serde_json::from_value(json!({
        "kind": "chart_3d",
        "title": "未来卡片",
        "data": {}
    }))
    .unwrap();
    assert_eq!(card.kind, CardKind::Other);
}
