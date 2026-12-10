use crate::app::{init_logging, write_if_missing, App, RunArgs};
use crate::paths::DataDir;
use anyhow::{Context, Result};
use sa_engine::Audit;
use sa_server::AppState;
use std::future::Future;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::path::Path;
use tokio::net::TcpListener;

#[derive(clap::Args)]
pub struct ServeArgs {
    /// 监听端口，覆盖 config.toml 里的设置（0 表示由系统分配）
    #[arg(long)]
    port: Option<u16>,
    /// 启动后自动打开浏览器
    #[arg(long)]
    open: bool,
    #[command(flatten)]
    run: RunArgs,
}

pub fn run(data_dir: &DataDir, args: ServeArgs) -> Result<()> {
    init_logging(tracing::Level::INFO);
    let open = args.open;
    let note = crate::remote::ServingNote::of(data_dir, args.port);
    let noted = &note;
    serve_until(
        data_dir,
        &args.run,
        args.port,
        move |url| {
            noted.write();
            println!("在浏览器里打开：{url}");
            println!("按 Ctrl+C 停止。");
            if open {
                if let Err(e) = open_browser(url) {
                    tracing::warn!("无法自动打开浏览器：{e}");
                }
            }
        },
        stop_signal(),
    )
}

/// 启动服务，一直到 `stop` 完成才返回。开始监听之后把带令牌的地址交给 `ready`。
///
/// `sa serve` 和桌面外壳走的都是这里：同一个服务，只是一个等 Ctrl+C，一个等窗口关掉。
pub fn serve_until(
    data_dir: &DataDir,
    run: &RunArgs,
    port: Option<u16>,
    ready: impl FnOnce(&str),
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let app = App::open(data_dir, run)?;
    let token = load_or_create_token(&data_dir.token())?;

    let server = &app.config.server;
    let addr = SocketAddr::new(server.host, port.unwrap_or(server.port));
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async move {
            let listener = TcpListener::bind(addr).await.map_err(|e| match e.kind() {
                ErrorKind::AddrInUse => anyhow::anyhow!(
                    "端口 {addr} 已被占用：可能已有一个 Myriad 在运行，或者换一个端口（sa serve --port，或改 config.toml 里的 port）"
                ),
                _ => anyhow::Error::new(e).context(format!("无法监听 {addr}")),
            })?;
            let bound_addr = listener.local_addr()?;
            let _addr_guard = ServerAddrGuard::write(&data_dir.server_addr(), bound_addr);
            let url = format!("http://{bound_addr}/auth?token={token}");
            println!("Myriad 已启动，数据目录：{}", data_dir.root().display());
            println!("Bot 能读取的工作目录：{}", app.workdir);
            if app.mock {
                println!("当前用的是不联网的假模型（--mock），回复是固定规则生成的。");
            } else {
                println!("{}", app.config.budget_notice());
            }
            // 留底：服务是什么时候、在哪个工作目录、用什么模型起来的。地址里的令牌不记。
            let models = if app.mock {
                "假模型"
            } else {
                "配置里的模型"
            };
            let summary = format!(
                "sa serve {} 启动了，监听 {}，用{models}",
                env!("CARGO_PKG_VERSION"),
                listener.local_addr()?
            );
            let workdir = format!("工作目录：{}", app.workdir);
            app.engine
                .audit(Audit::system("server.started", summary).detail(workdir));
            // 先加载并完成已启用插件的握手，再恢复房间/任务与后台调度器，
            // 确保重启恢复的第一轮就会经过已安装的钩子/技能/工具插件（单个插件失败不影响核心启动）。
            let statuses = app.load_plugins().await;
            if !statuses.is_empty() {
                let running = statuses
                    .iter()
                    .filter(|s| s.state == sa_plugin::PluginState::Running)
                    .count();
                println!("已加载 {} 个插件（{} 个运行中）。", statuses.len(), running);
            }
            // 上次退出时没做完的任务接着排队。
            app.orchestrator.resume_tasks();
            // 上次退出时还没有 Bot 接的话，现在接着回应。
            match app.orchestrator.resume_rooms() {
                Ok(0) => {}
                Ok(rooms) => println!("上次退出时有 {rooms} 个房间里的话还没人接，现在接着回应。"),
                Err(error) => tracing::warn!("检查上次没接的话时出错：{error}"),
            }
            app.orchestrator.start_watchdog();
            #[cfg(feature = "routines")]
            app.orchestrator.start_routines();
            // 外部 MCP 服务在后台连：连上了工具才出现，没连上不耽误别的。
            let mcp = app.mcp_specs();
            if !mcp.is_empty() {
                println!("正在连接 {} 个 MCP 服务。", mcp.len());
                app.orchestrator.start_mcp(mcp);
            }
            let mut state = AppState::new(app.engine.clone(), app.orchestrator.clone(), token)
                .with_updater(std::sync::Arc::new(crate::update::ServerUpdater::new()))
                .with_extensions_admin(std::sync::Arc::new(ConfigExtensionsAdmin {
                    config_path: data_dir.config(),
                    workdir: std::path::PathBuf::from(&app.workdir),
                    orchestrator: app.orchestrator.clone(),
                }));
            if let Some(models) = &app.models {
                state = state.with_models(models.clone());
            }
            #[cfg(feature = "evolution")]
            {
                state = state.with_protected_dir(data_dir.protected());
            }
            // 外面的连接都是可选的：没设对应的环境变量就不开；极简内核下提示安装渠道插件或启用 adapters 特性。
            #[cfg(feature = "adapters")]
            {
                let github = &app.config.github;
                if let Some(secret) = env_value(&github.webhook_secret_env) {
                    let options = sa_adapters::github_events::Options {
                        issue_labels: github.issue_labels.clone(),
                    };
                    state = state.with_github_hook(&secret, options);
                    println!("接收 GitHub 事件：/hooks/github");
                }
                let telegram = &app.config.telegram;
                if let Some(token) = env_value(&telegram.token_env) {
                    let client = sa_orchestrator::Telegram::new(&telegram.api_base, &token);
                    app.orchestrator.start_telegram(client, Default::default());
                    println!("正在连接 Telegram。");
                }
            }
            #[cfg(not(feature = "adapters"))]
            {
                if env_value(&app.config.github.webhook_secret_env).is_some() {
                    println!(
                        "检测到 GitHub Webhook 密钥：当前为 2.0 极简内核（未内置外部渠道），请安装渠道插件或以 `--features adapters` 构建。"
                    );
                }
                if env_value(&app.config.telegram.token_env).is_some() {
                    println!(
                        "检测到 Telegram 令牌：当前为 2.0 极简内核（未内置外部渠道），请安装 Telegram 渠道插件或以 `--features adapters` 构建。"
                    );
                }
            }
            let orchestrator = app.orchestrator.clone();
            // 到这里才算能用了：页面一打开就能连上。
            let serving = sa_server::serve(listener, state, async move {
                stop.await;
                // 先让 Bot 停笔、把没写完的回复标成「中断」，再关连接：浏览器还来得及收到这个状态。
                orchestrator.shutdown().await;
            });
            ready(&url);
            serving.await?;
            // 有「启动了」没有「停下了」，就是那一次没有正常退出。
            app.engine
                .audit(Audit::system("server.stopped", "sa serve 正常停下了"));
            Ok(())
        })
}

