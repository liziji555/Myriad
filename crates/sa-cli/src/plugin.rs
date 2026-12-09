//! `sa plugin` 命令行管理入口（docs/框架/05-接口.md 第 3、5 节，P2-7）：
//!
//! - 先尝试获取与 `sa serve` 同一把数据目录独占锁（`serve.lock`）：
//!   - 拿到锁说明当前没有 `sa serve` 在运行：不向任何端口探测、不发送令牌，持锁安全执行离线管理；
//!   - 锁已被持有说明服务正在运行：读取该数据目录公布的 `server.addr`，先无鉴权核对 `/api/health`，
//!     再通过 `/api/plugins…` 在线热操作（实时推送 `plugin.updated` 事件）；在线连不上时明确报错，
//!     绝不绕过运行中的服务直接删改磁盘插件文件。

use crate::paths::DataDir;
use crate::scaffold::{create_plugin_project, prepare_dir_for_compat_test, PluginKind, PluginLang};
use anyhow::{anyhow, bail, Context, Result};
use sa_plugin::{
    test_plugin_directory, CompatReport, HostConfig, PendingInstallManager, PluginHost,
};
use sa_protocol::{
    ApiError, ConfirmPluginInstallRequest, EnablePluginRequest, Health, PluginApiState,
    PluginInstallPreview, PluginLogsResponse, PluginPermissionView, PluginSummary,
    PreparePluginInstallRequest, SwitchPluginVersionRequest, UpdatePluginConfigRequest,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

/// 默认单次在线 API 请求超时。
const LIVE_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// 安装预检与确认超时（需覆盖服务端 60 秒 Git clone + 拷贝校验 + 握手预算）。
const LIVE_INSTALL_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(clap::Subcommand)]
pub enum PluginCommand {
    /// 列出全部已安装插件与内置兼容插件
    List,
    /// 安装插件（先展示清单与权限声明，确认后落盘；支持本地目录或带 sha256 的 git+https://）
    Install {
        /// 插件来源：本地目录路径，或 git+https://<仓库>#<标签>
        source: String,
        /// 可选的 64 位 SHA-256 校验值（远程 Git 来源必填）
        #[arg(long)]
        sha256: Option<String>,
        /// 跳过交互确认（适合非交互脚本，安装前仍会打印权限清单）
        #[arg(short = 'y', long)]
        yes: bool,
        /// 仅安装不立即启用
        #[arg(long)]
        no_enable: bool,
    },
    /// 启用已安装插件
    Enable {
        name: String,
        /// 可选：指定要启用的版本号
        #[arg(long)]
        version: Option<String>,
    },
    /// 停用插件并撤销其注册的全部能力
    Disable { name: String },
    /// 切换已安装插件的版本
    Version { name: String, version: String },
    /// 手动重启插件（重置熔断器）
    Restart { name: String },
    /// 查看或修改插件配置（用 --set key=value 覆盖配置项，支持 JSON 值或纯字符串）
    Config {
        name: String,
        #[arg(long = "set", value_name = "KEY=VALUE")]
        set: Vec<String>,
    },
    /// 查看运行中插件的日志
    Logs {
        name: String,
        /// 仅显示最后 N 行（默认全部）
        #[arg(long)]
        tail: Option<usize>,
    },
    /// 卸载插件（默认保留 data/ 数据目录，加 --purge-data 一并删除）
    Remove {
        name: String,
        /// 同时删除该插件的 data/ 数据目录
        #[arg(long)]
        purge_data: bool,
    },
    /// 用脚手架创建可运行的插件工程（02 §10、05 §5）
    New {
        /// 插件名称（符合 `^[a-z][a-z0-9-]{1,40}$`）
        name: String,
        /// 插件能力类型
        #[arg(long, value_enum, default_value_t = PluginKind::Hook)]
        kind: PluginKind,
        /// 模板开发语言
        #[arg(long, value_enum, default_value_t = PluginLang::Ts)]
        lang: PluginLang,
        /// 输出目录（默认为当前目录下的 `<名字>`）
        #[arg(long)]
        dir: Option<std::path::PathBuf>,
        /// 覆盖已存在的非空目录
        #[arg(long)]
        force: bool,
    },
    /// 用与 CI 相同的协议兼容测试检查本地插件目录（02 §8.3、§10）
    Test {
        /// 插件目录路径（默认当前目录 `.`）
        #[arg(default_value = ".")]
        dir: std::path::PathBuf,
    },
}

pub fn run(data_dir: &DataDir, command: PluginCommand) -> Result<ExitCode> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    let mut stdout = std::io::stdout();
    runtime.block_on(execute(data_dir, command, &mut reader, &mut stdout))?;
    Ok(ExitCode::SUCCESS)
}

