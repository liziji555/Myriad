"""Minimal standard MCP 2025-06-18 stdio tool server for Python plugins."""

from __future__ import annotations

import json
import sys
from dataclasses import dataclass
from typing import Any, Callable, Optional, TextIO

from ._generated import ERROR_CODES
from .runtime import _RpcPeer, resolve_protocol_streams


@dataclass
class McpTool:
    name: str
    description: str
    input_schema: dict[str, Any]
    handler: Callable[[dict[str, Any]], Any]
    annotations: Optional[dict[str, Any]] = None


class McpServer:
    """MCP 2025-06-18 stdio tool server (`[provides.tools]`)."""

    def __init__(self, name: str, version: str) -> None:
        self.name = name
        self.version = version
        self._tools: list[McpTool] = []
        self._tool_map: dict[str, McpTool] = {}

    def add_tool(
        self,
        name: str,
        description: str,
        input_schema: dict[str, Any],
        handler: Callable[[dict[str, Any]], Any],
        annotations: Optional[dict[str, Any]] = None,
    ) -> None:
        tool = McpTool(
            name=name,
            description=description,
            input_schema=input_schema,
            handler=handler,
            annotations=annotations,
        )
        self._tools.append(tool)
        self._tool_map[name] = tool

    def serve(
        self,
        *,
        stdin: Optional[TextIO] = None,
        stdout: Optional[TextIO] = None,
        stderr: Optional[TextIO] = None,
    ) -> None:
        in_stream, out_stream, err_stream = resolve_protocol_streams(stdin, stdout, stderr)
        peer = _RpcPeer(self.name, in_stream, out_stream, err_stream)

        for raw in peer.stdin:
            line = raw.strip()
            if not line:
                continue
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                peer.send_error(None, ERROR_CODES["PARSE_ERROR"], "parse error")
                continue
            if not isinstance(msg, dict) or not isinstance(msg.get("method"), str):
                continue
            if "id" not in msg:
                continue

            req_id = msg["id"]
            method = msg["method"]
            params = msg.get("params") or {}

            if method == "initialize":
                requested = params.get("protocolVersion") if isinstance(params, dict) else None
                peer.send_result(
                    req_id,
                    {
                        "protocolVersion": requested if isinstance(requested, str) else "2025-06-18",
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": self.name, "version": self.version},
                    },
                )
            elif method == "ping":
                peer.send_result(req_id, {})
            elif method == "tools/list":
                items = []
                for tool in self._tools:
                    entry: dict[str, Any] = {
                        "name": tool.name,
                        "description": tool.description,
                        "inputSchema": tool.input_schema,
                    }
                    if tool.annotations is not None:
                        entry["annotations"] = tool.annotations
                    items.append(entry)
                peer.send_result(req_id, {"tools": items})
            elif method == "tools/call":
                name = params.get("name") if isinstance(params, dict) else None
                tool = self._tool_map.get(name) if isinstance(name, str) else None
                if tool is None:
                    peer.send_error(req_id, ERROR_CODES["INVALID_PARAMS"], f"unknown tool: {name}")
                    continue
                args = params.get("arguments") if isinstance(params, dict) else {}
                if not isinstance(args, dict):
                    args = {}
                try:
                    out = tool.handler(args)
                    if isinstance(out, dict) and isinstance(out.get("content"), list):
                        peer.send_result(req_id, out)
                    elif isinstance(out, str):
                        peer.send_result(
                            req_id,
                            {"content": [{"type": "text", "text": out}], "isError": False},
                        )
                    else:
                        peer.send_result(
                            req_id,
                            {
                                "content": [{"type": "text", "text": json.dumps(out, ensure_ascii=False)}],
                                "isError": False,
                            },
                        )
                except Exception as err:  # noqa: BLE001
                    peer.send_result(
                        req_id,
                        {"content": [{"type": "text", "text": str(err)}], "isError": True},
                    )
            else:
                peer.send_error(req_id, ERROR_CODES["METHOD_NOT_FOUND"], f"method not found: {method}")
