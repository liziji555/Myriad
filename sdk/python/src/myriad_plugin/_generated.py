"""DO NOT EDIT — generated from protocol/plugin/v1/*.schema.json by sdk/codegen/generate.mjs."""

from __future__ import annotations

from typing import Any, Literal, Optional, TypedDict, Union

PROTOCOL_VERSION: str = "1.0"
PROTOCOL_MAJOR: int = 1
PROTOCOL_MINOR: int = 0
MAX_MESSAGE_BYTES: int = 4194304
ARTIFACT_HANDLE_THRESHOLD_BYTES: int = 262144
HANDSHAKE_TIMEOUT_SECS: int = 10
HEARTBEAT_INTERVAL_SECS: int = 30
HEARTBEAT_TIMEOUT_SECS: int = 5
HEARTBEAT_MAX_MISSES: int = 3
DEFAULT_HOOK_PRIORITY: int = 100
DEFAULT_HOOK_TIMEOUT_SECS: int = 15
MAX_HOOK_TIMEOUT_SECS: int = 120
PLUGIN_NAME_PATTERN: str = "^[a-z][a-z0-9-]{1,40}$"

METHODS: dict[str, str] = {
    "INITIALIZE": "initialize",
    "INITIALIZED": "initialized",
    "SHUTDOWN": "shutdown",
    "EXIT": "exit",
    "PING": "ping",
    "CANCEL": "$/cancel",
    "PROGRESS": "$/progress",
    "HOOK_RUN": "hook/run",
    "OBSERVER_JUDGE": "observer/judge",
    "CHANNEL_SEND": "channel/send",
    "CHANNEL_RECEIVE": "channel/receive",
    "CHANNEL_STATUS": "channel/status",
    "MODEL_LIST": "model/list",
    "MODEL_COMPLETE": "model/complete",
    "MEMORY_PUT": "memory/put",
    "MEMORY_QUERY": "memory/query",
    "MEMORY_DELETE": "memory/delete",
    "CARD_SHOW": "card/show",
    "CARD_UPDATE": "card/update",
    "HOST_NOTIFY": "host/notify",
    "HOST_ARTIFACT_GET": "host/artifact/get",
    "HOST_ARTIFACT_PUT": "host/artifact/put",
    "HOST_TRACE_QUERY": "host/trace/query",
    "HOST_CONFIG_GET": "host/config/get",
}

ERROR_CODES: dict[str, int] = {
    "BUDGET_EXCEEDED": -32005,
    "CANCELLED": -32800,
    "DEPENDENCY_UNAVAILABLE": -32006,
    "INTERNAL_ERROR": -32603,
    "INVALID_PARAMS": -32602,
    "INVALID_REQUEST": -32600,
    "MESSAGE_TOO_LARGE": -32004,
    "METHOD_NOT_FOUND": -32601,
    "PARSE_ERROR": -32700,
    "PERMISSION_DENIED": -32001,
    "SHUTTING_DOWN": -32010,
    "TIMEOUT": -32002,
    "UNSUPPORTED_PROTOCOL_OR_CAPABILITY": -32003,
}

CARD_KINDS: tuple[str, ...] = ("markdown", "table", "kv", "progress", "image",)
CardKind = str

CHANNEL_CONNECTION_STATES: tuple[str, ...] = ("connected", "reconnecting", "failed",)
ChannelConnectionState = str

CONFIG_FIELD_TYPES: tuple[str, ...] = ("string", "integer", "number", "boolean", "array", "object",)
ConfigFieldType = str

HOOK_DECISIONS: tuple[str, ...] = ("allow", "block", "annotate",)
HookDecision = str

HOOK_EVENTS: tuple[str, ...] = ("pre_tool_use", "post_tool_use", "turn_end", "node_end", "task_end", "plan_updated",)
HookEvent = str

HOST_NOTIFY_LEVELS: tuple[str, ...] = ("info", "warn", "error",)
HostNotifyLevel = str