struct LiveClient {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl LiveClient {
    /// 仅在确认 `serve.lock` 已被运行中进程持有后调用：读取该数据目录写出的实际监听地址，
    /// 先以无鉴权 `/api/health` 确认对端确实是 Myriad，再携带令牌连接。
    async fn connect_locked_server(data_dir: &DataDir) -> Result<Self> {
        let addr_path = data_dir.server_addr();
        let raw_addr = std::fs::read_to_string(&addr_path).map_err(|_| {
            anyhow!(
                "数据目录正被另一个 sa 进程占用，但未发现运行中的 HTTP 服务监听地址（{}）；\
                 若正在运行 sa chat/sa task 请先退出后再操作插件，或确认 sa serve 已正常启动。",
                addr_path.display()
            )
        })?;
        let addr: SocketAddr = raw_addr.trim().parse().map_err(|_| {
            anyhow!(
                "监听地址文件 {} 内容无效，无法连接运行中的 sa serve。",
                addr_path.display()
            )
        })?;
        let token_path = data_dir.token();
        let token = std::fs::read_to_string(&token_path)
            .with_context(|| format!("读取服务访问令牌 {} 失败", token_path.display()))?
            .trim()
            .to_string();
        if token.len() < 32 {
            bail!("访问令牌无效，无法连接运行中的 sa serve。");
        }
        let base = format!("http://{addr}");
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .build()
            .context("初始化 HTTP 客户端失败")?;

        // 先无鉴权核对 `/api/health`，确认对端确实是 Myriad 服务后再发送 Bearer 令牌。
        let health_resp = http
            .get(format!("{base}/api/health"))
            .timeout(Duration::from_secs(3))
            .send()
            .await
            .with_context(|| format!("无法连接运行中的 sa serve（{base}）"))?;
        if !health_resp.status().is_success() {
            bail!(
                "运行中的服务健康检查失败（HTTP {}），拒绝发送访问令牌或回退离线修改。",
                health_resp.status().as_u16()
            );
        }
        let health: Health = health_resp
            .json()
            .await
            .context("目标端口响应不是有效的 Myriad /api/health，拒绝发送访问令牌")?;
        if health.status != "ok" {
            bail!(
                "Myriad 服务状态异常（{}），拒绝发送访问令牌。",
                health.status
            );
        }

        Ok(Self { base, token, http })
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let resp = self
            .http
            .get(format!("{}{}", self.base, path))
            .timeout(LIVE_REQUEST_TIMEOUT)
            .bearer_auth(&self.token)
            .send()
            .await
            .context("请求本机服务失败")?;
        decode_response(resp).await
    }

    async fn post_with_timeout<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
        timeout: Duration,
    ) -> Result<T> {
        let resp = self
            .http
            .post(format!("{}{}", self.base, path))
            .timeout(timeout)
            .bearer_auth(&self.token)
            .json(body)
            .send()
            .await
            .context("请求本机服务失败")?;
        decode_response(resp).await
    }

    async fn post<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T> {
        self.post_with_timeout(path, body, LIVE_REQUEST_TIMEOUT)
            .await
    }

    async fn post_empty<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let resp = self
            .http
            .post(format!("{}{}", self.base, path))
            .timeout(LIVE_REQUEST_TIMEOUT)
            .bearer_auth(&self.token)
            .send()
            .await
            .context("请求本机服务失败")?;
        decode_response(resp).await
    }

    async fn put<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T> {
        let resp = self
            .http
            .put(format!("{}{}", self.base, path))
            .timeout(LIVE_REQUEST_TIMEOUT)
            .bearer_auth(&self.token)
            .json(body)
            .send()
            .await
            .context("请求本机服务失败")?;
        decode_response(resp).await
    }

    async fn delete(&self, path: &str) -> Result<()> {
        let resp = self
            .http
            .delete(format!("{}{}", self.base, path))
            .timeout(LIVE_REQUEST_TIMEOUT)
            .bearer_auth(&self.token)
            .send()
            .await
            .context("请求本机服务失败")?;
        if resp.status().is_success() {
            return Ok(());
        }
        Err(extract_error(resp).await)
    }
}

async fn decode_response<T: DeserializeOwned>(resp: reqwest::Response) -> Result<T> {
    if resp.status().is_success() {
        return resp.json::<T>().await.context("解析服务返回的 JSON 失败");
    }
    Err(extract_error(resp).await)
}

async fn extract_error(resp: reqwest::Response) -> anyhow::Error {
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if let Ok(err) = serde_json::from_str::<ApiError>(&text) {
        anyhow!(
            "{}（HTTP {}）",
            sanitize_terminal_text(&err.message),
            status.as_u16()
        )
    } else if !text.trim().is_empty() {
        anyhow!(
            "{}（HTTP {}）",
            sanitize_terminal_text(text.trim()),
            status.as_u16()
        )
    } else {
        anyhow!("请求失败（HTTP {}）", status.as_u16())
    }
}

