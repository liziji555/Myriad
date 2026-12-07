from __future__ import annotations

import ipaddress
import os
import re
import socket
import sys
import urllib.error
import urllib.parse
import urllib.request
from html.parser import HTMLParser

try:
    import myriad_plugin  # noqa: F401
except ModuleNotFoundError:
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "vendor"))

from myriad_plugin import McpServer


class _TextExtractor(HTMLParser):
    def __init__(self) -> None:
        super().__init__()
        self._skip = 0
        self._parts: list[str] = []

    def handle_starttag(self, tag: str, attrs) -> None:
        if tag in ("script", "style", "noscript", "svg"):
            self._skip += 1
        elif tag in ("p", "div", "br", "li", "h1", "h2", "h3", "h4", "tr"):
            self._parts.append("\n")

    def handle_endtag(self, tag: str) -> None:
        if tag in ("script", "style", "noscript", "svg") and self._skip > 0:
            self._skip -= 1

    def handle_data(self, data: str) -> None:
        if self._skip == 0:
            text = data.strip()
            if text:
                self._parts.append(text + " ")

    def text(self) -> str:
        raw = "".join(self._parts)
        return re.sub(r"\n{3,}", "\n\n", raw).strip()


def _check_public_url(url: str) -> str:
    parsed = urllib.parse.urlparse(url.strip())
    if parsed.scheme not in ("http", "https") or not parsed.hostname:
        raise ValueError("仅支持 http:// 或 https:// 公开网址")
    host = parsed.hostname.lower()
    if host in ("localhost", "localhost.localdomain") or host.endswith(".local"):
        raise ValueError("已拦截本机地址，不允许访问内网资源")
    try:
        infos = socket.getaddrinfo(host, None)
    except OSError as exc:
        raise ValueError(f"无法解析域名 {host}：{exc}") from exc
    for info in infos:
        ip = ipaddress.ip_address(info[4][0])
        if ip.is_private or ip.is_loopback or ip.is_link_local or ip.is_reserved or ip.is_multicast:
            raise ValueError(f"已拦截非公网地址 {ip}，不允许访问本机或内网")
    return parsed.geturl()


def web_get(args: dict) -> str:
    url = str(args.get("url") or "").strip()
    if not url:
        return "错误：请提供要读取的网址 url。"
    max_chars = int(args.get("max_chars") or os.environ.get("MYRIAD_CFG_MAX_CHARS", "8000"))
    max_chars = max(500, min(max_chars, 50000))
    timeout = int(os.environ.get("MYRIAD_CFG_TIMEOUT_SECS", "15"))

    try:
        safe_url = _check_public_url(url)
    except ValueError as exc:
        return f"拒绝访问：{exc}"

    req = urllib.request.Request(
        safe_url,
        headers={"User-Agent": "Myriad-WebReader/0.1 (+https://github.com/myriad)"},
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            content_type = resp.headers.get("Content-Type", "")
            raw = resp.read(512 * 1024)
            text = raw.decode("utf-8", errors="replace")
    except urllib.error.HTTPError as exc:
        return f"请求失败：HTTP {exc.code} {exc.reason}"
    except Exception as exc:
        return f"请求失败：{exc}"

    if "html" in content_type.lower() or "<html" in text[:400].lower():
        parser = _TextExtractor()
        parser.feed(text)
        body = parser.text()
    else:
        body = text.strip()

    if len(body) > max_chars:
        return f"{body[:max_chars]}\n\n[已截断，仅展示前 {max_chars} 字]"
    return body or "（页面内容为空）"


mcp = McpServer("web-reader", "0.1.0")
mcp.add_tool(
    "web_get",
    "读取指定公开网页（http/https）的文本正文，自动过滤脚本样式并拦截内网地址。",
    {
        "type": "object",
        "properties": {
            "url": {"type": "string", "description": "要读取的公开网页 URL（http:// 或 https://）"},
            "max_chars": {"type": "integer", "description": "可选：最大返回字数（默认 8000）"},
        },
        "required": ["url"],
    },
    web_get,
    annotations={
        "readOnlyHint": True,
        "destructiveHint": False,
        "idempotentHint": True,
        "openWorldHint": True,
    },
)

if __name__ == "__main__":
    mcp.serve()