MEMORY_KINDS: tuple[str, ...] = ("strategy", "knowledge", "episode",)
MemoryKind = str

MODEL_ROLES: tuple[str, ...] = ("system", "user", "assistant", "tool",)
ModelRole = str

MODEL_STOP_REASONS: tuple[str, ...] = ("end_turn", "tool_use", "max_tokens",)
ModelStopReason = str

OBSERVER_VERDICTS: tuple[str, ...] = ("success", "failure", "partial",)
ObserverVerdict = str

PLUGIN_ORIGINS: tuple[str, ...] = ("human", "evolved",)
PluginOrigin = str

EmptyCapability = dict[str, Any]

EmptyParams = dict[str, Any]

JsonRpcId = Union[int, str]

class _ArtifactHandleRequired(TypedDict):
    artifact: str

class ArtifactHandle(_ArtifactHandleRequired, total=False):
    mime: Optional[str]
    size: Optional[int]

class ArtifactPermission(TypedDict, total=False):
    read: bool

class CancelNotification(TypedDict):
    id: JsonRpcId

class _CardShowParamsRequired(TypedDict):
    data: Any
    kind: CardKind
    title: str

class CardShowParams(_CardShowParamsRequired, total=False):
    room: Optional[str]

class CardShowResult(TypedDict):
    card: str

class CardUpdateParams(TypedDict):
    card: str
    data: Any

class _ChannelReceiveNotificationRequired(TypedDict):
    conversation: str
    sender: ChannelSender
    text: str

class ChannelReceiveNotification(_ChannelReceiveNotificationRequired, total=False):
    attachments: list[ArtifactHandle]

class _ChannelSendParamsRequired(TypedDict):
    conversation: str
    text: str

class ChannelSendParams(_ChannelSendParamsRequired, total=False):
    cards: list[CardShowParams]

class ChannelSendResult(TypedDict):
    message_id: str

class ChannelSender(TypedDict):
    id: str
    name: str

class _ChannelStatusResultRequired(TypedDict):
    state: ChannelConnectionState

class ChannelStatusResult(_ChannelStatusResultRequired, total=False):
    detail: Optional[str]

class _ConfigFieldSpecRequired(TypedDict):
    type: ConfigFieldType

class ConfigFieldSpec(_ConfigFieldSpecRequired, total=False):
    default: Any
    description: Optional[str]
    label: Optional[str]
    required: bool

class HarnessEndpoint(TypedDict, total=False):
    command: list[str]
    protocol: Optional[str]
    token_env: Optional[str]
    url: str

class HookEndpoint(TypedDict, total=False):
    command: list[str]
    events: list[HookEvent]
    priority: Optional[int]
    token_env: Optional[str]
    url: str

class _HookRunParamsRequired(TypedDict):
    event: HookEvent

class HookRunParams(_HookRunParamsRequired, total=False):
    bot: Optional[str]
    input: Any
    node: Optional[str]
    output: Any
    room: Optional[str]
    task: Optional[str]
    tool: Optional[str]

class _HookRunResultRequired(TypedDict):
    decision: HookDecision

class HookRunResult(_HookRunResultRequired, total=False):
    message: Optional[str]

class HostArtifactCapability(TypedDict, total=False):
    read: bool

class _HostArtifactGetParamsRequired(TypedDict):
    artifact: str

class HostArtifactGetParams(_HostArtifactGetParamsRequired, total=False):
    limit: Optional[int]
    offset: int

class _HostArtifactGetResultRequired(TypedDict):
    content: str
    encoding: str
    eof: bool
    total_size: int

class HostArtifactGetResult(_HostArtifactGetResultRequired, total=False):
    mime: Optional[str]

class _HostArtifactPutParamsRequired(TypedDict):
    content: str

class HostArtifactPutParams(_HostArtifactPutParamsRequired, total=False):
    encoding: Optional[str]
    mime: Optional[str]