async fn execute(
    data_dir: &DataDir,
    command: PluginCommand,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<()> {
    match command {
        PluginCommand::New {
            name,
            kind,
            lang,
            dir,
            force,
        } => return execute_new(&name, kind, lang, dir.as_deref(), force, out),
        PluginCommand::Test { dir } => return execute_test(&dir, out).await,
        _ => {}
    }

    data_dir.create()?;
    match crate::app::try_acquire_data_dir_lock(&data_dir.lock())? {
        Some(_lock_guard) => execute_offline(data_dir, command, input, out).await,
        None => {
            let client = LiveClient::connect_locked_server(data_dir).await?;
            execute_live(&client, command, input, out).await
        }
    }
}

fn execute_new(
    name: &str,
    kind: PluginKind,
    lang: PluginLang,
    dir: Option<&Path>,
    force: bool,
    out: &mut impl Write,
) -> Result<()> {
    let created = create_plugin_project(name, kind, lang, dir, force)?;
    writeln!(
        out,
        "✓ 已创建插件工程「{}」（能力：{}，语言：{}）",
        sanitize_terminal_text(name),
        kind.as_str(),
        lang.as_str()
    )?;
    writeln!(out, "  目录：{}", created.display())?;
    writeln!(out, "  下一步：sa plugin test {}", created.display())?;
    Ok(())
}

async fn execute_test(dir: &Path, out: &mut impl Write) -> Result<()> {
    let (test_dir, _guard) = prepare_dir_for_compat_test(dir)?;
    let report = test_plugin_directory(&test_dir)
        .await
        .map_err(|e| anyhow!("{e}"))?;
    print_compat_report(&report, out)?;
    if !report.all_passed() {
        let failed = report.checks.iter().filter(|c| !c.passed).count();
        bail!(
            "插件「{}」兼容测试失败（{failed} 项未通过）",
            report.plugin_name
        );
    }
    Ok(())
}

fn print_compat_report(report: &CompatReport, out: &mut impl Write) -> Result<()> {
    writeln!(
        out,
        "插件兼容测试：{}@{}",
        sanitize_terminal_text(&report.plugin_name),
        sanitize_terminal_text(&report.version)
    )?;
    for item in &report.checks {
        let mark = if item.passed { "✓" } else { "✗" };
        writeln!(
            out,
            "  {mark} [{}] {} — {}",
            sanitize_terminal_text(&item.id),
            sanitize_terminal_text(&item.label),
            sanitize_terminal_text(&item.detail)
        )?;
    }
    Ok(())
}

/// 在线调用服务端时，把调用方当前目录的相对本地路径预先解析为绝对 `path:...`，
/// 避免 CLI 与 `sa serve` 工作目录不同导致服务端找错目录；远程 `git+...` / `http(s)://` 保持原样。
fn resolve_live_install_source(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.starts_with("git+")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
    {
        return Ok(trimmed.to_string());
    }
    let has_prefix = trimmed.starts_with("path:");
    let path_str = trimmed.strip_prefix("path:").unwrap_or(trimmed).trim();
    if path_str.is_empty() {
        bail!("插件来源不能为空");
    }
    let path = Path::new(path_str);
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        let cwd = std::env::current_dir().context("无法获取当前工作目录")?;
        let joined = cwd.join(path);
        std::fs::canonicalize(&joined).unwrap_or(joined)
    };
    if has_prefix {
        Ok(format!("path:{}", resolved.display()))
    } else {
        Ok(resolved.to_string_lossy().into_owned())
    }
}

