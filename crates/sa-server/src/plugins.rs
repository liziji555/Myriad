//! 插件管理 HTTP 接口（docs/框架/05-接口.md 第 3 节、P2-7）：
//!
//! - `GET    /api/plugins`                       列出全部插件与实时状态
//! - `POST   /api/plugins`                       预检来源、解析清单与权限并校验 SHA-256
//! - `POST   /api/plugins/{name}/confirm`        确认权限后安装（默认自动启用）
//! - `POST   /api/plugins/{name}/enable`         启用插件（可选指定版本）
//! - `POST   /api/plugins/{name}/disable`        停用插件并倒序撤销全部注册能力
//! - `POST   /api/plugins/{name}/version`        切换已安装版本
//! - `POST   /api/plugins/{name}/restart`        手动重启（熔断恢复）
//! - `PUT    /api/plugins/{name}/config`         修改配置并热生效
//! - `GET    /api/plugins/{name}/logs`           读取插件 stderr 与宿主诊断日志
//! - `DELETE /api/plugins/{name}?keep_data=true` 卸载插件（默认保留 data/）

use crate::error::AppError;
use crate::routes::blocking;
use crate::AppState;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use sa_engine::Audit;
use sa_plugin::{api_state, PluginStatus};
use sa_protocol::{
    ConfirmPluginInstallRequest, EnablePluginRequest, PluginApiState, PluginInstallPreview,
    PluginLogsResponse, PluginSummary, PluginUpdatedEvent, PreparePluginInstallRequest,
    SwitchPluginVersionRequest, UpdatePluginConfigRequest,
};
use serde::Deserialize;
use std::collections::BTreeMap;

/// 列出全部插件（标准 v1.0 插件 + 内置兼容插件）与实时状态、权限、可用版本及配置。
pub async fn list_plugins(
    State(state): State<AppState>,
) -> Result<Json<Vec<PluginSummary>>, AppError> {
    let host = state.orchestrator.plugin_host().clone();
    let list = tokio::task::spawn_blocking(move || host.summaries())
        .await
        .map_err(AppError::internal)?;
    Ok(Json(list))
}

/// 预检插件来源（本地目录或带 sha256 的 `git+https://`）：解析清单、校验 SHA-256 并返回权限清单供确认。
pub async fn prepare_install(
    State(state): State<AppState>,
    body: Result<Json<PreparePluginInstallRequest>, JsonRejection>,
) -> Result<Json<PluginInstallPreview>, AppError> {
    let Json(req) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let host = state.orchestrator.plugin_host();
    let preview = state.plugin_installer.prepare(host, &req).await?;
    Ok(Json(preview))
}

/// 确认权限后正式安装并按需启用插件。
pub async fn confirm_install(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Result<Json<ConfirmPluginInstallRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<PluginSummary>), AppError> {
    let Json(req) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let host = state.orchestrator.plugin_host();
    let summary = state.plugin_installer.confirm(host, &name, &req).await?;
    state.orchestrator.evict_harness_pools();
    audit_and_emit(
        &state,
        "plugin.installed",
        format!("安装了插件「{}@{}」", summary.name, summary.version),
        PluginUpdatedEvent {
            name: summary.name.clone(),
            version: summary.version.clone(),
            state: summary.state,
            detail: summary.detail.clone(),
            removed: false,
        },
    )
    .await;
    Ok((StatusCode::CREATED, Json(summary)))
}

/// 启用已安装插件（请求体可选 `{ "version": "…" }`）。
pub async fn enable_plugin(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Option<Json<EnablePluginRequest>>,
) -> Result<Json<PluginSummary>, AppError> {
    let version = body.and_then(|Json(b)| b.version);
    let host = state.orchestrator.plugin_host();
    let st = if sa_plugin::is_reserved_builtin_plugin(&name) {
        host.restore_builtin(&name, version.as_deref()).await?
    } else {
        host.enable(&name, version.as_deref()).await?
    };
    state.orchestrator.evict_harness_pools();
    let summary = fetch_summary(&state, &name, &st).await?;
    audit_and_emit(
        &state,
        "plugin.enabled",
        format!("启用了插件「{}@{}」", summary.name, summary.version),
        event_from_summary(&summary, false),
    )
    .await;
    Ok(Json(summary))
}

