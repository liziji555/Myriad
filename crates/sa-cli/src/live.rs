//! 连运行中的 `sa serve`：数据目录的独占锁（`serve.lock`）被别的进程拿着时，
//! 读它公布的 `server.addr`，先无鉴权核对 `/api/health`，再带令牌走 HTTP 接口。
//! `sa plugin`、`sa evolve`、`sa replay` 共用。

use crate::paths::DataDir;
use anyhow::{anyhow, bail, Context, Result};
use sa_protocol::{ApiError, Health};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::net::SocketAddr;
use std::time::Duration;

/// 默认单次在线 API 请求超时。
pub(crate) const LIVE_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// 先试着拿数据目录的独占锁：拿到了说明没有服务在跑，返回 `None`，调用方离线直接读写数据库；
/// 锁被占着就连上运行中的服务。
#[cfg(feature = "evolution")]
pub(crate) async fn connect_unless_free(data_dir: &DataDir) -> Result<Option<LiveClient>> {
    data_dir.create()?;
    match crate::app::try_acquire_data_dir_lock(&data_dir.lock())? {
        Some(_free) => Ok(None),
        None => Ok(Some(LiveClient::connect_locked_server(data_dir).await?)),
    }
}

pub(crate) struct LiveClient {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl LiveClient {
    /// 仅在确认 `serve.lock` 已被运行中进程持有后调用：读取该数据目录写出的实际监听地址，
    /// 先以无鉴权 `/api/health` 确认对端确实是 Myriad，再携带令牌连接。
    pub(crate) async fn connect_locked_server(data_dir: &DataDir) -> Result<Self> {
        let addr_path = data_dir.server_addr();
        let raw_addr = std::fs::read_to_string(&addr_path).map_err(|_| {
            anyhow!(
                "数据目录正被另一个 sa 进程占用，但未发现运行中的 HTTP 服务监听地址（{}）；\
                 若正在运行 sa chat/sa task 请先退出后再操作，或确认 sa serve 已正常启动。",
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
        // 没有内置加密后端的 rustls 需要先选一个；已经选过时返回 Err，可以忽略。
        let _ = rustls::crypto::ring::default_provider().install_default();
        // 进化进程连服务时带上身份，服务也按进化进程对待它。
        let mut headers = reqwest::header::HeaderMap::new();
        if sa_engine::Role::from_env() == sa_engine::Role::Evolution {
            headers.insert(
                "x-myriad-role",
                reqwest::header::HeaderValue::from_static("evolution"),
            );
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(2))
            // 服务只在本机地址上听，令牌不能经过系统代理。
            .no_proxy()
            .default_headers(headers)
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

    pub(crate) async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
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

    pub(crate) async fn post_with_timeout<B: Serialize, T: DeserializeOwned>(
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

    pub(crate) async fn post<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        self.post_with_timeout(path, body, LIVE_REQUEST_TIMEOUT)
            .await
    }

    pub(crate) async fn post_empty<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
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

    pub(crate) async fn put<B: Serialize, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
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

    pub(crate) async fn delete(&self, path: &str) -> Result<()> {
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

pub(crate) async fn decode_response<T: DeserializeOwned>(resp: reqwest::Response) -> Result<T> {
    if resp.status().is_success() {
        return resp.json::<T>().await.context("解析服务返回的 JSON 失败");
    }
    Err(extract_error(resp).await)
}

pub(crate) async fn extract_error(resp: reqwest::Response) -> anyhow::Error {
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

/// 转义终端控制字符与 Unicode 双向覆盖字符，防止恶意插件清单利用 ANSI/CSI/CR 序列伪造或隐藏权限提示。
pub(crate) fn sanitize_terminal_text(raw: &str) -> String {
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

/// 路径段和查询参数里的值按百分号编码。
pub(crate) fn encode_segment(s: &str) -> String {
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
