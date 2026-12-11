//! 本机 HTTP 服务。
//!
//! - `/api/*`：REST 接口与 SSE 事件流，需要访问令牌（`/api/health` 除外）。
//! - `/auth?token=…`：把令牌换成 Cookie，然后跳回首页。
//! - 其余路径：内嵌的前端页面。

mod assets;
mod auth;
mod error;
#[cfg(feature = "evolution")]
mod evolve;
#[cfg(feature = "adapters")]
mod hooks;
mod plugins;
mod routes;
mod sse;

use axum::routing::{delete, get, patch, post, put};
use axum::{middleware, Router};
#[cfg(feature = "adapters")]
use sa_adapters::github_events;
use sa_engine::Engine;
use sa_orchestrator::Orchestrator;
use sa_protocol::{
    ModelSettings, SaveModelsRequest, TestModelRequest, TestModelResult, UpdateApplyResult,
    UpdateStatus,
};
use std::future::Future;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::watch;

pub use assets::frontend_is_embedded;
#[cfg(feature = "evolution")]
pub use evolve::{
    CandidateDetail, RejectCandidateRequest, SaveReplayRequest, StartTrialRequest,
    SubmitCandidateRequest, ROLE_HEADER,
};

/// 界面里的「模型」页背后的东西：看、改、试模型服务和档位。失败时返回给人看的原因。
pub trait ModelAdmin: Send + Sync {
    fn settings(&self) -> ModelSettings;
    /// 保存整份设置，马上生效。
    fn save(&self, request: SaveModelsRequest) -> Result<ModelSettings, String>;
    /// 调一次模型看通不通。不保存。
    fn test(
        &self,
        request: TestModelRequest,
    ) -> futures_util::future::BoxFuture<'static, TestModelResult>;
}

/// 界面里的「更新」背后的东西：检查 GitHub 最新 Release、下载校验并替换当前服务二进制。
pub trait UpdateAdmin: Send + Sync {
    fn check(&self) -> futures_util::future::BoxFuture<'static, Result<UpdateStatus, String>>;
    fn apply(&self) -> futures_util::future::BoxFuture<'static, Result<UpdateApplyResult, String>>;
}

/// 界面里的「扩展热重载」背后的东西：从磁盘重读 `config.toml` 并热重载 MCP 服务与生命周期钩子。
pub trait ExtensionsAdmin: Send + Sync {
    fn reload(
        &self,
    ) -> futures_util::future::BoxFuture<'static, Result<sa_protocol::Extensions, String>>;
}

#[derive(Clone)]
pub struct AppState {
    pub(crate) engine: Arc<Engine>,
    pub(crate) orchestrator: Arc<Orchestrator>,
    pub(crate) token: Arc<str>,
    /// GitHub Webhook 的密钥和筛选。没有配密钥时 `/hooks/github` 不收任何东西。
    #[cfg(feature = "adapters")]
    pub(crate) github_hook: Option<Arc<GithubHook>>,
    /// 模型设置。用假模型时没有。
    pub(crate) models: Option<Arc<dyn ModelAdmin>>,
    /// 在线更新。单测里不接网时没有。
    pub(crate) updater: Option<Arc<dyn UpdateAdmin>>,
    /// 扩展热重载（重读 config.toml 中的 MCP 与 Hooks）。
    pub(crate) extensions_admin: Option<Arc<dyn ExtensionsAdmin>>,
    /// 两阶段插件安装暂存管理器（预检权限 → 确认落盘）。
    pub(crate) plugin_installer: Arc<sa_plugin::PendingInstallManager>,
    /// 留出集所在的受保护目录。没有时留出集的接口报错。
    #[cfg(feature = "evolution")]
    pub(crate) protected_dir: Option<Arc<std::path::PathBuf>>,
    /// 置为 `true` 表示服务正在关闭：长连接（SSE）据此主动结束，否则优雅关闭会一直等它们。
    pub(crate) closing: watch::Sender<bool>,
}

