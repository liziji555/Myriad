//! `sa plugin` 命令行管理入口（docs/框架/05-接口.md 第 3、5 节，P2-7）：
//!
//! - 若当前数据目录对应的 `sa serve` 正在运行，优先通过 `/api/plugins…` 在线热操作（实时推送 `plugin.updated` 事件）；
//! - 若服务未运行，直接离线操作 `<数据目录>/plugins/` 与 `plugins.lock`，方便在服务器上运维或脚本自动化。

use crate::config::Config;
use crate::paths::DataDir;
use anyhow::{anyhow, bail, Context, Result};
use sa_plugin::{HostConfig, PendingInstallManager, PluginHost};
use sa_protocol::{
    ApiError, ConfirmPluginInstallRequest, EnablePluginRequest, PluginApiState,
    PluginInstallPreview, PluginLogsResponse, PluginPermissionView, PluginSummary,
    PreparePluginInstallRequest, SwitchPluginVersionRequest, UpdatePluginConfigRequest,
};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::process::ExitCode;
use std::time::Duration;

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
    async fn detect(data_dir: &DataDir) -> Option<Self> {
        let token_path = data_dir.token();
        if !token_path.is_file() {
            return None;
        }
        let token = std::fs::read_to_string(&token_path)
            .ok()?
            .trim()
            .to_string();
        if token.len() < 32 {
            return None;
        }
        let config = Config::load_or_default(&data_dir.config()).ok()?;
        let host = match config.server.host {
            h if h.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
            h => h,
        };
        let addr = SocketAddr::new(host, config.server.port);
        let base = format!("http://{addr}");
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .connect_timeout(Duration::from_secs(2))
            .build()
            .ok()?;
        // 用本数据目录的令牌探测 `/api/plugins`，确保端口上听着的是同一个数据目录对应的服务。
        let resp = http
            .get(format!("{base}/api/plugins"))
            .bearer_auth(&token)
            .send()
            .await
            .ok()?;
        if resp.status().is_success() {
            Some(Self { base, token, http })
        } else {
            None
        }
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let resp = self
            .http
            .get(format!("{}{}", self.base, path))
            .bearer_auth(&self.token)
            .send()
            .await
            .context("请求本机服务失败")?;
        decode_response(resp).await
    }

    async fn post<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T> {
        let resp = self
            .http
            .post(format!("{}{}", self.base, path))
            .bearer_auth(&self.token)
            .json(body)
            .send()
            .await
            .context("请求本机服务失败")?;
        decode_response(resp).await
    }

    async fn post_empty<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let resp = self
            .http
            .post(format!("{}{}", self.base, path))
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
        anyhow!("{}（HTTP {}）", err.message, status.as_u16())
    } else if !text.trim().is_empty() {
        anyhow!("{}（HTTP {}）", text.trim(), status.as_u16())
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
    if let Some(client) = LiveClient::detect(data_dir).await {
        return execute_live(&client, command, input, out).await;
    }
    execute_offline(data_dir, command, input, out).await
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
            let preview: PluginInstallPreview = client
                .post(
                    "/api/plugins",
                    &PreparePluginInstallRequest { source, sha256 },
                )
                .await?;
            print_preview(&preview, out)?;
            if !yes && !ask_confirm(input, out)? {
                writeln!(out, "已取消安装。")?;
                return Ok(());
            }
            let path = format!("/api/plugins/{}/confirm", encode_segment(&preview.name));
            let installed: PluginSummary = client
                .post(
                    &path,
                    &ConfirmPluginInstallRequest {
                        install_id: Some(preview.install_id),
                        source: None,
                        sha256: None,
                        enable: Some(!no_enable),
                    },
                )
                .await?;
            writeln!(
                out,
                "✓ 已安装插件「{}@{}」，状态：{}",
                installed.name,
                installed.version,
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
                summary.name,
                summary.version,
                state_label(summary.state)
            )?;
        }
        PluginCommand::Disable { name } => {
            let path = format!("/api/plugins/{}/disable", encode_segment(&name));
            let summary: PluginSummary = client.post_empty(&path).await?;
            writeln!(out, "✓ 插件「{}」已停用", summary.name)?;
        }
        PluginCommand::Version { name, version } => {
            let path = format!("/api/plugins/{}/version", encode_segment(&name));
            let summary: PluginSummary = client
                .post(&path, &SwitchPluginVersionRequest { version })
                .await?;
            writeln!(
                out,
                "✓ 插件「{}」已切换至版本 {}（{}）",
                summary.name,
                summary.version,
                state_label(summary.state)
            )?;
        }
        PluginCommand::Restart { name } => {
            let path = format!("/api/plugins/{}/restart", encode_segment(&name));
            let summary: PluginSummary = client.post_empty(&path).await?;
            writeln!(
                out,
                "✓ 插件「{}@{}」已重启（{}）",
                summary.name,
                summary.version,
                state_label(summary.state)
            )?;
        }
        PluginCommand::Config { name, set } => {
            let list: Vec<PluginSummary> = client.get("/api/plugins").await?;
            let current = list
                .into_iter()
                .find(|p| p.name == name)
                .ok_or_else(|| anyhow!("没有叫「{name}」的插件"))?;
            if set.is_empty() {
                writeln!(out, "{}", serde_json::to_string_pretty(&current.config)?)?;
                return Ok(());
            }
            let merged = apply_config_assignments(&current.config, &set)?;
            let path = format!("/api/plugins/{}/config", encode_segment(&name));
            let updated: PluginSummary = client
                .put(&path, &UpdatePluginConfigRequest { config: merged })
                .await?;
            writeln!(
                out,
                "✓ 已更新插件「{}」的配置：\n{}",
                updated.name,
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
                "✓ 已卸载插件「{name}」（{}数据目录）",
                if keep_data { "保留" } else { "已清理" }
            )?;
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
                    summary.name,
                    summary.version,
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
                    st.name, st.version
                )?;
            }
            PluginCommand::Disable { name } => {
                if host.summary(&name).is_none() {
                    bail!("没有叫「{name}」的插件");
                }
                host.disable(&name).await.map_err(|e| anyhow!("{e}"))?;
                writeln!(out, "✓ 插件「{name}」已标记为停用")?;
            }
            PluginCommand::Version { name, version } => {
                let st = host
                    .switch_version(&name, &version)
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
                writeln!(out, "✓ 插件「{}」已切换至版本 {}", st.name, st.version)?;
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
                let merged = apply_config_assignments(&current.config, &set)?;
                let map: BTreeMap<String, Value> = merged
                    .as_object()
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                host.set_config(&name, map)
                    .await
                    .map_err(|e| anyhow!("{e}"))?;
                writeln!(
                    out,
                    "✓ 已更新插件「{name}」的配置：\n{}",
                    serde_json::to_string_pretty(&merged)?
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
                    "✓ 已卸载插件「{name}」（{}数据目录）",
                    if purge_data { "已清理" } else { "保留" }
                )?;
            }
        }
        Ok(())
    }
    .await;
    host.shutdown_all().await;
    res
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
            item.capabilities.join(",")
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
            item.name,
            item.version,
            tag,
            breaker,
            caps,
            item.detail
        )?;
    }
    Ok(())
}

