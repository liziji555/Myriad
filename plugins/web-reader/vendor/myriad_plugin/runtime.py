"""JSON-RPC 2.0 stdio runtime for Myriad Plugin Protocol v1.0."""

from __future__ import annotations

import json
import sys
import threading
from dataclasses import dataclass
from typing import Any, Callable, Optional, TextIO

from ._generated import (
    ERROR_CODES,
    MAX_MESSAGE_BYTES,
    METHODS,
    PROTOCOL_MAJOR,
    PROTOCOL_VERSION,
)
from .errors import PluginRpcError
from .validate import assert_matches_rule


def _parse_major_version(version: Any) -> Optional[int]:
    if not isinstance(version, str) or not version:
        return None
    head = version.split(".", 1)[0]
    if head.isdigit():
        return int(head)
    return None


def _force_utf8(stream: TextIO) -> TextIO:
    reconf = getattr(stream, "reconfigure", None)
    if callable(reconf):
        reconf(encoding="utf-8", errors="replace")
    return stream


def resolve_protocol_streams(
    stdin: Optional[TextIO],
    stdout: Optional[TextIO],
    stderr: Optional[TextIO],
) -> tuple[TextIO, TextIO, TextIO]:
    return (
        stdin if stdin is not None else _force_utf8(sys.stdin),
        stdout if stdout is not None else _force_utf8(sys.stdout),
        stderr if stderr is not None else _force_utf8(sys.stderr),
    )


class CancelToken:
    """Thread-safe cancellation signal triggered when the host sends `$/cancel`."""

    def __init__(self) -> None:
        self._event = threading.Event()

    def cancel(self) -> None:
        self._event.set()

    @property
    def cancelled(self) -> bool:
        return self._event.is_set()

    def wait(self, timeout: Optional[float] = None) -> bool:
        return self._event.wait(timeout)


class _PendingCall:
    def __init__(self) -> None:
        self.event = threading.Event()
        self.result: Any = None
        self.error: Optional[PluginRpcError] = None


class _RpcPeer:
    def __init__(self, plugin_name: str, stdin: TextIO, stdout: TextIO, stderr: TextIO) -> None:
        self.plugin_name = plugin_name
        self.stdin = stdin
        self.stdout = stdout
        self.stderr = stderr
        self._write_lock = threading.Lock()
        self._err_lock = threading.Lock()
        self._state_lock = threading.Lock()
        self._seq = 0
        self._pending: dict[str, _PendingCall] = {}
        self._cancellations: dict[str, CancelToken] = {}

    def log(self, message: Any) -> None:
        with self._err_lock:
            self.stderr.write(f"[{self.plugin_name}] {message}\n")
            self.stderr.flush()

    def send_frame(self, frame: dict[str, Any]) -> None:
        line = json.dumps(frame, ensure_ascii=False) + "\n"
        if len(line.encode("utf-8")) > MAX_MESSAGE_BYTES:
            raise PluginRpcError(
                ERROR_CODES["MESSAGE_TOO_LARGE"],
                f"JSON-RPC message exceeds {MAX_MESSAGE_BYTES} bytes",
            )
        with self._write_lock:
            self.stdout.write(line)
            self.stdout.flush()

    def send_result(self, req_id: Any, result: Any) -> None:
        try:
            self.send_frame({"jsonrpc": "2.0", "id": req_id, "result": result})
        except PluginRpcError as err:
            self.send_error(req_id, err.code, err.message, err.data)

    def send_error(
        self,
        req_id: Any,
        code: int,
        message: str,
        data: Optional[dict[str, Any]] = None,
    ) -> None:
        err: dict[str, Any] = {"code": code, "message": str(message)}
        if data:
            err["data"] = data
        line = json.dumps({"jsonrpc": "2.0", "id": req_id, "error": err}, ensure_ascii=False) + "\n"
        with self._write_lock:
            self.stdout.write(line)
            self.stdout.flush()

    def send_notification(self, method: str, params: Any = None) -> None:
        frame: dict[str, Any] = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            frame["params"] = params
        self.send_frame(frame)

    def call_host(self, method: str, params: Any, timeout: float = 30.0) -> Any:
        with self._state_lock:
            self._seq += 1
            req_id = f"{self.plugin_name}-cb-{self._seq}"
            waiter = _PendingCall()
            self._pending[req_id] = waiter

        try:
            self.send_frame({"jsonrpc": "2.0", "id": req_id, "method": method, "params": params})
        except Exception:
            with self._state_lock:
                self._pending.pop(req_id, None)
            raise

        if not waiter.event.wait(timeout):
            with self._state_lock:
                self._pending.pop(req_id, None)
            raise PluginRpcError(ERROR_CODES["TIMEOUT"], f"host call {method} timed out")

        if waiter.error is not None:
            raise waiter.error
        return waiter.result

    def handle_incoming_response(self, msg: dict[str, Any]) -> None:
        key = str(msg["id"])
        with self._state_lock:
            waiter = self._pending.pop(key, None)
        if waiter is None:
            return
        if "error" in msg:
            err_obj = msg["error"] or {}
            waiter.error = PluginRpcError(
                int(err_obj.get("code", ERROR_CODES["INTERNAL_ERROR"])),
                str(err_obj.get("message", "host error")),
                data=err_obj.get("data"),
            )
        else:
            waiter.result = msg.get("result")
        waiter.event.set()

    def register_cancel(self, req_id: Any) -> CancelToken:
        token = CancelToken()
        with self._state_lock:
            self._cancellations[str(req_id)] = token
        return token

    def unregister_cancel(self, req_id: Any) -> None:
        with self._state_lock:
            self._cancellations.pop(str(req_id), None)

    def trigger_cancel(self, req_id: Any) -> None:
        with self._state_lock:
            token = self._cancellations.get(str(req_id))
        if token is not None:
            token.cancel()

    def reject_all_pending(self, reason: str) -> None:
        with self._state_lock:
            pending = list(self._pending.values())
            self._pending.clear()
        for waiter in pending:
            waiter.error = PluginRpcError(ERROR_CODES["SHUTTING_DOWN"], reason)
            waiter.event.set()