class _HostArtifactPutResultRequired(TypedDict):
    artifact: str
    size: int

class HostArtifactPutResult(_HostArtifactPutResultRequired, total=False):
    mime: Optional[str]

HostCapabilities = TypedDict("HostCapabilities", {"card": "Optional[HostCardCapability]", "host/artifact": "Optional[HostArtifactCapability]", "host/notify": "Optional[EmptyCapability]", "host/trace": "Optional[HostTraceCapability]"}, total=False)

class HostCardCapability(TypedDict, total=False):
    kinds: list[CardKind]

class HostConfigGetParams(TypedDict, total=False):
    key: Optional[str]

class HostConfigGetResult(TypedDict):
    config: dict[str, Any]

class HostInfo(TypedDict):
    name: str
    version: str

class _HostNotifyParamsRequired(TypedDict):
    message: str

class HostNotifyParams(_HostNotifyParamsRequired, total=False):
    level: HostNotifyLevel
    room: Optional[str]

class HostTraceCapability(TypedDict, total=False):
    read: bool

class HostTraceQueryParams(TypedDict, total=False):
    failure_code: Optional[str]
    limit: Optional[int]
    node: Optional[str]
    since_ms: Optional[int]
    task: Optional[str]

class HostTraceQueryResult(TypedDict):
    items: list[Any]

class _InitializeParamsRequired(TypedDict):
    data_dir: str
    host: HostInfo
    protocol: str

class InitializeParams(_InitializeParamsRequired, total=False):
    capabilities: HostCapabilities
    config: dict[str, Any]
    locale: Optional[str]

class _InitializeResultRequired(TypedDict):
    plugin: PluginInfo
    protocol: str

class InitializeResult(_InitializeResultRequired, total=False):
    capabilities: PluginCapabilities

class _JsonRpcErrorRequired(TypedDict):
    code: int
    message: str

class JsonRpcError(_JsonRpcErrorRequired, total=False):
    data: Optional[PluginErrorData]

class JsonRpcErrorResponse(TypedDict):
    error: JsonRpcError
    id: Union[JsonRpcId, None]
    jsonrpc: Literal["2.0"]

class _JsonRpcNotificationRequired(TypedDict):
    jsonrpc: Literal["2.0"]
    method: str

class JsonRpcNotification(_JsonRpcNotificationRequired, total=False):
    params: Any

class _JsonRpcRequestRequired(TypedDict):
    id: JsonRpcId
    jsonrpc: Literal["2.0"]
    method: str

class JsonRpcRequest(_JsonRpcRequestRequired, total=False):
    params: Any

class JsonRpcSuccessResponse(TypedDict):
    id: JsonRpcId
    jsonrpc: Literal["2.0"]
    result: Any

class _LockedPluginRequired(TypedDict):
    name: str
    sha256: str
    source: str
    version: str

class LockedPlugin(_LockedPluginRequired, total=False):
    config: dict[str, Any]
    enabled: bool

class MemoryDeleteParams(TypedDict):
    id: str

class _MemoryItemRequired(TypedDict):
    id: str
    score: float
    text: str

class MemoryItem(_MemoryItemRequired, total=False):
    meta: dict[str, Any]

class _MemoryPutParamsRequired(TypedDict):
    id: str
    kind: MemoryKind
    text: str

class MemoryPutParams(_MemoryPutParamsRequired, total=False):
    meta: dict[str, Any]

class _MemoryQueryParamsRequired(TypedDict):
    k: int
    text: str

class MemoryQueryParams(_MemoryQueryParamsRequired, total=False):
    filter: dict[str, Any]
    kind: Optional[MemoryKind]

class MemoryQueryResult(TypedDict):
    items: list[MemoryItem]

class _ModelCompleteParamsRequired(TypedDict):
    messages: list[ModelMessage]
    model: str