/// 停用插件并倒序撤销其注册的全部能力。
pub async fn disable_plugin(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<PluginSummary>, AppError> {
    let host = state.orchestrator.plugin_host();
    if host.summary(&name).is_none() {
        return Err(AppError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("没有叫「{name}」的插件"),
        ));
    }
    host.disable(&name).await?;
    state.orchestrator.evict_harness_pools();
    let summary = host.summary(&name).unwrap_or_else(|| PluginSummary {
        name: name.clone(),
        version: String::new(),
        description: String::new(),
        origin: "human".into(),
        builtin: sa_plugin::is_reserved_builtin_plugin(&name),
        state: PluginApiState::Disabled,
        capabilities: vec![],
        detail: "已停用".into(),
        installed_versions: host.installed_versions(&name),
        permissions: Default::default(),
        config_schema: vec![],
        config: serde_json::json!({}),
        circuit_tripped: false,
    });
    audit_and_emit(
        &state,
        "plugin.disabled",
        format!("停用了插件「{}」", summary.name),
        event_from_summary(&summary, false),
    )
    .await;
    Ok(Json(summary))
}

/// 切换已安装插件的版本（运行中自动热切换并支持失败回滚）。
pub async fn switch_plugin_version(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Result<Json<SwitchPluginVersionRequest>, JsonRejection>,
) -> Result<Json<PluginSummary>, AppError> {
    let Json(req) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let host = state.orchestrator.plugin_host();
    let st = host.switch_version(&name, req.version.trim()).await?;
    state.orchestrator.evict_harness_pools();
    let summary = fetch_summary(&state, &name, &st).await?;
    audit_and_emit(
        &state,
        "plugin.version_switched",
        format!("将插件「{}」切换至版本 {}", summary.name, summary.version),
        event_from_summary(&summary, false),
    )
    .await;
    Ok(Json(summary))
}

/// 手动重启插件（重置熔断器与退避计数）。
pub async fn restart_plugin(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<PluginSummary>, AppError> {
    let host = state.orchestrator.plugin_host();
    let st = host.restart(&name).await?;
    state.orchestrator.evict_harness_pools();
    let summary = fetch_summary(&state, &name, &st).await?;
    audit_and_emit(
        &state,
        "plugin.restarted",
        format!("重启了插件「{}@{}」", summary.name, summary.version),
        event_from_summary(&summary, false),
    )
    .await;
    Ok(Json(summary))
}

/// 修改插件配置（写入 `plugins.lock`，运行中插件立即热重启应用新配置）。
pub async fn update_plugin_config(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: Result<Json<UpdatePluginConfigRequest>, JsonRejection>,
) -> Result<Json<PluginSummary>, AppError> {
    let Json(req) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let obj = req.config.as_object().ok_or_else(|| {
        AppError::new(
            StatusCode::BAD_REQUEST,
            "invalid_plugin",
            "插件配置必须是 JSON 对象",
        )
    })?;
    let map: BTreeMap<String, serde_json::Value> =
        obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let host = state.orchestrator.plugin_host();
    let st = if req.merge.unwrap_or(false) {
        let unset = req.unset.unwrap_or_default();
        host.patch_config(&name, map, &unset).await?
    } else {
        host.set_config(&name, map).await?
    };
    state.orchestrator.evict_harness_pools();
    let summary = fetch_summary(&state, &name, &st).await?;
    audit_and_emit(
        &state,
        "plugin.config_updated",
        format!("更新了插件「{}」的配置", summary.name),
        event_from_summary(&summary, false),
    )
    .await;
    Ok(Json(summary))
}

/// 读取插件的 stderr 日志与宿主诊断日志。
pub async fn plugin_logs(
    State(state): State<AppState>,
    Path(name): Path<String>,
) -> Result<Json<PluginLogsResponse>, AppError> {
    if !sa_protocol::plugin::is_valid_plugin_name(&name) {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "invalid_plugin",
            format!("非法插件名称「{name}」"),
        ));
    }
    let host = state.orchestrator.plugin_host();
    if host.summary(&name).is_none() {
        return Err(AppError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            format!("没有叫「{name}」的插件"),
        ));
    }
    let lines = host.logs(&name);
    Ok(Json(PluginLogsResponse { name, lines }))
}

