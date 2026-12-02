"""Unit tests for the Python `myriad-plugin` SDK."""

from __future__ import annotations

import io
import json
import os
import sys
import threading
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "src"))

from myriad_plugin import ERROR_CODES, METHODS, McpServer, PluginRpcError, PluginServer


class _Harness:
    def __init__(self, server) -> None:
        in_r, in_w = os.pipe()
        out_r, out_w = os.pipe()
        self.in_w = os.fdopen(in_w, "w", encoding="utf-8", buffering=1)
        self.out_r = os.fdopen(out_r, "r", encoding="utf-8")
        self._stdin = os.fdopen(in_r, "r", encoding="utf-8")
        self._stdout = os.fdopen(out_w, "w", encoding="utf-8", buffering=1)
        self._stderr = io.StringIO()
        self._thread = threading.Thread(
            target=server.serve,
            kwargs={"stdin": self._stdin, "stdout": self._stdout, "stderr": self._stderr},
            daemon=True,
        )
        self._thread.start()

    def send(self, obj: dict) -> None:
        self.in_w.write(json.dumps(obj) + "\n")
        self.in_w.flush()

    def recv(self) -> dict:
        line = self.out_r.readline()
        if not line:
            raise AssertionError("unexpected EOF from plugin stdout")
        return json.loads(line)

    def close(self) -> None:
        self.in_w.close()
        self._thread.join(timeout=3.0)
        self._stdout.close()
        self.out_r.close()
        self._stdin.close()


class PythonSdkTests(unittest.TestCase):
    def test_plugin_lifecycle_validation_callback_and_cancel(self) -> None:
        cancelled_flag = threading.Event()
        srv = PluginServer("py-test-plugin", "0.1.0")

        def handle_hook(params, ctx):
            if params.get("tool") == "slow":
                ctx.cancel_token.wait(timeout=2.0)
                if ctx.cancel_token.cancelled:
                    cancelled_flag.set()
                    raise PluginRpcError(ERROR_CODES["CANCELLED"], "cancelled")
            cfg = ctx.host.get_config("greeting")
            return {"decision": "annotate", "message": str(cfg["config"].get("greeting", "ok"))}

        srv.on_hook(["pre_tool_use"], handle_hook)

        h = _Harness(srv)
        try:
            h.send(
                {
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": METHODS["INITIALIZE"],
                    "params": {
                        "protocol": "1.0",
                        "host": {"name": "myriad", "version": "1.2.2"},
                        "capabilities": {"host/notify": {}},
                        "config": {"greeting": "hi"},
                        "data_dir": "/tmp/py-test",
                    },
                }
            )
            init = h.recv()
            self.assertEqual(init["result"]["plugin"]["name"], "py-test-plugin")
            self.assertEqual(init["result"]["capabilities"]["hook"]["events"], ["pre_tool_use"])

            h.send({"jsonrpc": "2.0", "method": METHODS["INITIALIZED"], "params": {}})

            h.send({"jsonrpc": "2.0", "id": 2, "method": METHODS["PING"], "params": {}})
            self.assertEqual(h.recv()["result"], {})

            h.send({"jsonrpc": "2.0", "id": 3, "method": METHODS["HOOK_RUN"], "params": {}})
            self.assertEqual(h.recv()["error"]["code"], ERROR_CODES["INVALID_PARAMS"])

            h.send(
                {
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": METHODS["HOOK_RUN"],
                    "params": {"event": "pre_tool_use"},
                }
            )
            cb = h.recv()
            self.assertEqual(cb["method"], METHODS["HOST_CONFIG_GET"])
            h.send({"jsonrpc": "2.0", "id": cb["id"], "result": {"config": {"greeting": "py-ok"}}})
            self.assertEqual(
                h.recv()["result"],
                {"decision": "annotate", "message": "py-ok"},
            )

            h.send(
                {
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": METHODS["HOOK_RUN"],
                    "params": {"event": "pre_tool_use", "tool": "slow"},
                }
            )
            h.send({"jsonrpc": "2.0", "method": METHODS["CANCEL"], "params": {"id": 5}})
            cancel_resp = h.recv()
            self.assertEqual(cancel_resp["error"]["code"], ERROR_CODES["CANCELLED"])
            self.assertTrue(cancelled_flag.is_set())

            h.send({"jsonrpc": "2.0", "id": 6, "method": METHODS["SHUTDOWN"], "params": {}})
            self.assertIsNone(h.recv()["result"])
        finally:
            h.close()

    def test_mcp_server(self) -> None:
        mcp = McpServer("py-mcp", "0.1.0")
        mcp.add_tool(
            "echo",
            "echo text",
            {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]},
            lambda args: f"py:{args.get('text', '')}",
        )
        h = _Harness(mcp)
        try:
            h.send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}})
            self.assertEqual(h.recv()["result"]["serverInfo"]["name"], "py-mcp")
            h.send({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
            self.assertEqual(h.recv()["result"]["tools"][0]["name"], "echo")
            h.send(
                {
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {"name": "echo", "arguments": {"text": "world"}},
                }
            )
            self.assertEqual(h.recv()["result"]["content"][0]["text"], "py:world")
        finally:
            h.close()


if __name__ == "__main__":
    unittest.main()