class ModelCompleteParams(_ModelCompleteParamsRequired, total=False):
    max_tokens: Optional[int]
    session_id: Optional[str]
    thinking: Optional[bool]
    tools: list[ModelToolDef]

class _ModelCompleteResultRequired(TypedDict):
    stop: ModelStopReason
    usage: ModelUsage

class ModelCompleteResult(_ModelCompleteResultRequired, total=False):
    reasoning: Optional[str]
    text: str
    tool_calls: list[ModelToolCall]

class ModelDelta(TypedDict, total=False):
    reasoning: Optional[str]
    text: Optional[str]
    tool_call: Optional[ModelToolCallDelta]

class _ModelDescriptorRequired(TypedDict):
    context: int
    id: str

class ModelDescriptor(_ModelDescriptorRequired, total=False):
    tools: bool
    vision: bool

class ModelListResult(TypedDict):
    models: list[ModelDescriptor]

class _ModelMessageRequired(TypedDict):
    content: str
    role: ModelRole

class ModelMessage(_ModelMessageRequired, total=False):
    reasoning: Optional[str]
    tool_call_id: Optional[str]
    tool_calls: list[ModelToolCall]

class ModelProgressData(TypedDict):
    delta: ModelDelta

class ModelToolCall(TypedDict):
    arguments: str
    id: str
    name: str

class _ModelToolCallDeltaRequired(TypedDict):
    id: str

class ModelToolCallDelta(_ModelToolCallDeltaRequired, total=False):
    arguments_delta: Optional[str]
    name: Optional[str]

class ModelToolDef(TypedDict):
    description: str
    name: str
    parameters: Any

class _ModelUsageRequired(TypedDict):
    input: int
    output: int

class ModelUsage(_ModelUsageRequired, total=False):
    cache_write: int
    cached_input: int

class _ObjectiveSummaryRequired(TypedDict):
    verdict: ObserverVerdict

class ObjectiveSummary(_ObjectiveSummaryRequired, total=False):
    exit_code: Optional[int]
    tests: Optional[ObjectiveTests]

class ObjectiveTests(TypedDict):
    failed: int
    passed: int

class _ObserverJudgeParamsRequired(TypedDict):
    goal: str
    node: str
    objective: ObjectiveSummary

class ObserverJudgeParams(_ObserverJudgeParamsRequired, total=False):
    check: Optional[str]
    diff: Optional[ArtifactHandle]
    trace: Optional[ArtifactHandle]

class _ObserverJudgeResultRequired(TypedDict):
    verdict: ObserverVerdict

class ObserverJudgeResult(_ObserverJudgeResultRequired, total=False):
    notes: Optional[str]
    score: Optional[float]
    signatures: list[ObserverSignature]

class ObserverSignature(TypedDict):
    code: str
    detail: str

class PluginCapabilities(TypedDict, total=False):
    channel: Optional[EmptyCapability]
    hook: Optional[PluginHookCapability]
    memory: Optional[EmptyCapability]
    model: Optional[EmptyCapability]
    observer: Optional[EmptyCapability]

class PluginErrorData(TypedDict, total=False):
    retry_after_ms: Optional[int]

class PluginHookCapability(TypedDict, total=False):
    events: list[HookEvent]

class PluginInfo(TypedDict):
    name: str
    version: str

class PluginLimits(TypedDict, total=False):
    max_processes: Optional[int]
    memory_mb: Optional[int]
    timeout_secs: Optional[int]

class _PluginManifestRequired(TypedDict):
    plugin: PluginMeta
    requires: PluginRequires

class PluginManifest(_PluginManifestRequired, total=False):
    config: dict[str, ConfigFieldSpec]
    limits: PluginLimits
    permissions: PluginPermissions
    provides: PluginProvides

class _PluginMetaRequired(TypedDict):
    name: str
    version: str

