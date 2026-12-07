from __future__ import annotations

import os
import re
import sys

try:
    import myriad_plugin  # noqa: F401
except ModuleNotFoundError:
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "vendor"))

from myriad_plugin import PluginServer

DEFAULT_RULES: list[tuple[re.Pattern[str], str]] = [
    (re.compile(r"\brm\s+-[a-zA-Z]*r[a-zA-Z]*f[a-zA-Z]*\s+(/|~|\$HOME)(\s|$)"), "禁止删除根目录或家目录"),
    (re.compile(r"\b(mkfs\.[a-z0-9]+|dd\s+if=)"), "禁止直接格式化或覆盖底层磁盘设备"),
    (re.compile(r"\bgit\s+push\s+.*(--force|-f)\b.*\b(main|master)\b"), "禁止向 main/master 分支强制推送"),
    (re.compile(r":\(\)\s*\{\s*:\s*\|\s*:\s*&\s*\}\s*;\s*:"), "拦截 Fork 炸弹命令"),
]

server = PluginServer("safety-guard", "0.1.0")


def handle_hook(params, ctx):
    if params.get("event") != "pre_tool_use":
        return {"decision": "allow"}
    tool = params.get("tool") or ""
    if tool not in ("shell", "shell_bg"):
        return {"decision": "allow"}

    inp = params.get("input") or {}
    cmd = str(inp.get("command") or inp.get("cmd") or "").strip()
    if not cmd:
        return {"decision": "allow"}

    for pattern, reason in DEFAULT_RULES:
        if pattern.search(cmd):
            return {
                "decision": "block",
                "message": f"[safety-guard] 已拦截高危命令（{reason}）：{cmd}",
            }

    extra_raw = str(ctx.config.get("extra_blocked") or "")
    for token in (part.strip() for part in extra_raw.split(",")):
        if token and token.lower() in cmd.lower():
            return {
                "decision": "block",
                "message": f"[safety-guard] 命令命中自定义禁止词「{token}」：{cmd}",
            }

    return {"decision": "allow"}


server.on_hook(["pre_tool_use"], handle_hook)

if __name__ == "__main__":
    server.serve()
