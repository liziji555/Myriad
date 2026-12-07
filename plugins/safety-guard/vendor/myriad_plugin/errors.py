"""Error types for Myriad Plugin Protocol v1.0 SDK."""

from __future__ import annotations

from typing import Any, Optional


class PluginRpcError(Exception):
    """Protocol-level JSON-RPC 2.0 error raised by or returned to a Myriad host."""

    def __init__(
        self,
        code: int,
        message: str,
        *,
        retry_after_ms: Optional[int] = None,
        data: Optional[dict[str, Any]] = None,
    ) -> None:
        super().__init__(message)
        self.code = code
        self.message = message
        self.data: dict[str, Any] = dict(data) if data else {}
        if retry_after_ms is not None:
            self.data["retry_after_ms"] = retry_after_ms