class PluginMeta(_PluginMetaRequired, total=False):
    authors: list[str]
    description: Optional[str]
    homepage: Optional[str]
    license: Optional[str]
    origin: PluginOrigin

class PluginPermissions(TypedDict, total=False):
    artifact: ArtifactPermission
    exec: bool
    network: NetworkPermission
    read: list[str]
    secrets: list[str]
    trace: TracePermission
    write: list[str]

class PluginProvides(TypedDict, total=False):
    channel: Optional[ServiceEndpoint]
    harness: Optional[HarnessEndpoint]
    hooks: Optional[HookEndpoint]
    memory: Optional[ServiceEndpoint]
    model: Optional[ServiceEndpoint]
    observer: Optional[ServiceEndpoint]
    prompts: Optional[str]
    skills: Optional[str]
    strategies: Optional[str]
    tools: Optional[ServiceEndpoint]

class _PluginRequiresRequired(TypedDict):
    protocol: str

class PluginRequires(_PluginRequiresRequired, total=False):
    myriad: Optional[str]
    services: list[str]

class PluginsLock(TypedDict, total=False):
    plugin: list[LockedPlugin]

class ProgressNotification(TypedDict):
    data: Any
    id: JsonRpcId

class ServiceEndpoint(TypedDict, total=False):
    command: list[str]
    token_env: Optional[str]
    url: str

class TracePermission(TypedDict, total=False):
    read: bool

JsonRpcResponse = Union[JsonRpcSuccessResponse, JsonRpcErrorResponse]

NetworkPermission = Union[bool, list[str]]

