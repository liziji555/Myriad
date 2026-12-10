use axum::http::header::{ACCEPT_ENCODING, CACHE_CONTROL, CONTENT_ENCODING, CONTENT_TYPE, VARY};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};

// 由 build.rs 生成：前端产物路径和它 gzip 压缩后的内容。
include!(concat!(env!("OUT_DIR"), "/frontend.rs"));

const NOT_BUILT: &str = "<!doctype html><meta charset=\"utf-8\"><title>Myriad</title>\
<p>前端还没有构建。请在仓库根目录运行 <code>pnpm --dir web install</code> 和 \
<code>pnpm --dir web build</code>，再重新编译。</p>";

fn find(path: &str) -> Option<&'static [u8]> {
    FILES
        .iter()
        .find(|(name, _)| *name == path)
        .map(|(_, data)| *data)
}

/// 这个可执行文件里是否带有前端页面。
pub fn frontend_is_embedded() -> bool {
    find("index.html").is_some()
}

fn accepts_gzip(headers: &HeaderMap) -> bool {
    let mut gzip = None;
    let mut any = None;
    for item in headers
        .get_all(ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
    {
        let mut parts = item.split(';');
        let coding = parts.next().unwrap_or_default().trim();
        let accepted = !parts.any(|p| {
            let p = p.trim();
            p.get(..2).is_some_and(|k| k.eq_ignore_ascii_case("q="))
                && p[2..].trim().parse::<f32>().is_ok_and(|q| q <= 0.0)
        });
        if coding.eq_ignore_ascii_case("gzip") {
            gzip = Some(gzip.unwrap_or(false) || accepted);
        } else if coding == "*" {
            any = Some(any.unwrap_or(false) || accepted);
        }
    }
    // 明确写了 gzip 的以它为准，没写才看通配符。
    gzip.or(any).unwrap_or(false)
}

/// 不接受 gzip 的客户端拿到解压后的原文。
fn gunzip(data: &[u8]) -> Vec<u8> {
    let body = data
        .get(10..data.len().saturating_sub(8))
        .unwrap_or_default();
    miniz_oxide::inflate::decompress_to_vec(body).unwrap_or_default()
}

fn file_response(path: &str, data: &'static [u8], cache: &'static str, gzip: bool) -> Response {
    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let headers = [
        (CONTENT_TYPE, mime.as_ref().to_string()),
        (CACHE_CONTROL, cache.to_string()),
        (VARY, "accept-encoding".to_string()),
    ];
    if gzip {
        (headers, [(CONTENT_ENCODING, "gzip")], data).into_response()
    } else {
        (headers, gunzip(data)).into_response()
    }
}

pub async fn serve(uri: Uri, headers: HeaderMap) -> Response {
    let path = uri.path().trim_start_matches('/');
    let gzip = accepts_gzip(&headers);
    if let Some(data) = find(path) {
        // 带哈希的构建产物可以永久缓存；其余每次都向服务器确认。
        let cache = if path.starts_with("assets/") {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        };
        return file_response(path, data, cache, gzip);
    }
    // 缺失的构建产物必须是 404；否则浏览器会把首页当成脚本来解析。
    if path.starts_with("assets/") {
        return StatusCode::NOT_FOUND.into_response();
    }
    // 单页应用：其余未知路径交给前端路由。
    match find("index.html") {
        Some(index) => file_response("index.html", index, "no-cache", gzip),
        None => (StatusCode::SERVICE_UNAVAILABLE, Html(NOT_BUILT)).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gzip_is_negotiated_from_accept_encoding() {
        let mut headers = HeaderMap::new();
        assert!(!accepts_gzip(&headers));
        headers.insert(ACCEPT_ENCODING, "br, gzip;q=0.8".parse().unwrap());
        assert!(accepts_gzip(&headers));
        headers.insert(ACCEPT_ENCODING, "gzip;q=0, br".parse().unwrap());
        assert!(!accepts_gzip(&headers));
        headers.insert(ACCEPT_ENCODING, "identity".parse().unwrap());
        assert!(!accepts_gzip(&headers));
        headers.insert(ACCEPT_ENCODING, "gzip;q=0, *".parse().unwrap());
        assert!(!accepts_gzip(&headers));
        headers.insert(ACCEPT_ENCODING, "gzip; Q=0".parse().unwrap());
        assert!(!accepts_gzip(&headers));
        headers.insert(ACCEPT_ENCODING, "*;q=0.5".parse().unwrap());
        assert!(accepts_gzip(&headers));
    }

    #[test]
    fn embedded_files_round_trip_through_gunzip() {
        for (name, data) in FILES {
            assert_eq!(&data[..2], &[0x1f, 0x8b], "{name} 不是 gzip");
            let size = u32::from_le_bytes(data[data.len() - 4..].try_into().unwrap());
            assert_eq!(gunzip(data).len(), size as usize, "{name} 解压后长度不对");
        }
    }
}
