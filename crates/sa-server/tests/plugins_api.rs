//! P2-7 插件 HTTP 管理接口端到端测试（docs/框架/05-接口.md 第 3 节）：
//! 覆盖两阶段权限预检安装、配置修改、启停、重启、版本切换（含升级新增权限告警）、日志查看、
//! 卸载保留/清理数据目录与 `plugin.updated` 事件落库。

use axum::body::Body;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE};
use axum::http::{Request, Response, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use sa_engine::Engine;
use sa_llm::MockProvider;
use sa_orchestrator::{Orchestrator, ResolvedModel, Settings, SingleModel};
use sa_protocol::{
    EventKind, PluginApiState, PluginInstallPreview, PluginLogsResponse, PluginSummary,
    PluginUpdatedEvent,
};
use sa_server::{router, AppState};
use sa_store::Store;
use sa_tools::Fence;
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

const TOKEN: &str = "plugin-api-test-token";

fn build_app(tmp: &Path) -> (Router, Arc<Engine>, Arc<Orchestrator>) {
    let engine = Arc::new(Engine::new(Store::open_in_memory().unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    std::fs::create_dir_all(tmp.join("work")).unwrap();
    let models = SingleModel(ResolvedModel {
        provider: Arc::new(MockProvider::demo().with_chunk_delay(Duration::from_millis(2))),
        model: "mock".into(),
        thinking: None,
        context_window: None,
    });
    let settings = Settings {
        sessions_dir: tmp.join("sessions"),
        fence: Fence::new(&tmp.join("work"), &[]).unwrap(),
        prompt: None,
        max_steps: 4,
        max_parallel_bots: 2,
        max_parallel_harness: sa_orchestrator::DEFAULT_MAX_PARALLEL_HARNESS,
        allow_private_network: false,
        approval_timeout: Duration::from_secs(60),
        work_dir: tmp.join("tasks"),
        github: None,
        budget: Default::default(),
        watchdog: Default::default(),
        routines: Default::default(),
    };
    let orchestrator = Arc::new(Orchestrator::new(
        engine.clone(),
        Arc::new(models),
        settings,
    ));
    let state = AppState::new(engine.clone(), orchestrator.clone(), TOKEN);
    (router(state), engine, orchestrator)
}

fn req_json(method: &str, path: &str, body: Option<serde_json::Value>) -> Request<Body> {
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header(AUTHORIZATION, format!("Bearer {TOKEN}"));
    if let Some(val) = body {
        b = b.header(CONTENT_TYPE, "application/json");
        b.body(Body::from(val.to_string())).unwrap()
    } else {
        b.body(Body::empty()).unwrap()
    }
}

async fn read_json<T: serde::de::DeserializeOwned>(resp: Response<Body>) -> T {
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes)
        .unwrap_or_else(|e| panic!("JSON 解析失败 ({e})：{}", String::from_utf8_lossy(&bytes)))
}

fn write_skill_plugin(dir: &Path, name: &str, version: &str, extra_exec: bool) {
    std::fs::create_dir_all(dir.join("skills/guide")).unwrap();
    let exec_line = if extra_exec {
        "exec = true\nnetwork = [\"api.example.com\"]"
    } else {
        "exec = false\nnetwork = false"
    };
    std::fs::write(
        dir.join("myriad-plugin.toml"),
        format!(
            r#"[plugin]
name = "{name}"
version = "{version}"
description = "测试技能插件 {version}"
authors = ["Myriad"]

[requires]
protocol = "^1.0"

[provides]
skills = "skills/"

[permissions]
read = ["data"]
write = []
{exec_line}
secrets = []
trace = {{ read = false }}

[config]
greeting = {{ type = "string", default = "hi", label = "问候语" }}
max_items = {{ type = "integer", default = 10, label = "条目上限" }}
"#
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("skills/guide/SKILL.md"),
        format!("---\nname: {name}-guide\ndescription: 版本 {version}\n---\n正文 {version}\n"),
    )
    .unwrap();
}

#[tokio::test]
async fn plugin_http_full_lifecycle_preview_confirm_version_config_logs_and_remove() {
    let tmp = tempfile::tempdir().unwrap();
    let (app, engine, orchestrator) = build_app(tmp.path());

    let src_v1 = tmp.path().join("src-v1");
    let src_v2 = tmp.path().join("src-v2");
    write_skill_plugin(&src_v1, "demo-kit", "1.0.0", false);
    write_skill_plugin(&src_v2, "demo-kit", "1.1.0", true);

    let cursor_before = engine.event_head();

    // 1. 预检安装 v1.0.0：返回权限清单与 SHA-256，但尚未落盘生效
    let resp = app
        .clone()
        .oneshot(req_json(
            "POST",
            "/api/plugins",
            Some(json!({ "source": src_v1.to_string_lossy() })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let preview: PluginInstallPreview = read_json(resp).await;
    assert_eq!(preview.name, "demo-kit");
    assert_eq!(preview.version, "1.0.0");
    assert!(!preview.already_installed);
    assert!(preview.new_permissions.is_empty());
    assert_eq!(preview.permissions.enforcement, "declared_only");
    assert_eq!(preview.sha256.len(), 64);

    // 确认前列表里还没有它
    let list_before: Vec<PluginSummary> = read_json(
        app.clone()
            .oneshot(req_json("GET", "/api/plugins", None))
            .await
            .unwrap(),
    )
    .await;
    assert!(!list_before.iter().any(|p| p.name == "demo-kit"));

    // 2. 确认权限并安装启用
    let resp = app
        .clone()
        .oneshot(req_json(
            "POST",
            "/api/plugins/demo-kit/confirm",
            Some(json!({ "install_id": preview.install_id, "enable": true })),
        ))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    let installed: PluginSummary = read_json(resp).await;
    assert_eq!(installed.name, "demo-kit");
    assert_eq!(installed.version, "1.0.0");
    assert_eq!(installed.state, PluginApiState::Running);
    assert!(installed.capabilities.contains(&"skills".to_string()));
    assert_eq!(installed.installed_versions, vec!["1.0.0"]);

    // 确认 data/ 目录存在，放一个持久化数据文件用于后续验证 keep_data=true
    let data_marker = orchestrator
        .plugin_host()
        .plugins_dir()
        .join("demo-kit/data/user-note.txt");
    std::fs::write(&data_marker, "keep-me").unwrap();

    // 3. 修改配置（合法配置成功；类型不匹配返回 400）
    let bad_cfg = app
        .clone()
        .oneshot(req_json(
            "PUT",
            "/api/plugins/demo-kit/config",
            Some(json!({ "config": { "max_items": "not-an-int" } })),
        ))
        .await
        .unwrap();
    assert_eq!(bad_cfg.status(), StatusCode::BAD_REQUEST);

    let good_cfg = app
        .clone()
        .oneshot(req_json(
            "PUT",
            "/api/plugins/demo-kit/config",
            Some(json!({ "config": { "greeting": "你好", "max_items": 25 } })),
        ))
        .await
        .unwrap();
    assert_eq!(good_cfg.status(), StatusCode::OK);
    let updated: PluginSummary = read_json(good_cfg).await;
    assert_eq!(updated.config["greeting"], json!("你好"));
    assert_eq!(updated.config["max_items"], json!(25));

    // 4. 停用、重新启用、重启、查看日志
    let dis: PluginSummary = read_json(
        app.clone()
            .oneshot(req_json("POST", "/api/plugins/demo-kit/disable", None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(dis.state, PluginApiState::Disabled);

    let en: PluginSummary = read_json(
        app.clone()
            .oneshot(req_json(
                "POST",
                "/api/plugins/demo-kit/enable",
                Some(json!({})),
            ))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(en.state, PluginApiState::Running);

    let restarted: PluginSummary = read_json(
        app.clone()
            .oneshot(req_json("POST", "/api/plugins/demo-kit/restart", None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(restarted.state, PluginApiState::Running);

    let logs: PluginLogsResponse = read_json(
        app.clone()
            .oneshot(req_json("GET", "/api/plugins/demo-kit/logs", None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(logs.name, "demo-kit");

    // 5. 预检升级 v1.1.0（新增 exec 与 network 权限）：必须高亮 new_permissions
    let up_preview: PluginInstallPreview = read_json(
        app.clone()
            .oneshot(req_json(
                "POST",
                "/api/plugins",
                Some(json!({ "source": src_v2.to_string_lossy() })),
            ))
            .await
            .unwrap(),
    )
    .await;
    assert!(up_preview.already_installed);
    assert!(
        up_preview.new_permissions.len() >= 2,
        "升级新增 exec/network 必须提示：{:?}",
        up_preview.new_permissions
    );

    let up_done: PluginSummary = read_json(
        app.clone()
            .oneshot(req_json(
                "POST",
                "/api/plugins/demo-kit/confirm",
                Some(json!({ "install_id": up_preview.install_id, "enable": true })),
            ))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(up_done.version, "1.1.0");
    assert_eq!(up_done.installed_versions, vec!["1.1.0", "1.0.0"]);

    // 6. 版本切换：从 1.1.0 切回 1.0.0
    let switched: PluginSummary = read_json(
        app.clone()
            .oneshot(req_json(
                "POST",
                "/api/plugins/demo-kit/version",
                Some(json!({ "version": "1.0.0" })),
            ))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(switched.version, "1.0.0");
    assert_eq!(switched.state, PluginApiState::Running);

    // 7. 卸载并保留数据目录（keep_data=true）
    let del_resp = app
        .clone()
        .oneshot(req_json(
            "DELETE",
            "/api/plugins/demo-kit?keep_data=true",
            None,
        ))
        .await
        .unwrap();
    assert_eq!(del_resp.status(), StatusCode::NO_CONTENT);
    assert!(data_marker.exists(), "keep_data=true 时必须保留 data/ 目录");

    // 8. 事件流中记录了 plugin.updated（含安装、切换版本与卸载 removed=true）
    let events = engine.events_after(cursor_before, 100).unwrap();
    let plugin_events: Vec<PluginUpdatedEvent> = events
        .into_iter()
        .filter(|e| e.kind == EventKind::PluginUpdated)
        .map(|e| serde_json::from_value(e.payload).unwrap())
        .collect();
    assert!(
        plugin_events
            .iter()
            .any(|e| e.name == "demo-kit" && !e.removed && e.version == "1.0.0"),
        "应记录安装/切换事件：{plugin_events:?}"
    );
    assert!(
        plugin_events
            .iter()
            .any(|e| e.name == "demo-kit" && e.removed),
        "应记录卸载事件：{plugin_events:?}"
    );

    orchestrator.plugin_host().shutdown_all().await;
}

#[tokio::test]
async fn plugin_http_rejects_bad_sha256_and_remote_git_without_sha256() {
    let tmp = tempfile::tempdir().unwrap();
    let (app, _engine, _orch) = build_app(tmp.path());

    let src = tmp.path().join("src");
    write_skill_plugin(&src, "check-sha", "1.0.0", false);

    // 错误 SHA-256 必须被拒
    let bad_sha = app
        .clone()
        .oneshot(req_json(
            "POST",
            "/api/plugins",
            Some(json!({
                "source": src.to_string_lossy(),
                "sha256": "0000000000000000000000000000000000000000000000000000000000000000"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(bad_sha.status(), StatusCode::BAD_REQUEST);

    // 远程 git+https 不带 sha256 必须被拒（总纲 §5.3）
    let no_sha_git = app
        .clone()
        .oneshot(req_json(
            "POST",
            "/api/plugins",
            Some(json!({ "source": "git+https://github.com/example/plugin.git#v1.0.0" })),
        ))
        .await
        .unwrap();
    assert_eq!(no_sha_git.status(), StatusCode::BAD_REQUEST);

    // 不存在的插件查询日志返回 404
    let missing_logs = app
        .clone()
        .oneshot(req_json("GET", "/api/plugins/no-such-plugin/logs", None))
        .await
        .unwrap();
    assert_eq!(missing_logs.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn plugin_http_merge_config_preserves_hidden_keys_and_my_skills_re_enables() {
    let tmp = tempfile::tempdir().unwrap();
    let (app, _engine, orchestrator) = build_app(tmp.path());

    // 1. 注册内置 my-skills，停用后再重新启用应无缝恢复
    let skills_dir = tmp.path().join("my-skills");
    std::fs::create_dir_all(skills_dir.join("ops")).unwrap();
    std::fs::write(
        skills_dir.join("ops/SKILL.md"),
        "---\nname: 运维\ndescription: 内置运维技能\n---\n正文\n",
    )
    .unwrap();
    orchestrator.use_skills(skills_dir);

    let dis: PluginSummary = read_json(
        app.clone()
            .oneshot(req_json("POST", "/api/plugins/my-skills/disable", None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(dis.state, PluginApiState::Disabled);
    assert!(orchestrator.plugin_host().load_skills().skills.is_empty());

    let re_en: PluginSummary = read_json(
        app.clone()
            .oneshot(req_json(
                "POST",
                "/api/plugins/my-skills/enable",
                Some(json!({})),
            ))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(re_en.state, PluginApiState::Running);
    assert_eq!(orchestrator.plugin_host().load_skills().skills.len(), 1);

    // 停用 my-skills 后通过 restart 接口恢复，技能也必须重新可用
    let dis2: PluginSummary = read_json(
        app.clone()
            .oneshot(req_json("POST", "/api/plugins/my-skills/disable", None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(dis2.state, PluginApiState::Disabled);
    assert!(orchestrator.plugin_host().load_skills().skills.is_empty());

    let restarted_skills: PluginSummary = read_json(
        app.clone()
            .oneshot(req_json("POST", "/api/plugins/my-skills/restart", None))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(restarted_skills.state, PluginApiState::Running);
    assert_eq!(orchestrator.plugin_host().load_skills().skills.len(), 1);

    // 2. merge=true 增量保存配置必须保留表单未展示的自定义键与并发写入的字段
    let src = tmp.path().join("src-merge");
    write_skill_plugin(&src, "merge-kit", "1.0.0", false);
    let preview: PluginInstallPreview = read_json(
        app.clone()
            .oneshot(req_json(
                "POST",
                "/api/plugins",
                Some(json!({ "source": src.to_string_lossy() })),
            ))
            .await
            .unwrap(),
    )
    .await;
    let _: PluginSummary = read_json(
        app.clone()
            .oneshot(req_json(
                "POST",
                "/api/plugins/merge-kit/confirm",
                Some(json!({ "install_id": preview.install_id, "enable": true })),
            ))
            .await
            .unwrap(),
    )
    .await;

    // 先通过全量写入模拟 CLI 设置隐藏键 custom_endpoint 与 max_items
    let _: PluginSummary = read_json(
        app.clone()
            .oneshot(req_json(
                "PUT",
                "/api/plugins/merge-kit/config",
                Some(json!({
                    "config": { "custom_endpoint": "https://internal.example", "max_items": 42, "greeting": "old" }
                })),
            ))
            .await
            .unwrap(),
    )
    .await;

    // 再以 merge=true 仅更新 greeting 并清除 max_items：custom_endpoint 必须完好保留
    let merged: PluginSummary = read_json(
        app.clone()
            .oneshot(req_json(
                "PUT",
                "/api/plugins/merge-kit/config",
                Some(json!({
                    "config": { "greeting": "new" },
                    "merge": true,
                    "unset": ["max_items"]
                })),
            ))
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(merged.config["greeting"], json!("new"));
    assert_eq!(
        merged.config["custom_endpoint"],
        json!("https://internal.example")
    );
    assert!(merged.config.get("max_items").is_none());

    orchestrator.plugin_host().shutdown_all().await;
}

#[tokio::test]
async fn plugin_http_retains_crash_diagnostic_logs_after_process_exit() {
    let tmp = tempfile::tempdir().unwrap();
    let (app, _engine, orchestrator) = build_app(tmp.path());

    // 安装冻结 v1.0 化石插件并触发一次受控崩溃，验证退出后通过 /logs 仍能看到崩溃前 stderr 与宿主诊断日志
    let fossil_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("protocol/plugin/fossils/1.0")
        .canonicalize()
        .unwrap();
    let preview: PluginInstallPreview = read_json(
        app.clone()
            .oneshot(req_json(
                "POST",
                "/api/plugins",
                Some(json!({ "source": fossil_dir.to_string_lossy() })),
            ))
            .await
            .unwrap(),
    )
    .await;
    let _: PluginSummary = read_json(
        app.clone()
            .oneshot(req_json(
                "POST",
                "/api/plugins/fossil-v1-0/confirm",
                Some(json!({ "install_id": preview.install_id, "enable": true })),
            ))
            .await
            .unwrap(),
    )
    .await;

    // 触发插件进程崩溃退出（fossil plugin.mjs 在退出前写 stderr: "simulated crash triggered via channel/send"）
    let _ = orchestrator
        .plugin_host()
        .call_plugin(
            "fossil-v1-0",
            "channel",
            sa_protocol::plugin::methods::CHANNEL_SEND,
            json!({ "conversation": "fault:crash", "text": "boom", "cards": [] }),
            Duration::from_secs(5),
            Default::default(),
        )
        .await;

    // 稍等 on_unhealthy 完成归档后，通过 HTTP 读取日志必须包含崩溃诊断或 stderr
    let mut found_diag = false;
    for _ in 0..30 {
        let resp = app
            .clone()
            .oneshot(req_json("GET", "/api/plugins/fossil-v1-0/logs", None))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let logs: PluginLogsResponse = read_json(resp).await;
        if logs
            .lines
            .iter()
            .any(|l| l.contains("simulated crash") || l.contains("宿主诊断"))
        {
            found_diag = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        found_diag,
        "插件崩溃退出后 GET /api/plugins/{{name}}/logs 仍应保留致命 stderr 与宿主诊断日志"
    );

    orchestrator.plugin_host().shutdown_all().await;
}