class HostClient:
    """Typed helper for calling Myriad host callbacks (`host/*`, `card/*`, `channel/receive`)."""

    def __init__(self, peer: _RpcPeer) -> None:
        self._peer = peer

    def notify(
        self,
        message: str,
        *,
        level: str = "info",
        room: Optional[str] = None,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {"message": message, "level": level}
        if room is not None:
            params["room"] = room
        assert_matches_rule("HostNotifyParams", params)
        return self._peer.call_host(METHODS["HOST_NOTIFY"], params)

    def get_config(self, key: Optional[str] = None) -> dict[str, Any]:
        params: dict[str, Any] = {"key": key} if key is not None else {}
        assert_matches_rule("HostConfigGetParams", params)
        return self._peer.call_host(METHODS["HOST_CONFIG_GET"], params)

    def show_card(
        self,
        kind: str,
        title: str,
        data: Any,
        *,
        room: Optional[str] = None,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {"kind": kind, "title": title, "data": data}
        if room is not None:
            params["room"] = room
        assert_matches_rule("CardShowParams", params)
        return self._peer.call_host(METHODS["CARD_SHOW"], params)

    def update_card(self, card: str, data: Any) -> dict[str, Any]:
        params = {"card": card, "data": data}
        assert_matches_rule("CardUpdateParams", params)
        return self._peer.call_host(METHODS["CARD_UPDATE"], params)

    def artifact_get(
        self,
        artifact: str,
        *,
        offset: int = 0,
        limit: Optional[int] = None,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {"artifact": artifact, "offset": offset}
        if limit is not None:
            params["limit"] = limit
        assert_matches_rule("HostArtifactGetParams", params)
        return self._peer.call_host(METHODS["HOST_ARTIFACT_GET"], params)

    def artifact_put(
        self,
        content: str,
        *,
        encoding: Optional[str] = None,
        mime: Optional[str] = None,
    ) -> dict[str, Any]:
        params: dict[str, Any] = {"content": content}
        if encoding is not None:
            params["encoding"] = encoding
        if mime is not None:
            params["mime"] = mime
        assert_matches_rule("HostArtifactPutParams", params)
        return self._peer.call_host(METHODS["HOST_ARTIFACT_PUT"], params)

    def trace_query(self, **params: Any) -> dict[str, Any]:
        assert_matches_rule("HostTraceQueryParams", params)
        return self._peer.call_host(METHODS["HOST_TRACE_QUERY"], params)

    def receive_channel(
        self,
        conversation: str,
        sender: dict[str, str],
        text: str,
        attachments: Optional[list[dict[str, Any]]] = None,
    ) -> None:
        params: dict[str, Any] = {
            "conversation": conversation,
            "sender": sender,
            "text": text,
            "attachments": attachments or [],
        }
        assert_matches_rule("ChannelReceiveNotification", params)
        self._peer.send_notification(METHODS["CHANNEL_RECEIVE"], params)


@dataclass
class PluginContext:
    plugin: dict[str, str]
    host_info: dict[str, Any]
    host_capabilities: dict[str, Any]
    config: dict[str, Any]
    data_dir: str
    locale: str
    cancel_token: CancelToken
    host: HostClient
    _peer: _RpcPeer
    _request_id: Any
    _method: str

    def log(self, message: Any) -> None:
        self._peer.log(message)

    def progress(self, data: Any) -> None:
        if self._method == METHODS["MODEL_COMPLETE"]:
            assert_matches_rule("ModelProgressData", data, ERROR_CODES["INTERNAL_ERROR"])
        self._peer.send_notification(METHODS["PROGRESS"], {"id": self._request_id, "data": data})


@dataclass(frozen=True)
class _Route:
    param_rule: Optional[str]
    result_rule: Optional[str]
    handler: Callable[[dict[str, Any], PluginContext], Any]


class PluginServer:
    """Declarative Myriad Plugin Protocol v1.0 stdio server."""

    def __init__(self, name: str, version: str) -> None:
        self.name = name
        self.version = version
        self._declared_caps: dict[str, Any] = {}
        self._routes: dict[str, _Route] = {}
        self._on_initialize: Optional[Callable[[dict[str, Any], HostClient], Any]] = None
        self._on_shutdown: Optional[Callable[[], Any]] = None

    def on_hook(self, events: list[str], handler: Callable[[dict[str, Any], PluginContext], Any]) -> None:
        self._declared_caps["hook"] = {"events": list(events)}
        self._routes[METHODS["HOOK_RUN"]] = _Route("HookRunParams", "HookRunResult", handler)

    def on_observer(self, handler: Callable[[dict[str, Any], PluginContext], Any]) -> None:
        self._declared_caps["observer"] = {}
        self._routes[METHODS["OBSERVER_JUDGE"]] = _Route(
            "ObserverJudgeParams", "ObserverJudgeResult", handler
        )

    def on_channel(
        self,
        *,
        send: Callable[[dict[str, Any], PluginContext], Any],
        status: Callable[[dict[str, Any], PluginContext], Any],
    ) -> None:
        self._declared_caps["channel"] = {}
        self._routes[METHODS["CHANNEL_SEND"]] = _Route(
            "ChannelSendParams", "ChannelSendResult", send
        )
        self._routes[METHODS["CHANNEL_STATUS"]] = _Route(None, "ChannelStatusResult", status)

    def on_model(
        self,
        *,
        list_models: Callable[[dict[str, Any], PluginContext], Any],
        complete: Callable[[dict[str, Any], PluginContext], Any],
    ) -> None:
        self._declared_caps["model"] = {}
        self._routes[METHODS["MODEL_LIST"]] = _Route(None, "ModelListResult", list_models)
        self._routes[METHODS["MODEL_COMPLETE"]] = _Route(
            "ModelCompleteParams", "ModelCompleteResult", complete
        )

    def on_memory(
        self,
        *,
        put: Callable[[dict[str, Any], PluginContext], Any],
        query: Callable[[dict[str, Any], PluginContext], Any],
        delete: Callable[[dict[str, Any], PluginContext], Any],
    ) -> None:
        self._declared_caps["memory"] = {}
        self._routes[METHODS["MEMORY_PUT"]] = _Route("MemoryPutParams", None, put)
        self._routes[METHODS["MEMORY_QUERY"]] = _Route(
            "MemoryQueryParams", "MemoryQueryResult", query
        )
        self._routes[METHODS["MEMORY_DELETE"]] = _Route("MemoryDeleteParams", None, delete)

    def on_initialize(self, handler: Callable[[dict[str, Any], HostClient], Any]) -> None:
        self._on_initialize = handler

    def on_shutdown(self, handler: Callable[[], Any]) -> None:
        self._on_shutdown = handler

    def serve(
        self,
        *,
        stdin: Optional[TextIO] = None,
        stdout: Optional[TextIO] = None,
        stderr: Optional[TextIO] = None,
    ) -> None:
        in_stream, out_stream, err_stream = resolve_protocol_streams(stdin, stdout, stderr)
        peer = _RpcPeer(self.name, in_stream, out_stream, err_stream)
        host_api = HostClient(peer)
        state: dict[str, Any] = {
            "initialized": False,
            "shutting_down": False,
            "host_info": {"name": "myriad", "version": "0.0.0"},
            "host_capabilities": {},
            "config": {},
            "data_dir": "",
            "locale": "zh-CN",
        }
        workers_lock = threading.Lock()
        workers: set[threading.Thread] = set()
        pending_shutdown: list[Any] = []

        def finish_worker(worker_ref: threading.Thread) -> None:
            shutdown_id = None
            shutdown_error = None
            with workers_lock:
                workers.discard(worker_ref)
                if not workers and pending_shutdown:
                    shutdown_id = pending_shutdown.pop(0)
            if shutdown_id is not None:
                try:
                    if self._on_shutdown is not None:
                        self._on_shutdown()
                except Exception as err:  # noqa: BLE001
                    shutdown_error = str(err)
                if shutdown_error is not None:
                    peer.send_error(shutdown_id, ERROR_CODES["INTERNAL_ERROR"], shutdown_error)
                else:
                    peer.send_result(shutdown_id, None)

        def run_route(req_id: Any, method: str, params: Any, route: _Route, token: CancelToken) -> None:
            ctx = PluginContext(
                plugin={"name": self.name, "version": self.version},
                host_info=state["host_info"],
                host_capabilities=state["host_capabilities"],
                config=state["config"],
                data_dir=state["data_dir"],
                locale=state["locale"],
                cancel_token=token,
                host=host_api,
                _peer=peer,
                _request_id=req_id,
                _method=method,
            )
            try:
                if token.cancelled:
                    peer.send_error(req_id, ERROR_CODES["CANCELLED"], "request cancelled")
                    return
                payload = params if params is not None else {}
                if route.param_rule is not None:
                    assert_matches_rule(route.param_rule, payload)
                result = route.handler(payload, ctx)
                if token.cancelled:
                    peer.send_error(req_id, ERROR_CODES["CANCELLED"], "request cancelled")
                    return
                if result is None:
                    result = {}
                if route.result_rule is not None:
                    assert_matches_rule(
                        route.result_rule, result, ERROR_CODES["INTERNAL_ERROR"]
                    )
                peer.send_result(req_id, result)
            except PluginRpcError as err:
                if token.cancelled:
                    peer.send_error(req_id, ERROR_CODES["CANCELLED"], "request cancelled")
                else:
                    peer.send_error(req_id, err.code, err.message, err.data)
            except Exception as err:  # noqa: BLE001
                peer.send_error(req_id, ERROR_CODES["INTERNAL_ERROR"], str(err))
            finally:
                peer.unregister_cancel(req_id)
                finish_worker(threading.current_thread())

        def run_initialize(req_id: Any) -> None:
            try:
                if self._on_initialize is not None:
                    self._on_initialize(state, host_api)
                peer.send_result(
                    req_id,
                    {
                        "protocol": PROTOCOL_VERSION,
                        "plugin": {"name": self.name, "version": self.version},
                        "capabilities": self._declared_caps,
                    },
                )
            except PluginRpcError as err:
                peer.send_error(req_id, err.code, err.message, err.data)
            except Exception as err:  # noqa: BLE001
                peer.send_error(req_id, ERROR_CODES["INTERNAL_ERROR"], str(err))
            finally:
                finish_worker(threading.current_thread())

        for raw in peer.stdin:
            if len(raw.encode("utf-8")) > MAX_MESSAGE_BYTES:
                peer.log(f"incoming JSON-RPC line exceeds {MAX_MESSAGE_BYTES} bytes, dropping")
                continue
            line = raw.strip()
            if not line:
                continue
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                peer.send_error(None, ERROR_CODES["PARSE_ERROR"], "parse error")
                continue
            if not isinstance(msg, dict) or msg.get("jsonrpc") != "2.0":
                continue

            if "id" in msg and "method" not in msg and ("result" in msg or "error" in msg):
                peer.handle_incoming_response(msg)
                continue

            method = msg.get("method")
            if not isinstance(method, str):
                continue

            if "id" not in msg:
                if method == METHODS["INITIALIZED"]:
                    state["initialized"] = True
                elif method == METHODS["CANCEL"]:
                    cancel_params = msg.get("params") or {}
                    if isinstance(cancel_params, dict) and "id" in cancel_params:
                        peer.trigger_cancel(cancel_params["id"])
                elif method == METHODS["EXIT"]:
                    peer.reject_all_pending("plugin exiting")
                    break
                continue

            req_id = msg["id"]
            params = msg.get("params")

            if method == METHODS["PING"]:
                peer.send_result(req_id, {})
                continue

            if method == METHODS["INITIALIZE"]:
                try:
                    assert_matches_rule("InitializeParams", params)
                    major = _parse_major_version(params.get("protocol"))
                    if major != PROTOCOL_MAJOR:
                        peer.send_error(
                            req_id,
                            ERROR_CODES["UNSUPPORTED_PROTOCOL_OR_CAPABILITY"],
                            f"unsupported protocol version: {params.get('protocol')}",
                        )
                        continue
                    state["host_info"] = params["host"]
                    state["host_capabilities"] = params.get("capabilities") or {}
                    state["config"] = params.get("config") or {}
                    state["data_dir"] = params["data_dir"]
                    state["locale"] = params.get("locale") or "zh-CN"
                    if self._on_initialize is not None:
                        worker = threading.Thread(
                            target=run_initialize, args=(req_id,), daemon=True
                        )
                        with workers_lock:
                            workers.add(worker)
                        worker.start()
                    else:
                        peer.send_result(
                            req_id,
                            {
                                "protocol": PROTOCOL_VERSION,
                                "plugin": {"name": self.name, "version": self.version},
                                "capabilities": self._declared_caps,
                            },
                        )
                except PluginRpcError as err:
                    peer.send_error(req_id, err.code, err.message, err.data)
                except Exception as err:  # noqa: BLE001
                    peer.send_error(req_id, ERROR_CODES["INVALID_PARAMS"], str(err))
                continue

            if method == METHODS["SHUTDOWN"]:
                state["shutting_down"] = True
                with workers_lock:
                    has_active = bool(workers)
                    if has_active:
                        pending_shutdown.append(req_id)
                if not has_active:
                    try:
                        if self._on_shutdown is not None:
                            self._on_shutdown()
                        peer.send_result(req_id, None)
                    except Exception as err:  # noqa: BLE001
                        peer.send_error(req_id, ERROR_CODES["INTERNAL_ERROR"], str(err))
                continue

            if state["shutting_down"]:
                peer.send_error(req_id, ERROR_CODES["SHUTTING_DOWN"], "plugin is shutting down")
                continue
            if not state["initialized"]:
                peer.send_error(req_id, ERROR_CODES["INVALID_REQUEST"], "plugin not initialized yet")
                continue

            route = self._routes.get(method)
            if route is None:
                peer.send_error(req_id, ERROR_CODES["METHOD_NOT_FOUND"], f"method not found: {method}")
                continue

            token = peer.register_cancel(req_id)
            worker = threading.Thread(
                target=run_route, args=(req_id, method, params, route, token), daemon=True
            )
            with workers_lock:
                workers.add(worker)
            worker.start()

        peer.reject_all_pending("stdin closed")
        with workers_lock:
            remaining = list(workers)
        for worker in remaining:
            worker.join(timeout=1.0)