fn print_preview(preview: &PluginInstallPreview, out: &mut impl Write) -> Result<()> {
    writeln!(out, "插件：{}@{}", preview.name, preview.version)?;
    if !preview.description.is_empty() {
        writeln!(out, "简介：{}", preview.description)?;
    }
    writeln!(out, "协议要求：{}", preview.protocol)?;
    writeln!(out, "来源：{}", preview.source)?;
    writeln!(out, "SHA-256：{}", preview.sha256)?;
    writeln!(
        out,
        "提供能力：{}",
        if preview.capabilities.is_empty() {
            "无".into()
        } else {
            preview.capabilities.join("、")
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
        format_list(&preview.permissions.read, "无")
    )?;
    writeln!(
        out,
        "  写入目录：{}",
        format_list(&preview.permissions.write, "无")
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
        format_list(&preview.permissions.secrets, "无")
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
    if !preview.new_permissions.is_empty() {
        writeln!(out, "⚠ 升级新增权限：")?;
        for item in &preview.new_permissions {
            writeln!(out, "  - {item}")?;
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
        "domains" => format!("仅限：{}", perms.network_domains.join("、")),
        _ => "禁止".into(),
    }
}

fn format_list(items: &[String], empty: &str) -> String {
    if items.is_empty() {
        empty.into()
    } else {
        items.join("、")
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
        writeln!(out, "插件「{}」暂无日志输出。", logs.name)?;
        return Ok(());
    }
    let slice = match tail {
        Some(n) if n < logs.lines.len() => &logs.lines[logs.lines.len() - n..],
        _ => logs.lines.as_slice(),
    };
    for line in slice {
        writeln!(out, "{line}")?;
    }
    Ok(())
}

fn apply_config_assignments(base: &Value, pairs: &[String]) -> Result<Value> {
    let mut obj = base.as_object().cloned().unwrap_or_default();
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

    #[tokio::test]
    async fn offline_plugin_cli_install_config_switch_and_remove() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = DataDir::resolve(Some(tmp.path().join("data"))).unwrap();
        let src_v1 = tmp.path().join("v1");
        let src_v2 = tmp.path().join("v2");
        write_sample_plugin(&src_v1, "1.0.0");
        write_sample_plugin(&src_v2, "1.1.0");

        let mut out = Vec::new();
        execute_offline(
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

        // 安装 v1.1.0 并切回 1.0.0
        let mut out = Vec::new();
        execute_offline(
            &data_dir,
            PluginCommand::Install {
                source: src_v2.to_string_lossy().into_owned(),
                sha256: None,
                yes: true,
                no_enable: false,
            },
            &mut Cursor::new(""),
            &mut out,
        )
        .await
        .unwrap();

        let mut out = Vec::new();
        execute_offline(
            &data_dir,
            PluginCommand::Version {
                name: "cli-sample".into(),
                version: "1.0.0".into(),
            },
            &mut Cursor::new(""),
            &mut out,
        )
        .await
        .unwrap();
        assert!(String::from_utf8(out).unwrap().contains("1.0.0"));

        // 配置更新
        let mut out = Vec::new();
        execute_offline(
            &data_dir,
            PluginCommand::Config {
                name: "cli-sample".into(),
                set: vec!["greeting=你好".into(), "limit=20".into()],
            },
            &mut Cursor::new(""),
            &mut out,
        )
        .await
        .unwrap();
        let cfg_text = String::from_utf8(out).unwrap();
        assert!(cfg_text.contains("\"limit\": 20"), "{cfg_text}");

        // 卸载（默认保留 data/）
        let marker = data_dir.plugins().join("cli-sample/data/keep.txt");
        std::fs::write(&marker, "ok").unwrap();
        let mut out = Vec::new();
        execute_offline(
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
}
