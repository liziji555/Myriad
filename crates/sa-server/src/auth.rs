use crate::error::AppError;
use crate::AppState;
use axum::extract::{Query, Request, State};
use axum::http::header::{AUTHORIZATION, COOKIE, HOST, LOCATION, ORIGIN, SET_COOKIE};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{Html, IntoResponse, Response};
use serde::Deserialize;

const COOKIE_NAME: &str = "sa_token";

/// Cookie 不分端口：同一台电脑上 `127.0.0.1:4517` 的本机服务和 `127.0.0.1:随便` 的隧道
/// 会互相覆盖同名 Cookie。所以名字里带上浏览器看到的端口。
fn cookie_name(headers: &HeaderMap) -> String {
    let port = headers
        .get(HOST)
        .and_then(|v| v.to_str().ok())
        .and_then(|host| host.rsplit_once(':'))
        .map(|(_, port)| port)
        .filter(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()));
    match port {
        Some(port) => format!("{COOKIE_NAME}_{port}"),
        None => COOKIE_NAME.to_string(),
    }
}

pub async fn require_token(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, AppError> {
    match presented_token(request.headers()) {
        Some(token) if tokens_match(token, &state.token) => {
            if !same_origin_mutation(&request) {
                return Err(AppError::new(
                    StatusCode::FORBIDDEN,
                    "forbidden",
                    "拒绝跨源请求",
                ));
            }
            Ok(next.run(request).await)
        }
        _ => Err(AppError::unauthorized()),
    }
}

/// 判断 `host[:port]`（支持 `localhost`、`127.x.x.x`、`[::1]`）是否指向本机回环地址。
fn is_loopback_authority(authority: &str) -> bool {
    let authority = authority.trim();
    if authority.is_empty() || authority.contains(['/', '\\', '@', '?', '#']) {
        return false;
    }
    let host = if let Some(rest) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = rest.split_once(']') else {
            return false;
        };
        if !tail.is_empty() {
            let Some(port) = tail.strip_prefix(':') else {
                return false;
            };
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return false;
            }
        }
        ipv6
    } else if let Some((h, port)) = authority.rsplit_once(':') {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        h
    } else {
        authority
    };
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

/// 浏览器发来的会改状态的请求，只认同一个源（协议 + 主机 + 端口都对得上），
/// 以及本机回环地址之间的跨端口请求（如 Vite 开发服务器 `localhost:5173` 调 `127.0.0.1:4517`）。
/// 非浏览器客户端不带 `Origin` 和 `Sec-Fetch-Site`，不受影响。
fn same_origin_mutation(request: &Request) -> bool {
    if matches!(
        *request.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    ) {
        return true;
    }
    let headers = request.headers();
    let host = headers.get(HOST).and_then(|value| value.to_str().ok());
    let origin_authority = headers
        .get(ORIGIN)
        .and_then(|value| value.to_str().ok())
        .and_then(|origin| {
            origin
                .strip_prefix("http://")
                .or_else(|| origin.strip_prefix("https://"))
        });

    if let (Some(origin_auth), Some(host_val)) = (origin_authority, host) {
        if is_loopback_authority(origin_auth) && is_loopback_authority(host_val) {
            return true;
        }
    }

    if let Some(site) = headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
    {
        if !matches!(site, "same-origin" | "none") {
            return false;
        }
    }
    if headers.get(ORIGIN).is_some() {
        let (Some(origin_auth), Some(host_val)) = (origin_authority, host) else {
            return false;
        };
        if !origin_auth.eq_ignore_ascii_case(host_val) {
            return false;
        }
    }
    true
}

#[derive(Deserialize)]
pub struct ExchangeQuery {
    token: Option<String>,
}