impl AppState {
    pub fn new(
        engine: Arc<Engine>,
        orchestrator: Arc<Orchestrator>,
        token: impl Into<Arc<str>>,
    ) -> Self {
        Self {
            engine,
            orchestrator,
            token: token.into(),
            #[cfg(feature = "adapters")]
            github_hook: None,
            models: None,
            updater: None,
            extensions_admin: None,
            plugin_installer: Arc::new(sa_plugin::PendingInstallManager::new()),
            #[cfg(feature = "evolution")]
            protected_dir: None,
            closing: watch::Sender::new(false),
        }
    }

    pub fn orchestrator(&self) -> Arc<Orchestrator> {
        self.orchestrator.clone()
    }

    /// 让界面能看、能改模型设置。
    pub fn with_models(mut self, models: Arc<dyn ModelAdmin>) -> Self {
        self.models = Some(models);
        self
    }

    /// 让界面能检查更新并一键更新服务端。
    pub fn with_updater(mut self, updater: Arc<dyn UpdateAdmin>) -> Self {
        self.updater = Some(updater);
        self
    }

    /// 让界面能热重载 `config.toml` 中的 MCP 服务与生命周期钩子。
    pub fn with_extensions_admin(mut self, admin: Arc<dyn ExtensionsAdmin>) -> Self {
        self.extensions_admin = Some(admin);
        self
    }

    /// 留出集所在的受保护目录（数据目录下的 `protected/`）。
    #[cfg(feature = "evolution")]
    pub fn with_protected_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.protected_dir = Some(Arc::new(dir.into()));
        self
    }

    /// 打开 `/hooks/github`：用 `secret` 验签名。
    #[cfg(feature = "adapters")]
    pub fn with_github_hook(mut self, secret: &str, options: github_events::Options) -> Self {
        self.github_hook = Some(Arc::new(GithubHook {
            secret: secret.to_string(),
            options,
        }));
        self
    }
}

#[cfg(feature = "adapters")]
pub(crate) struct GithubHook {
    pub secret: String,
    pub options: github_events::Options,
}

/// 轨迹、画像、经验库、进化候选、回放这些自进化接口只在带 `evolution` 特性的版本里有。
fn evolution_routes() -> Router<AppState> {
    // 对话里「记住这条规矩」的保存和撤销是常用功能，不带 `evolution` 也有。
    // 拜师蒸馏只出候选草稿，也不带 `evolution`。
    let router = Router::new()
        .route(
            "/experiences/quick-save",
            post(routes::quick_save_experience),
        )
        .route("/evolve/distill", post(routes::distill_from_harness));
    #[cfg(not(feature = "evolution"))]
    let router = router.route("/experiences/{id}", delete(routes::delete_experience));
    #[cfg(feature = "evolution")]
    let router = router
        .route("/nodes/{node_id}/trace", get(routes::node_trace))
        .route("/trace/search", get(routes::search_traces))
        .route("/profile", get(routes::self_profile))
        .route(
            "/experiences",
            get(routes::list_experiences).post(routes::create_experience),
        )
        .route(
            "/experiences/{id}",
            get(routes::get_experience).delete(routes::delete_experience),
        )
        .route(
            "/experiences/{id}/state",
            post(routes::set_experience_state),
        )
        .route(
            "/evolve/candidates",
            get(evolve::list_candidates).post(evolve::submit_candidate),
        )
        .route("/evolve/candidates/{id}", get(evolve::get_candidate))
        .route(
            "/evolve/candidates/{id}/reject",
            post(evolve::reject_candidate),
        )
        .route(
            "/evolve/candidates/{id}/redteam",
            post(evolve::redteam_candidate),
        )
        .route("/evolve/candidates/{id}/trial", post(evolve::start_trial))
        .route("/evolve/rollback", post(evolve::rollback_trial))
        .route("/evolve/tidy", post(evolve::sleep_tidy))
        .route("/evolve/export", get(evolve::export_gene_pack))
        .route("/evolve/import", post(evolve::import_gene_pack))
        .route(
            "/evolve/settings",
            get(evolve::get_evolve_settings).put(evolve::save_evolve_settings),
        )
        .route("/replay/tasks", get(evolve::list_replay_tasks))
        .route("/replay/save", post(evolve::save_replay))
        .route("/replay/runs", get(evolve::list_replay_runs))
        .route("/replay/compare", get(evolve::compare_replay));
    router
}