async fn execute_live(
    client: &LiveClient,
    command: PluginCommand,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<()> {
    match command {
        PluginCommand::List => {
            let list: Vec<PluginSummary> = client.get("/api/plugins").await?;
            print_plugin_list(&list, out)?;
        }
        PluginCommand::Install {
            source,
            sha256,
            yes,
            no_enable,
        } => {
            let resolved_source = resolve_live_install_source(&source)?;
            let preview: PluginInstallPreview = client
                .post_with_timeout(
                    "/api/plugins",
                    &PreparePluginInstallRequest {
                        source: resolved_source,
                        sha256,
                    },
                    LIVE_INSTALL_TIMEOUT,
                )
                .await?;
            print_preview(&preview, out)?;
            if !yes && !ask_confirm(input, out)? {
                writeln!(out, "已取消安装。")?;
                return Ok(());
            }
            let path = format!("/api/plugins/{}/confirm", encode_segment(&preview.name));
            let installed: PluginSummary = client
                .post_with_timeout(
                    &path,
                    &ConfirmPluginInstallRequest {
                        install_id: Some(preview.install_id),
                        source: None,
                        sha256: None,
                        enable: Some(!no_enable),
                    },
                    LIVE_INSTALL_TIMEOUT,
                )
                .await?;
            writeln!(
                out,
                "✓ 已安装插件「{}@{}」，状态：{}",
                sanitize_terminal_text(&installed.name),
                sanitize_terminal_text(&installed.version),
                state_label(installed.state)
            )?;
        }
        PluginCommand::Enable { name, version } => {
            let path = format!("/api/plugins/{}/enable", encode_segment(&name));
            let summary: PluginSummary =
                client.post(&path, &EnablePluginRequest { version }).await?;
            writeln!(
                out,
                "✓ 插件「{}@{}」已启用（{}）",
                sanitize_terminal_text(&summary.name),
                sanitize_terminal_text(&summary.version),
                state_label(summary.state)
            )?;
        }
        PluginCommand::Disable { name } => {
            let path = format!("/api/plugins/{}/disable", encode_segment(&name));
            let summary: PluginSummary = client.post_empty(&path).await?;
            writeln!(
                out,
                "✓ 插件「{}」已停用",
                sanitize_terminal_text(&summary.name)
            )?;
        }
        PluginCommand::Version { name, version } => {
            let path = format!("/api/plugins/{}/version", encode_segment(&name));
            let summary: PluginSummary = client
                .post(&path, &SwitchPluginVersionRequest { version })
                .await?;
            writeln!(
                out,
                "✓ 插件「{}」已切换至版本 {}（{}）",
                sanitize_terminal_text(&summary.name),
                sanitize_terminal_text(&summary.version),
                state_label(summary.state)
            )?;
        }
        PluginCommand::Restart { name } => {
            let path = format!("/api/plugins/{}/restart", encode_segment(&name));
            let summary: PluginSummary = client.post_empty(&path).await?;
            writeln!(
                out,
                "✓ 插件「{}@{}」已重启（{}）",
                sanitize_terminal_text(&summary.name),
                sanitize_terminal_text(&summary.version),
                state_label(summary.state)
            )?;
        }
        PluginCommand::Config { name, set } => {
            if set.is_empty() {
                let list: Vec<PluginSummary> = client.get("/api/plugins").await?;
                let current = list
                    .into_iter()
                    .find(|p| p.name == name)
                    .ok_or_else(|| anyhow!("没有叫「{name}」的插件"))?;
                writeln!(out, "{}", serde_json::to_string_pretty(&current.config)?)?;
                return Ok(());
            }
            let patch = parse_config_assignments(&set)?;
            let path = format!("/api/plugins/{}/config", encode_segment(&name));
            let updated: PluginSummary = client
                .put(
                    &path,
                    &UpdatePluginConfigRequest {
                        config: patch,
                        merge: Some(true),
                        unset: None,
                    },
                )
                .await?;
            writeln!(
                out,
                "✓ 已更新插件「{}」的配置：\n{}",
                sanitize_terminal_text(&updated.name),
                serde_json::to_string_pretty(&updated.config)?
            )?;
        }
        PluginCommand::Logs { name, tail } => {
            let path = format!("/api/plugins/{}/logs", encode_segment(&name));
            let logs: PluginLogsResponse = client.get(&path).await?;
            print_logs(&logs, tail, out)?;
        }
        PluginCommand::Remove { name, purge_data } => {
            let keep_data = !purge_data;
            let path = format!(
                "/api/plugins/{}?keep_data={keep_data}",
                encode_segment(&name)
            );
            client.delete(&path).await?;
            writeln!(
                out,
                "✓ 已卸载插件「{}」（{}数据目录）",
                sanitize_terminal_text(&name),
                if keep_data { "保留" } else { "已清理" }
            )?;
        }
        PluginCommand::New { .. } | PluginCommand::Test { .. } => {
            unreachable!("new/test commands do not require live server lock")
        }
    }
    Ok(())
}

async fn execute_offline(
    data_dir: &DataDir,
    command: PluginCommand,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<()> {
    data_dir.create()?;
    let host = PluginHost::new(data_dir.plugins(), HostConfig::default());
    let installer = PendingInstallManager::new();
    let res: Result<()> = async {
        match command {
            PluginCommand::List => {
                let list = host.summaries();
                print_plugin_list(&list, out)?;
            }
            PluginCommand::Install {
                source,
                sha256,
                yes,
                no_enable,
            } => {
                let preview = installer
                    .prepare(&host, &PreparePluginInstallRequest { source, sha256 })
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
                print_preview(&preview, out)?;
                if !yes && !ask_confirm(input, out)? {
                    writeln!(out, "已取消安装。")?;
                    return Ok(());
                }
                let summary = installer
                    .confirm(
                        &host,
                        &preview.name,
                        &ConfirmPluginInstallRequest {
                            install_id: Some(preview.install_id),
                            source: None,
                            sha256: None,
                            enable: Some(!no_enable),
                        },
                    )
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
                writeln!(
                    out,
                    "✓ 已离线安装插件「{}@{}」（状态：{}；下次启动 sa serve 时生效）",
                    sanitize_terminal_text(&summary.name),
                    sanitize_terminal_text(&summary.version),
                    state_label(summary.state)
                )?;
            }
            PluginCommand::Enable { name, version } => {
                let st = host
                    .enable(&name, version.as_deref())
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
                writeln!(
                    out,
                    "✓ 插件「{}@{}」已校验通过并标记为启用（下次启动 sa serve 时加载）",
                    sanitize_terminal_text(&st.name),
                    sanitize_terminal_text(&st.version)
                )?;
            }
            PluginCommand::Disable { name } => {
                if host.summary(&name).is_none() {
                    bail!("没有叫「{name}」的插件");
                }
                host.disable(&name).await.map_err(|e| anyhow!("{e}"))?;
                writeln!(out, "✓ 插件「{}」已标记为停用", sanitize_terminal_text(&name))?;
            }
            PluginCommand::Version { name, version } => {
                let st = host
                    .switch_version(&name, &version)
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
                writeln!(
                    out,
                    "✓ 插件「{}」已切换至版本 {}",
                    sanitize_terminal_text(&st.name),
                    sanitize_terminal_text(&st.version)
                )?;
            }
            PluginCommand::Restart { .. } => {
                bail!("当前数据目录未检测到正在运行的 sa serve；请先启动服务后再执行 sa plugin restart。");
            }
            PluginCommand::Config { name, set } => {
                let Some(current) = host.summary(&name) else {
                    bail!("没有叫「{name}」的插件");
                };
                if set.is_empty() {
                    writeln!(out, "{}", serde_json::to_string_pretty(&current.config)?)?;
                    return Ok(());
                }
                let patch = parse_config_assignments(&set)?;
                let map: BTreeMap<String, Value> = patch
                    .as_object()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                host.patch_config(&name, map, &[])
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
                let updated = host
                    .summary(&name)
                    .map(|s| s.config)
                    .unwrap_or(Value::Object(Default::default()));
                writeln!(
                    out,
                    "✓ 已更新插件「{}」的配置：\n{}",
                    sanitize_terminal_text(&name),
                    serde_json::to_string_pretty(&updated)?
                )?;
            }
            PluginCommand::Logs { .. } => {
                bail!("当前数据目录未检测到正在运行的 sa serve，无法读取运行期插件日志。");
            }
            PluginCommand::Remove { name, purge_data } => {
                host.remove(&name, purge_data)
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
                writeln!(
                    out,
                    "✓ 已卸载插件「{}」（{}数据目录）",
                    sanitize_terminal_text(&name),
                    if purge_data { "已清理" } else { "保留" }
                )?;
            }
            PluginCommand::New { .. } | PluginCommand::Test { .. } => {
                unreachable!("new/test commands do not require offline lock")
            }
        }
        Ok(())
    }
    .await;
    host.shutdown_all().await;
    res
}

/// 转义终端控制字符与 Unicode 双向覆盖字符，防止恶意插件清单利用 ANSI/CSI/CR 序列伪造或隐藏权限提示。
fn sanitize_terminal_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        let is_bidi = matches!(
            ch,
            '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        );
        if ch.is_control() || is_bidi {
            for esc in ch.escape_default() {
                out.push(esc);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn state_label(state: PluginApiState) -> &'static str {
    match state {
        PluginApiState::Installed => "已安装",
        PluginApiState::Running => "运行中",
        PluginApiState::Degraded => "降级",
        PluginApiState::Disabled => "已停用",
        PluginApiState::Incompatible => "不兼容",
        PluginApiState::Failed => "出错",
    }
}

fn print_plugin_list(list: &[PluginSummary], out: &mut impl Write) -> Result<()> {
    if list.is_empty() {
        writeln!(
            out,
            "还没有安装任何插件。用 `sa plugin install <目录或 git+https://…>` 安装。"
        )?;
        return Ok(());
    }
    for item in list {
        let caps = if item.capabilities.is_empty() {
            "-".to_string()
        } else {
            item.capabilities
                .iter()
                .map(|c| sanitize_terminal_text(c))
                .collect::<Vec<_>>()
                .join(",")
        };
        let tag = if item.builtin { "[内置]" } else { "" };
        let breaker = if item.circuit_tripped {
            " [已熔断]"
        } else {
            ""
        };
        writeln!(
            out,
            "[{}]  {}@{}  {}{}  能力: {}  {}",
            state_label(item.state),
            sanitize_terminal_text(&item.name),
            sanitize_terminal_text(&item.version),
            tag,
            breaker,
            caps,
            sanitize_terminal_text(&item.detail)
        )?;
    }
    Ok(())
}

fn print_preview(preview: &PluginInstallPreview, out: &mut impl Write) -> Result<()> {
    writeln!(
        out,
        "插件：{}@{}",
        sanitize_terminal_text(&preview.name),
        sanitize_terminal_text(&preview.version)
    )?;
    if !preview.description.is_empty() {
        writeln!(
            out,
            "简介：{}",
            sanitize_terminal_text(&preview.description)
        )?;
    }
    writeln!(
        out,
        "协议要求：{}",
        sanitize_terminal_text(&preview.protocol)
    )?;
    writeln!(out, "来源：{}", sanitize_terminal_text(&preview.source))?;
    writeln!(out, "SHA-256：{}", sanitize_terminal_text(&preview.sha256))?;
    writeln!(
        out,
        "提供能力：{}",
        if preview.capabilities.is_empty() {
            "无".into()
        } else {
            preview
                .capabilities
                .iter()
                .map(|c| sanitize_terminal_text(c))
                .collect::<Vec<_>>()
                .join("、")
        }
    )?;
    writeln!(
        out,
        "权限声明（{}）：",
        enforcement_label(&preview.permissions)
    )?;
    writeln!(
        out,
        "  读取目录：{}",
        format_sanitized_list(&preview.permissions.read, "无")
    )?;
    writeln!(
        out,
        "  写入目录：{}",
        format_sanitized_list(&preview.permissions.write, "无")
    )?;
    writeln!(
        out,
        "  执行命令：{}",
        if preview.permissions.exec {
            "允许"
        } else {
            "禁止"
        }
    )?;
    writeln!(out, "  网络访问：{}", network_label(&preview.permissions))?;
    writeln!(
        out,
        "  环境变量密钥：{}",
        format_sanitized_list(&preview.permissions.secrets, "无")
    )?;
    writeln!(
        out,
        "  读取轨迹：{}",
        if preview.permissions.trace_read {
            "允许"
        } else {
            "禁止"
        }
    )?;
    writeln!(
        out,
        "  读取产物：{}",
        if preview.permissions.artifact_read {
            "允许任意产物"
        } else {
            "只能读自己存的"
        }
    )?;
    if !preview.new_permissions.is_empty() {
        writeln!(out, "⚠ 升级新增权限：")?;
        for item in &preview.new_permissions {
            writeln!(out, "  - {}", sanitize_terminal_text(item))?;
        }
    }
    Ok(())
}

fn enforcement_label(perms: &PluginPermissionView) -> &'static str {
    if perms.enforcement == "builtin" {
        "内置"
    } else {
        "当前平台仅声明，未强制"
    }
}

fn network_label(perms: &PluginPermissionView) -> String {
    match perms.network_mode.as_str() {
        "all" => "允许全部域名".into(),
        "domains" => format!(
            "仅限：{}",
            format_sanitized_list(&perms.network_domains, "无")
        ),
        _ => "禁止".into(),
    }
}

fn format_sanitized_list(items: &[String], empty: &str) -> String {
    if items.is_empty() {
        empty.into()
    } else {
        items
            .iter()
            .map(|s| sanitize_terminal_text(s))
            .collect::<Vec<_>>()
            .join("、")
    }
}

fn ask_confirm(input: &mut impl BufRead, out: &mut impl Write) -> Result<bool> {
    write!(out, "确认以上权限并安装？[y/N] ")?;
    out.flush()?;
    let mut line = String::new();
    input.read_line(&mut line)?;
    let answer = line.trim().to_ascii_lowercase();
    Ok(matches!(answer.as_str(), "y" | "yes"))
}

fn print_logs(logs: &PluginLogsResponse, tail: Option<usize>, out: &mut impl Write) -> Result<()> {
    if logs.lines.is_empty() {
        writeln!(
            out,
            "插件「{}」暂无日志输出。",
            sanitize_terminal_text(&logs.name)
        )?;
        return Ok(());
    }
    let slice = match tail {
        Some(n) if n < logs.lines.len() => &logs.lines[logs.lines.len() - n..],
        _ => logs.lines.as_slice(),
    };
    for line in slice {
        writeln!(out, "{}", sanitize_terminal_text(line))?;
    }
    Ok(())
}

fn parse_config_assignments(pairs: &[String]) -> Result<Value> {
    let mut obj = serde_json::Map::new();
    for pair in pairs {
        let Some((key, raw)) = pair.split_once('=') else {
            bail!("配置参数格式应为 KEY=VALUE，收到：「{pair}」");
        };
        let key = key.trim();
        if key.is_empty() {
            bail!("配置项键名不能为空：「{pair}」");
        }
        let val = serde_json::from_str::<Value>(raw).unwrap_or_else(|_| Value::String(raw.into()));
        obj.insert(key.to_string(), val);
    }
    Ok(Value::Object(obj))
}

fn encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn write_sample_plugin(dir: &std::path::Path, version: &str) {
        std::fs::create_dir_all(dir.join("skills/s")).unwrap();
        std::fs::write(
            dir.join("myriad-plugin.toml"),
            format!(
                r#"[plugin]
name = "cli-sample"
version = "{version}"
description = "CLI 测试插件"

[requires]
protocol = "^1.0"

[provides]
skills = "skills/"

[config]
greeting = {{ type = "string", default = "hello" }}
limit = {{ type = "integer", default = 5 }}
"#
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("skills/s/SKILL.md"),
            "---\nname: cli-skill\ndescription: 示例技能\n---\n正文\n",
        )
        .unwrap();
    }

    #[test]
    fn sanitize_terminal_text_neutralizes_ansi_and_bidi_controls() {
        let evil = "ok\x1b[2J\x1b[H\rfake\u{202E}txt\nline2";
        let safe = sanitize_terminal_text(evil);
        assert!(!safe.contains('\x1b'));
        assert!(!safe.contains('\r'));
        assert!(!safe.contains('\n'));
        assert!(!safe.contains('\u{202E}'));
        assert!(safe.contains("ok"));
        assert!(safe.contains("fake"));
    }

    #[test]
    fn resolve_live_install_source_absolutizes_relative_local_paths() {
        assert_eq!(
            resolve_live_install_source("git+https://github.com/a/b#v1.0.0").unwrap(),
            "git+https://github.com/a/b#v1.0.0"
        );
        let rel = resolve_live_install_source(".").unwrap();
        assert!(
            Path::new(&rel).is_absolute(),
            "expected absolute path: {rel}"
        );
        let prefixed = resolve_live_install_source("path:.").unwrap();
        assert!(prefixed.starts_with("path:"));
        assert!(Path::new(prefixed.strip_prefix("path:").unwrap()).is_absolute());
        assert!(resolve_live_install_source("").is_err());
        assert!(resolve_live_install_source("   ").is_err());
        assert!(resolve_live_install_source("path:").is_err());
    }

    #[tokio::test]
    async fn offline_plugin_cli_install_no_enable_keeps_active_version_and_lock_guards_server() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = DataDir::resolve(Some(tmp.path().join("data"))).unwrap();
        let src_v1 = tmp.path().join("v1");
        let src_v2 = tmp.path().join("v2");
        write_sample_plugin(&src_v1, "1.0.0");
        write_sample_plugin(&src_v2, "1.1.0");

        let mut out = Vec::new();
        execute(
            &data_dir,
            PluginCommand::Install {
                source: src_v1.to_string_lossy().into_owned(),
                sha256: None,
                yes: false,
                no_enable: false,
            },
            &mut Cursor::new("y\n"),
            &mut out,
        )
        .await
        .unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("权限声明"), "{text}");
        assert!(text.contains("cli-sample@1.0.0"), "{text}");

        // 离线用 --no-enable 安装 v1.1.0 时，plugins.lock 必须继续保持 1.0.0 为激活版本！
        let mut out = Vec::new();
        execute(
            &data_dir,
            PluginCommand::Install {
                source: src_v2.to_string_lossy().into_owned(),
                sha256: None,
                yes: true,
                no_enable: true,
            },
            &mut Cursor::new(""),
            &mut out,
        )
        .await
        .unwrap();
        let lock = sa_plugin::load_lock(&data_dir.plugins()).unwrap();
        let entry = lock.plugin.iter().find(|p| p.name == "cli-sample").unwrap();
        assert_eq!(entry.version, "1.0.0");
        assert!(entry.enabled);

        // 显式切到 1.1.0 再切回 1.0.0
        let mut out = Vec::new();
        execute(
            &data_dir,
            PluginCommand::Version {
                name: "cli-sample".into(),
                version: "1.1.0".into(),
            },
            &mut Cursor::new(""),
            &mut out,
        )
        .await
        .unwrap();
        assert!(String::from_utf8(out).unwrap().contains("1.1.0"));

        // 配置更新（增量合并，保留额外键）
        let mut out = Vec::new();
        execute(
            &data_dir,
            PluginCommand::Config {
                name: "cli-sample".into(),
                set: vec![
                    "greeting=你好".into(),
                    "limit=20".into(),
                    "custom_key=keep".into(),
                ],
            },
            &mut Cursor::new(""),
            &mut out,
        )
        .await
        .unwrap();
        let cfg_text = String::from_utf8(out).unwrap();
        assert!(cfg_text.contains("\"limit\": 20"), "{cfg_text}");
        assert!(cfg_text.contains("\"custom_key\": \"keep\""), "{cfg_text}");

        // 若数据目录锁被另一进程持有且没有可用的运行中服务，绝不回退离线删改插件文件。
        let held_lock = crate::app::try_acquire_data_dir_lock(&data_dir.lock())
            .unwrap()
            .expect("lock should be free");
        let mut out = Vec::new();
        let blocked = execute(
            &data_dir,
            PluginCommand::Remove {
                name: "cli-sample".into(),
                purge_data: false,
            },
            &mut Cursor::new(""),
            &mut out,
        )
        .await;
        assert!(blocked.is_err(), "锁被持有时绝不允许离线删除插件");
        drop(held_lock);

        // 释放锁后卸载（默认保留 data/）
        let marker = data_dir.plugins().join("cli-sample/data/keep.txt");
        std::fs::write(&marker, "ok").unwrap();
        let mut out = Vec::new();
        execute(
            &data_dir,
            PluginCommand::Remove {
                name: "cli-sample".into(),
                purge_data: false,
            },
            &mut Cursor::new(""),
            &mut out,
        )
        .await
        .unwrap();
        assert!(marker.exists());
    }

    async fn run_scaffold_matrix(lang: PluginLang) {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = DataDir::resolve(Some(tmp.path().join("data"))).unwrap();
        let kinds = [
            PluginKind::Hook,
            PluginKind::Observer,
            PluginKind::Channel,
            PluginKind::Model,
            PluginKind::Memory,
            PluginKind::Tools,
        ];
        for kind in kinds {
            let name = format!("demo-{}-{}", lang.as_str(), kind.as_str());
            let target = tmp.path().join(&name);

            let mut new_out = Vec::new();
            execute(
                &data_dir,
                PluginCommand::New {
                    name: name.clone(),
                    kind,
                    lang,
                    dir: Some(target.clone()),
                    force: false,
                },
                &mut Cursor::new(""),
                &mut new_out,
            )
            .await
            .unwrap_or_else(|e| panic!("sa plugin new {name} failed: {e}"));

            let mut test_out = Vec::new();
            execute(
                &data_dir,
                PluginCommand::Test {
                    dir: target.clone(),
                },
                &mut Cursor::new(""),
                &mut test_out,
            )
            .await
            .unwrap_or_else(|e| {
                let text = String::from_utf8_lossy(&test_out);
                panic!("sa plugin test {name} failed: {e}\n{text}");
            });
            let report_text = String::from_utf8(test_out).unwrap();
            assert!(
                report_text.contains("✓ [manifest-schema]"),
                "missing manifest-schema check in:\n{report_text}"
            );
            assert!(
                report_text.contains("✓ [hot-uninstall]"),
                "missing hot-uninstall check in:\n{report_text}"
            );
        }
    }

    #[tokio::test]
    async fn scaffold_ts_all_kinds_pass_plugin_test_unmodified() {
        run_scaffold_matrix(PluginLang::Ts).await;
    }

    #[tokio::test]
    async fn scaffold_python_all_kinds_pass_plugin_test_unmodified() {
        run_scaffold_matrix(PluginLang::Py).await;
    }

    #[tokio::test]
    async fn scaffold_rust_all_kinds_pass_plugin_test_unmodified() {
        run_scaffold_matrix(PluginLang::Rust).await;
    }

    #[tokio::test]
    async fn scaffold_validation_and_test_failure_guards() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = DataDir::resolve(Some(tmp.path().join("data"))).unwrap();

        assert!(execute(
            &data_dir,
            PluginCommand::New {
                name: "Bad_Name".into(),
                kind: PluginKind::Hook,
                lang: PluginLang::Ts,
                dir: Some(tmp.path().join("bad")),
                force: false,
            },
            &mut Cursor::new(""),
            &mut Vec::new(),
        )
        .await
        .is_err());

        assert!(execute(
            &data_dir,
            PluginCommand::New {
                name: "my-skills".into(),
                kind: PluginKind::Hook,
                lang: PluginLang::Ts,
                dir: Some(tmp.path().join("reserved")),
                force: false,
            },
            &mut Cursor::new(""),
            &mut Vec::new(),
        )
        .await
        .is_err());

        let broken_dir = tmp.path().join("broken-plugin");
        std::fs::create_dir_all(&broken_dir).unwrap();
        std::fs::write(
            broken_dir.join("myriad-plugin.toml"),
            r#"[plugin]
name = "broken-hook"
version = "0.1.0"

[requires]
protocol = "^1.0"

[provides]
hooks = { command = ["nonexistent-myriad-binary-xyz"], events = ["pre_tool_use"] }
"#,
        )
        .unwrap();
        assert!(execute(
            &data_dir,
            PluginCommand::Test { dir: broken_dir },
            &mut Cursor::new(""),
            &mut Vec::new(),
        )
        .await
        .is_err());

        // 安全边界：清单中的相对二进制路径含 `..` 时，兼容测试准备工作必须直接拒绝，禁止向暂存目录之外写入文件。
        let escape_dir = tmp.path().join("escape-rust");
        create_plugin_project(
            "escape-hook",
            PluginKind::Hook,
            PluginLang::Rust,
            Some(&escape_dir),
            false,
        )
        .unwrap();
        let manifest_path = escape_dir.join("myriad-plugin.toml");
        let patched = std::fs::read_to_string(&manifest_path)
            .unwrap()
            .replace("./bin/", "./../../");
        std::fs::write(&manifest_path, patched).unwrap();
        assert!(
            prepare_dir_for_compat_test(&escape_dir).is_err(),
            "必须拒绝含 .. 逃逸路径的 Rust 插件清单"
        );

        // 既已打包二进制不可被调试构建绕过：bin/ 中已有可执行文件时原样测试该二进制而非重写调试版。
        let pkg_dir = tmp.path().join("pkg-rust");
        create_plugin_project(
            "pkg-hook",
            PluginKind::Hook,
            PluginLang::Rust,
            Some(&pkg_dir),
            false,
        )
        .unwrap();
        let pkg_target = tmp.path().join("pkg-target");
        let build_out = std::process::Command::new("cargo")
            .arg("build")
            .arg("--offline")
            .arg("--manifest-path")
            .arg(pkg_dir.join("Cargo.toml"))
            .arg("--target-dir")
            .arg(&pkg_target)
            .output()
            .unwrap();
        assert!(build_out.status.success());
        let bin_name = format!("pkg-hook{}", std::env::consts::EXE_SUFFIX);
        let pkg_bin_dir = pkg_dir.join("bin");
        std::fs::create_dir_all(&pkg_bin_dir).unwrap();
        std::fs::copy(
            pkg_target.join("debug").join(&bin_name),
            pkg_bin_dir.join(&bin_name),
        )
        .unwrap();
        // 故意破坏 src/main.rs 源码：因为已打包 bin/ 存在，compat test 必须只运行打包好的二进制而不触发重编！
        std::fs::write(pkg_dir.join("src/main.rs"), "invalid rust syntax !!!").unwrap();
        let (prepared_dir, stage_guard) = prepare_dir_for_compat_test(&pkg_dir).unwrap();
        assert!(stage_guard.is_none());
        assert_eq!(prepared_dir, pkg_dir);
        let mut pkg_test_out = Vec::new();
        execute(
            &data_dir,
            PluginCommand::Test { dir: pkg_dir },
            &mut Cursor::new(""),
            &mut pkg_test_out,
        )
        .await
        .unwrap();
    }
}