/// `GET /auth?token=…`：令牌正确就写入 Cookie 并跳回首页，这样令牌不会留在地址栏里。
pub async fn exchange_token(
    State(state): State<AppState>,
    Query(query): Query<ExchangeQuery>,
    headers: HeaderMap,
) -> Response {
    match query.token {
        Some(token) if tokens_match(&token, &state.token) => {
            let name = cookie_name(&headers);
            let cookie = format!("{name}={token}; Path=/; HttpOnly; SameSite=Strict");
            (
                StatusCode::SEE_OTHER,
                [(SET_COOKIE, cookie), (LOCATION, "/".to_string())],
            )
                .into_response()
        }
        _ => (
            StatusCode::UNAUTHORIZED,
            Html(
                "<!doctype html><meta charset=\"utf-8\"><title>Myriad</title>\
                 <p>访问令牌不正确。请用 <code>sa serve</code> 打印的链接重新打开。</p>",
            ),
        )
            .into_response(),
    }
}

fn presented_token(headers: &HeaderMap) -> Option<&str> {
    if let Some(value) = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(token) = value.strip_prefix("Bearer ") {
            return Some(token.trim());
        }
    }
    let name = cookie_name(headers);
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(cookie, _)| *cookie == name)
        .map(|(_, value)| value)
}

/// 不随内容提前返回的比较，避免通过响应时间猜出令牌。
fn tokens_match(presented: &str, expected: &str) -> bool {
    let (a, b) = (presented.as_bytes(), expected.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn reads_bearer_then_cookie() {
        let mut headers = HeaderMap::new();
        headers.insert(COOKIE, HeaderValue::from_static("a=1; sa_token=abc; b=2"));
        assert_eq!(presented_token(&headers), Some("abc"));
        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer xyz"));
        assert_eq!(presented_token(&headers), Some("xyz"));
        assert_eq!(presented_token(&HeaderMap::new()), None);
    }

    #[test]
    fn the_cookie_is_named_after_the_port_the_browser_sees() {
        let mut headers = HeaderMap::new();
        headers.insert(HOST, HeaderValue::from_static("127.0.0.1:50123"));
        headers.insert(
            COOKIE,
            HeaderValue::from_static("sa_token_4517=local; sa_token_50123=remote"),
        );
        assert_eq!(cookie_name(&headers), "sa_token_50123");
        assert_eq!(presented_token(&headers), Some("remote"));
        headers.insert(HOST, HeaderValue::from_static("[::1]:4517"));
        assert_eq!(presented_token(&headers), Some("local"));
        headers.insert(HOST, HeaderValue::from_static("example.com"));
        assert_eq!(cookie_name(&headers), "sa_token");
    }

    #[test]
    fn compares_whole_token() {
        assert!(tokens_match("abc", "abc"));
        assert!(!tokens_match("abd", "abc"));
        assert!(!tokens_match("ab", "abc"));
        assert!(!tokens_match("", "abc"));
    }

    #[test]
    fn allows_loopback_cross_port_mutations_and_rejects_external_origins() {
        let make_req = |origin: &str, host: &str, site: &str| {
            Request::builder()
                .method(Method::POST)
                .uri("/api/rooms")
                .header(ORIGIN, origin)
                .header(HOST, host)
                .header("sec-fetch-site", site)
                .body(axum::body::Body::empty())
                .unwrap()
        };
        // 回环跨端口放行
        assert!(same_origin_mutation(&make_req(
            "http://localhost:5173",
            "127.0.0.1:4517",
            "cross-site"
        )));
        assert!(same_origin_mutation(&make_req(
            "http://127.0.0.1:5173",
            "127.0.0.1:4517",
            "same-site"
        )));
        assert!(same_origin_mutation(&make_req(
            "http://[::1]:5173",
            "localhost:4517",
            "cross-site"
        )));
        // 外部跨源依然拒绝
        assert!(!same_origin_mutation(&make_req(
            "https://evil.example",
            "127.0.0.1:4517",
            "cross-site"
        )));
        assert!(!same_origin_mutation(&make_req(
            "http://localhost:5173",
            "myriad.example.com",
            "cross-site"
        )));
    }
}