pub fn router(state: AppState) -> Router {
    let protected = Router::new()
        .route("/rooms", get(routes::list_rooms).post(routes::create_room))
        .route(
            "/rooms/{room_id}/messages",
            get(routes::list_messages).post(routes::post_message),
        )
        .route(
            "/rooms/{room_id}/queue",
            get(routes::list_queue).post(routes::queue_message),
        )
        .route(
            "/queue/{queued_id}",
            patch(routes::edit_queued).delete(routes::cancel_queued),
        )
        .route("/rooms/{room_id}/stop", post(routes::stop))
        .route(
            "/rooms/{room_id}/bots/{bot_id}/stop",
            post(routes::stop_bot),
        )
        .route("/rooms/{room_id}/context", get(routes::room_context))
        .route("/rooms/{room_id}/desks", get(routes::list_desks))
        .route(
            "/rooms/{room_id}/desks/{bot_id}/diff",
            get(routes::desk_diff),
        )
        .route(
            "/rooms/{room_id}/desks/{bot_id}/reset-session",
            post(routes::reset_desk_session),
        )
        .route(
            "/rooms/{room_id}/desks/{bot_id}/accept",
            post(routes::accept_desk),
        )
        .route(
            "/rooms/{room_id}/desks/{bot_id}/discard",
            post(routes::discard_desk),
        )
        .route("/rooms/{room_id}/files", get(routes::list_files))
        .route("/rooms/{room_id}/files/content", get(routes::read_file))
        .route(
            "/rooms/{room_id}/checkpoints",
            get(routes::list_checkpoints),
        )
        .route(
            "/rooms/{room_id}/checkpoints/{checkpoint_id}/rewind",
            post(routes::rewind_checkpoint),
        )
        .route("/harnesses", get(routes::list_harnesses))
        .route("/rooms/{room_id}/rules", get(routes::list_rules))
        .route("/rules/{rule_id}", delete(routes::delete_rule))
        .route(
            "/reflexes",
            get(routes::list_reflexes).post(routes::create_reflex),
        )
        .route("/reflexes/stats", get(routes::reflex_stats))
        .route(
            "/reflexes/{reflex_id}/override",
            post(routes::override_reflex),
        )
        .route(
            "/reflexes/{reflex_id}/enabled",
            post(routes::set_reflex_enabled),
        )
        .route(
            "/reflexes/{reflex_id}",
            get(routes::get_reflex)
                .put(routes::update_reflex)
                .delete(routes::delete_reflex),
        )
        .route(
            "/approvals/{approval_id}/decide",
            post(routes::decide_approval),
        )
        .route(
            "/rooms/{room_id}",
            patch(routes::update_room).delete(routes::delete_room),
        )
        .route(
            "/rooms/{room_id}/members/{bot_id}",
            put(routes::add_member).delete(routes::remove_member),
        )
        .route(
            "/rooms/{room_id}/tasks",
            get(routes::list_tasks).post(routes::create_task),
        )
        .route("/rooms/{room_id}/plans", get(routes::list_room_plans))
        .route("/tasks/{task_id}", get(routes::get_task))
        .route("/tasks/{task_id}/plan", get(routes::task_plan))
        .route("/tasks/{task_id}/nodes", get(routes::task_nodes))
        .route("/tasks/{task_id}/result", get(routes::task_result))
        .route("/tasks/{task_id}/diff", get(routes::task_diff))
        .route("/nodes/{node_id}", get(routes::get_node))
        .route("/artifacts/{artifact}", get(routes::get_artifact))
        .route(
            "/knowledge",
            get(routes::list_knowledge).post(routes::create_knowledge),
        )
        .route("/knowledge/{id}", get(routes::get_knowledge))
        .route("/versions", get(routes::list_versions))
        .route("/versions/{id}", get(routes::get_version))
        .route("/versions/{from}/diff/{to}", get(routes::diff_versions))
        .route("/versions/{id}/activate", post(routes::activate_version))
        .route("/tasks/{task_id}/resume", post(routes::resume_task))
        .route("/tasks/{task_id}/accept", post(routes::accept_task))
        .route("/tasks/{task_id}/reject", post(routes::reject_task))
        .route("/tasks/{task_id}/stop", post(routes::stop_task))
        .route("/tasks/{task_id}/cancel", post(routes::cancel_task))
        .route("/bots", get(routes::list_bots).post(routes::create_bot))
        .route(
            "/bots/{bot_id}",
            patch(routes::update_bot).delete(routes::delete_bot),
        )
        .route("/handoffs", get(routes::list_handoffs))
        .route(
            "/handoffs/{handoff_id}/cancel",
            post(routes::cancel_handoff),
        )
        .route("/usage", get(routes::usage))
        .route("/notices", get(routes::list_notices))
        .route("/notices/{notice_id}/dismiss", post(routes::dismiss_notice))
        .route(
            "/routines",
            get(routes::list_routines).post(routes::create_routine),
        )
        .route(
            "/routines/{routine_id}",
            patch(routes::update_routine).delete(routes::delete_routine),
        )
        .route("/routines/{routine_id}/run", post(routes::run_routine))
        .route("/links", get(routes::list_links).post(routes::create_link))
        .route("/links/{link_id}", delete(routes::delete_link))
        .route("/rooms/{room_id}/pairing", post(routes::create_pairing))
        .route("/extensions", get(routes::extensions))
        .route("/memory/links", get(routes::memory_links))
        .route("/extensions/reload", post(routes::reload_extensions))
        .route(
            "/plugins",
            get(plugins::list_plugins).post(plugins::prepare_install),
        )
        .route("/plugins/{name}/confirm", post(plugins::confirm_install))
        .route("/plugins/{name}/enable", post(plugins::enable_plugin))
        .route("/plugins/{name}/disable", post(plugins::disable_plugin))
        .route(
            "/plugins/{name}/version",
            post(plugins::switch_plugin_version),
        )
        .route("/plugins/{name}/restart", post(plugins::restart_plugin))
        .route("/plugins/{name}/config", put(plugins::update_plugin_config))
        .route("/plugins/{name}/logs", get(plugins::plugin_logs))
        .route("/plugins/{name}", delete(plugins::delete_plugin))
        .route("/models", get(routes::models).put(routes::save_models))
        .route("/models/test", post(routes::test_model))
        .route(
            "/update",
            get(routes::check_update).post(routes::apply_update),
        )
        .route("/shares", get(routes::list_shares))
        .route("/shares/poll", post(routes::poll_share))
        .route("/shares/reply", post(routes::reply_share))
        .route("/audit", get(routes::audit))
        .route("/templates/bots", get(routes::export_bots))
        .route("/templates/rooms/{room_id}", get(routes::export_room))
        .route("/templates/import", post(routes::import_team))
        .route("/events", get(sse::events))
        .merge(evolution_routes())
        .fallback(routes::api_not_found)
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_token,
        ));

    let router = Router::new()
        .route("/api/health", get(routes::health))
        .nest("/api", protected)
        .route("/auth", get(auth::exchange_token));
    #[cfg(feature = "adapters")]
    // 外面的服务调的地址：不用访问令牌，靠各自的签名认人。
    let router = router.route("/hooks/github", post(hooks::github));
    router.fallback(assets::serve).with_state(state)
}

/// 在已绑定的 `listener` 上提供服务，直到 `shutdown` 完成。
pub async fn serve(
    listener: TcpListener,
    state: AppState,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    plugins::spawn_plugin_event_bridge(&state);
    let closing = state.closing.clone();
    axum::serve(listener, router(state))
        .with_graceful_shutdown(async move {
            shutdown.await;
            closing.send_replace(true);
        })
        .await
}