/// 响应 `POST /api/extensions/reload`：重读 `config.toml` 并热重载 MCP 服务与生命周期钩子。
struct ConfigExtensionsAdmin {
    config_path: std::path::PathBuf,
    workdir: std::path::PathBuf,
    orchestrator: std::sync::Arc<sa_orchestrator::Orchestrator>,
}

impl sa_server::ExtensionsAdmin for ConfigExtensionsAdmin {
    fn reload(
        &self,
    ) -> futures_util::future::BoxFuture<'static, Result<sa_protocol::Extensions, String>> {
        let config_path = self.config_path.clone();
        let workdir = self.workdir.clone();
        let orchestrator = self.orchestrator.clone();
        Box::pin(async move {
            let (specs, hooks, hidden_tokens) = tokio::task::spawn_blocking(move || {
                let config = crate::config::Config::load_or_default(&config_path)
                    .map_err(|e| format!("{e:#}"))?;
                let env = |key: &str| std::env::var(key).ok().filter(|v| !v.is_empty());
                let specs = config.mcp_specs(&workdir, env);
                let hidden_tokens: Vec<String> = config
                    .mcp
                    .values()
                    .filter_map(|server| server.token_env.clone())
                    .collect();
                Ok::<_, String>((specs, config.hooks, hidden_tokens))
            })
            .await
            .map_err(|e| e.to_string())??;
            sa_tools::hide_env_from_commands(hidden_tokens);
            orchestrator.use_hooks(hooks);
            Ok(orchestrator.reload_mcp(specs).await)
        })
    }
}