#[derive(Deserialize)]
pub struct DeletePluginQuery {
    /// 是否保留插件的数据目录 `data/`（默认 `true`，对齐 05-接口 §3）。
    #[serde(default = "default_keep_data")]
    keep_data: bool,
}

fn default_keep_data() -> bool {
    true
}

/// 卸载插件：停用并撤销全部注册资源，从 `plugins.lock` 与版本目录移除，`keep_data=false` 时一并清理 `data/`。
pub async fn delete_plugin(
    State(state): State<AppState>,
    Path(name): Path<String>,
    query: Result<Query<DeletePluginQuery>, QueryRejection>,
) -> Result<StatusCode, AppError> {
    let Query(q) = query.map_err(|e| AppError::bad_request(e.body_text()))?;
    let host = state.orchestrator.plugin_host();
    let prev_ver = host.summary(&name).map(|s| s.version).unwrap_or_default();
    host.remove(&name, !q.keep_data).await?;
    state.orchestrator.evict_harness_pools();
    audit_and_emit(
        &state,
        "plugin.removed",
        format!(
            "卸载了插件「{name}」（{}数据目录）",
            if q.keep_data { "保留" } else { "已清理" }
        ),
        PluginUpdatedEvent {
            name,
            version: prev_ver,
            state: PluginApiState::Disabled,
            detail: "已卸载".into(),
            removed: true,
        },
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// 启动后台桥接任务：将 `PluginHost` 内部异步状态变化（崩溃降级、退避重启恢复、熔断等）
/// 实时写入 `Engine` 事件流并经由 SSE `plugin.updated` 推送到全部打开的浏览器界面。
pub(crate) fn spawn_plugin_event_bridge(state: &AppState) {
    let mut rx = state.orchestrator.plugin_host().subscribe();
    let engine = state.engine.clone();
    let mut closing = state.closing.subscribe();
    tokio::spawn(async move {
        loop {
            let received = tokio::select! {
                _ = async {
                    let _ = closing.wait_for(|c| *c).await;
                } => break,
                msg = rx.recv() => msg,
            };
            match received {
                Ok(st) => {
                    let ev = PluginUpdatedEvent {
                        name: st.name,
                        version: st.version,
                        state: api_state(st.state),
                        detail: st.detail,
                        removed: false,
                    };
                    let eng = engine.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        let _ = eng.record_plugin_updated(&ev);
                    })
                    .await;
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

fn event_from_summary(summary: &PluginSummary, removed: bool) -> PluginUpdatedEvent {
    PluginUpdatedEvent {
        name: summary.name.clone(),
        version: summary.version.clone(),
        state: summary.state,
        detail: summary.detail.clone(),
        removed,
    }
}

async fn fetch_summary(
    state: &AppState,
    name: &str,
    fallback: &PluginStatus,
) -> Result<PluginSummary, AppError> {
    let host = state.orchestrator.plugin_host().clone();
    let target = name.to_string();
    let found = tokio::task::spawn_blocking(move || host.summary(&target))
        .await
        .map_err(AppError::internal)?;
    Ok(found.unwrap_or_else(|| PluginSummary {
        name: fallback.name.clone(),
        version: fallback.version.clone(),
        description: String::new(),
        origin: "human".into(),
        builtin: sa_plugin::is_reserved_builtin_plugin(&fallback.name),
        state: api_state(fallback.state),
        capabilities: fallback.capabilities.clone(),
        detail: fallback.detail.clone(),
        installed_versions: vec![fallback.version.clone()],
        permissions: Default::default(),
        config_schema: vec![],
        config: serde_json::json!({}),
        circuit_tripped: false,
    }))
}

async fn audit_and_emit(
    state: &AppState,
    action: &'static str,
    summary: String,
    event: PluginUpdatedEvent,
) {
    let _ = blocking(state, move |engine| {
        engine.audit(Audit::user(action, summary));
        engine.record_plugin_updated(&event)
    })
    .await;
}