VALIDATION_RULES: dict[str, dict[str, Any]] = {
    "InitializeParams": {
        "required": [
            "protocol",
            "host",
            "data_dir",
        ],
        "properties": {
            "capabilities": {
                "type": "object",
                "nullable": False,
            },
            "config": {
                "type": "object",
                "nullable": False,
            },
            "data_dir": {
                "type": "string",
                "nullable": False,
            },
            "host": {
                "type": "object",
                "nullable": False,
            },
            "locale": {
                "type": "string",
                "nullable": True,
            },
            "protocol": {
                "type": "string",
                "nullable": False,
            },
        },
    },
    "InitializeResult": {
        "required": [
            "protocol",
            "plugin",
        ],
        "properties": {
            "capabilities": {
                "type": "object",
                "nullable": False,
            },
            "plugin": {
                "type": "object",
                "nullable": False,
            },
            "protocol": {
                "type": "string",
                "nullable": False,
            },
        },
    },
    "HookRunParams": {
        "required": [
            "event",
        ],
        "properties": {
            "bot": {
                "type": "string",
                "nullable": True,
            },
            "event": {
                "type": "string",
                "nullable": False,
            },
            "input": {
                "type": "any",
                "nullable": True,
            },
            "node": {
                "type": "string",
                "nullable": True,
            },
            "output": {
                "type": "any",
                "nullable": True,
            },
            "room": {
                "type": "string",
                "nullable": True,
            },
            "task": {
                "type": "string",
                "nullable": True,
            },
            "tool": {
                "type": "string",
                "nullable": True,
            },
        },
    },
    "HookRunResult": {
        "required": [
            "decision",
        ],
        "properties": {
            "decision": {
                "type": "string",
                "nullable": False,
            },
            "message": {
                "type": "string",
                "nullable": True,
            },
        },
    },
    "ObserverJudgeParams": {
        "required": [
            "node",
            "goal",
            "objective",
        ],
        "properties": {
            "check": {
                "type": "string",
                "nullable": True,
            },
            "diff": {
                "type": "object",
                "nullable": True,
            },
            "goal": {
                "type": "string",
                "nullable": False,
            },
            "node": {
                "type": "string",
                "nullable": False,
            },
            "objective": {
                "type": "object",
                "nullable": False,
            },
            "trace": {
                "type": "object",
                "nullable": True,
            },
        },
    },
    "ObserverJudgeResult": {
        "required": [
            "verdict",
        ],
        "properties": {
            "notes": {
                "type": "string",
                "nullable": True,
            },
            "score": {
                "type": "number",
                "nullable": True,
                "minimum": 0,
                "maximum": 1,
            },
            "signatures": {
                "type": "array",
                "nullable": False,
            },
            "verdict": {
                "type": "string",
                "nullable": False,
            },
        },
    },
    "ChannelSendParams": {
        "required": [
            "conversation",
            "text",
        ],
        "properties": {
            "cards": {
                "type": "array",
                "nullable": False,
            },
            "conversation": {
                "type": "string",
                "nullable": False,
            },
            "text": {
                "type": "string",
                "nullable": False,
            },
        },
    },
    "ChannelSendResult": {
        "required": [
            "message_id",
        ],
        "properties": {
            "message_id": {
                "type": "string",
                "nullable": False,
            },
        },
    },
    "ChannelReceiveNotification": {
        "required": [
            "conversation",
            "sender",
            "text",
        ],
        "properties": {
            "attachments": {
                "type": "array",
                "nullable": False,
            },
            "conversation": {
                "type": "string",
                "nullable": False,
            },
            "sender": {
                "type": "object",
                "nullable": False,
            },
            "text": {
                "type": "string",
                "nullable": False,
            },
        },
    },
    "ChannelStatusResult": {
        "required": [
            "state",
        ],
        "properties": {
            "detail": {
                "type": "string",
                "nullable": True,
            },
            "state": {
                "type": "string",
                "nullable": False,
            },
        },
    },
    "ModelListResult": {
        "required": [
            "models",
        ],
        "properties": {
            "models": {
                "type": "array",
                "nullable": False,
            },
        },
    },
    "ModelCompleteParams": {
        "required": [
            "model",
            "messages",
        ],
        "properties": {
            "max_tokens": {
                "type": "integer",
                "nullable": True,
                "minimum": 0,
            },
            "messages": {
                "type": "array",
                "nullable": False,
            },
            "model": {
                "type": "string",
                "nullable": False,
            },
            "session_id": {
                "type": "string",
                "nullable": True,
            },
            "thinking": {
                "type": "boolean",
                "nullable": True,
            },
            "tools": {
                "type": "array",
                "nullable": False,
            },
        },
    },
    "ModelProgressData": {
        "required": [
            "delta",
        ],
        "properties": {
            "delta": {
                "type": "object",
                "nullable": False,
            },
        },
    },
    "ModelCompleteResult": {
        "required": [
            "stop",
            "usage",
        ],
        "properties": {
            "reasoning": {
                "type": "string",
                "nullable": True,
            },
            "stop": {
                "type": "string",
                "nullable": False,
            },
            "text": {
                "type": "string",
                "nullable": False,
            },
            "tool_calls": {
                "type": "array",
                "nullable": False,
            },
            "usage": {
                "type": "object",
                "nullable": False,
            },
        },
    },
    "MemoryPutParams": {
        "required": [
            "kind",
            "id",
            "text",
        ],
        "properties": {
            "id": {
                "type": "string",
                "nullable": False,
            },
            "kind": {
                "type": "string",
                "nullable": False,
            },
            "meta": {
                "type": "object",
                "nullable": False,
            },
            "text": {
                "type": "string",
                "nullable": False,
            },
        },
    },
    "MemoryQueryParams": {
        "required": [
            "text",
            "k",
        ],
        "properties": {
            "filter": {
                "type": "object",
                "nullable": False,
            },
            "k": {
                "type": "integer",
                "nullable": False,
                "minimum": 1,
            },
            "kind": {
                "type": "string",
                "nullable": True,
            },
            "text": {
                "type": "string",
                "nullable": False,
            },
        },
    },
    "MemoryQueryResult": {
        "required": [
            "items",
        ],
        "properties": {
            "items": {
                "type": "array",
                "nullable": False,
            },
        },
    },
    "MemoryDeleteParams": {
        "required": [
            "id",
        ],
        "properties": {
            "id": {
                "type": "string",
                "nullable": False,
            },
        },
    },
    "CardShowParams": {
        "required": [
            "kind",
            "title",
            "data",
        ],
        "properties": {
            "data": {
                "type": "any",
                "nullable": True,
            },
            "kind": {
                "type": "string",
                "nullable": False,
            },
            "room": {
                "type": "string",
                "nullable": True,
            },
            "title": {
                "type": "string",
                "nullable": False,
            },
        },
    },
    "CardShowResult": {
        "required": [
            "card",
        ],
        "properties": {
            "card": {
                "type": "string",
                "nullable": False,
            },
        },
    },
    "CardUpdateParams": {
        "required": [
            "card",
            "data",
        ],
        "properties": {
            "card": {
                "type": "string",
                "nullable": False,
            },
            "data": {
                "type": "any",
                "nullable": True,
            },
        },
    },
    "HostNotifyParams": {
        "required": [
            "message",
        ],
        "properties": {
            "level": {
                "type": "string",
                "nullable": False,
            },
            "message": {
                "type": "string",
                "nullable": False,
            },
            "room": {
                "type": "string",
                "nullable": True,
            },
        },
    },
    "HostArtifactGetParams": {
        "required": [
            "artifact",
        ],
        "properties": {
            "artifact": {
                "type": "string",
                "nullable": False,
            },
            "limit": {
                "type": "integer",
                "nullable": True,
                "minimum": 0,
            },
            "offset": {
                "type": "integer",
                "nullable": False,
                "minimum": 0,
            },
        },
    },
    "HostArtifactGetResult": {
        "required": [
            "content",
            "encoding",
            "total_size",
            "eof",
        ],
        "properties": {
            "content": {
                "type": "string",
                "nullable": False,
            },
            "encoding": {
                "type": "string",
                "nullable": False,
            },
            "eof": {
                "type": "boolean",
                "nullable": False,
            },
            "mime": {
                "type": "string",
                "nullable": True,
            },
            "total_size": {
                "type": "integer",
                "nullable": False,
                "minimum": 0,
            },
        },
    },
    "HostArtifactPutParams": {
        "required": [
            "content",
        ],
        "properties": {
            "content": {
                "type": "string",
                "nullable": False,
            },
            "encoding": {
                "type": "string",
                "nullable": True,
            },
            "mime": {
                "type": "string",
                "nullable": True,
            },
        },
    },
    "HostArtifactPutResult": {
        "required": [
            "artifact",
            "size",
        ],
        "properties": {
            "artifact": {
                "type": "string",
                "nullable": False,
            },
            "mime": {
                "type": "string",
                "nullable": True,
            },
            "size": {
                "type": "integer",
                "nullable": False,
                "minimum": 0,
            },
        },
    },
    "HostTraceQueryParams": {
        "required": [],
        "properties": {
            "failure_code": {
                "type": "string",
                "nullable": True,
            },
            "limit": {
                "type": "integer",
                "nullable": True,
                "minimum": 0,
            },
            "node": {
                "type": "string",
                "nullable": True,
            },
            "since_ms": {
                "type": "integer",
                "nullable": True,
            },
            "task": {
                "type": "string",
                "nullable": True,
            },
        },
    },
    "HostTraceQueryResult": {
        "required": [
            "items",
        ],
        "properties": {
            "items": {
                "type": "array",
                "nullable": False,
            },
        },
    },
    "HostConfigGetParams": {
        "required": [],
        "properties": {
            "key": {
                "type": "string",
                "nullable": True,
            },
        },
    },
    "HostConfigGetResult": {
        "required": [
            "config",
        ],
        "properties": {
            "config": {
                "type": "object",
                "nullable": False,
            },
        },
    },
}