/// 等到有人要它停：Ctrl+C，或者（Linux、macOS 上）`kill` 发来的 SIGTERM——
/// 用 systemd 之类管着它的时候，停服务发的就是这个，也要好好收尾。
pub(crate) async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

/// 在数据目录里记录本次 `sa serve` 实际监听的地址（支持 `--port` 与 `--port 0`），服务退出时自动删除。
struct ServerAddrGuard {
    path: std::path::PathBuf,
    content: String,
}

impl ServerAddrGuard {
    fn write(path: &Path, bound: SocketAddr) -> Option<Self> {
        let reachable = match bound.ip() {
            std::net::IpAddr::V4(ip) if ip.is_unspecified() => SocketAddr::new(
                std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
                bound.port(),
            ),
            std::net::IpAddr::V6(ip) if ip.is_unspecified() => SocketAddr::new(
                std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
                bound.port(),
            ),
            _ => bound,
        };
        let content = reachable.to_string();
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.open(path).and_then(|mut f| {
            use std::io::Write;
            f.write_all(content.as_bytes())
        }) {
            Ok(()) => Some(Self {
                path: path.to_path_buf(),
                content,
            }),
            Err(err) => {
                tracing::warn!("写入监听地址文件 {} 失败：{err}", path.display());
                None
            }
        }
    }
}

impl Drop for ServerAddrGuard {
    fn drop(&mut self) {
        if std::fs::read_to_string(&self.path).ok().as_deref() == Some(self.content.as_str()) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// 环境变量的值。没设或者是空的算没有。
fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// 访问令牌保存在数据目录里，重启后链接不变。
pub(crate) fn load_or_create_token(path: &Path) -> Result<String> {
    let fresh = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    if write_if_missing(path, &fresh)? {
        return Ok(fresh);
    }
    let token = std::fs::read_to_string(path)
        .with_context(|| format!("读取 {} 失败", path.display()))?
        .trim()
        .to_string();
    anyhow::ensure!(
        token.len() >= 32 && token.chars().all(|c| c.is_ascii_alphanumeric()),
        "{} 里的访问令牌无效，删除这个文件后重新启动即可生成新的",
        path.display()
    );
    Ok(token)
}

pub(crate) fn open_browser(url: &str) -> std::io::Result<()> {
    let mut command = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", ""]);
        c
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else {
        std::process::Command::new("xdg-open")
    };
    command.arg(url).spawn().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_created_once_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        let first = load_or_create_token(&path).unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(load_or_create_token(&path).unwrap(), first);
    }

    #[test]
    fn damaged_token_file_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        std::fs::write(&path, "short").unwrap();
        assert!(load_or_create_token(&path).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn new_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        load_or_create_token(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
