// DO NOT EDIT — generated from protocol/plugin/v1/*.schema.json by sdk/codegen/generate.mjs.

export const PROTOCOL_VERSION = "1.0";
export const PROTOCOL_MAJOR = 1;
export const PROTOCOL_MINOR = 0;
export const MAX_MESSAGE_BYTES = 4194304;
export const ARTIFACT_HANDLE_THRESHOLD_BYTES = 262144;
export const HANDSHAKE_TIMEOUT_SECS = 10;
export const HEARTBEAT_INTERVAL_SECS = 30;
export const HEARTBEAT_TIMEOUT_SECS = 5;
export const HEARTBEAT_MAX_MISSES = 3;
export const DEFAULT_HOOK_PRIORITY = 100;
export const DEFAULT_HOOK_TIMEOUT_SECS = 15;
export const MAX_HOOK_TIMEOUT_SECS = 120;
export const PLUGIN_NAME_PATTERN = "^[a-z][a-z0-9-]{1,40}$";

export const METHODS = Object.freeze({
  INITIALIZE: "initialize",
  INITIALIZED: "initialized",
  SHUTDOWN: "shutdown",
  EXIT: "exit",
  PING: "ping",
  CANCEL: "$/cancel",
  PROGRESS: "$/progress",
  HOOK_RUN: "hook/run",
  OBSERVER_JUDGE: "observer/judge",
  CHANNEL_SEND: "channel/send",
  CHANNEL_RECEIVE: "channel/receive",
  CHANNEL_STATUS: "channel/status",
  MODEL_LIST: "model/list",
  MODEL_COMPLETE: "model/complete",
  MEMORY_PUT: "memory/put",
  MEMORY_QUERY: "memory/query",
  MEMORY_DELETE: "memory/delete",
  CARD_SHOW: "card/show",
  CARD_UPDATE: "card/update",
  HOST_NOTIFY: "host/notify",
  HOST_ARTIFACT_GET: "host/artifact/get",
  HOST_ARTIFACT_PUT: "host/artifact/put",
  HOST_TRACE_QUERY: "host/trace/query",
  HOST_CONFIG_GET: "host/config/get",
});

export const ERROR_CODES = Object.freeze({
  BUDGET_EXCEEDED: -32005,
  CANCELLED: -32800,
  DEPENDENCY_UNAVAILABLE: -32006,
  INTERNAL_ERROR: -32603,
  INVALID_PARAMS: -32602,
  INVALID_REQUEST: -32600,
  MESSAGE_TOO_LARGE: -32004,
  METHOD_NOT_FOUND: -32601,
  PARSE_ERROR: -32700,
  PERMISSION_DENIED: -32001,
  SHUTTING_DOWN: -32010,
  TIMEOUT: -32002,
  UNSUPPORTED_PROTOCOL_OR_CAPABILITY: -32003,
});

export const CARD_KINDS = Object.freeze(["markdown","table","kv","progress","image"]);
export const CHANNEL_CONNECTION_STATES = Object.freeze(["connected","reconnecting","failed"]);
export const CONFIG_FIELD_TYPES = Object.freeze(["string","integer","number","boolean","array","object"]);
export const HOOK_DECISIONS = Object.freeze(["allow","block","annotate"]);
export const HOOK_EVENTS = Object.freeze(["pre_tool_use","post_tool_use","turn_end","node_end","task_end","plan_updated"]);
export const HOST_NOTIFY_LEVELS = Object.freeze(["info","warn","error"]);
export const MEMORY_KINDS = Object.freeze(["strategy","knowledge","episode"]);
export const MODEL_ROLES = Object.freeze(["system","user","assistant","tool"]);
export const MODEL_STOP_REASONS = Object.freeze(["end_turn","tool_use","max_tokens"]);
export const OBSERVER_VERDICTS = Object.freeze(["success","failure","partial"]);
export const PLUGIN_ORIGINS = Object.freeze(["human","evolved"]);

export const VALIDATION_RULES = Object.freeze({
  "InitializeParams": {
    "required": [
      "protocol",
      "host",
      "data_dir"
    ],
    "properties": {
      "capabilities": {
        "type": "object",
        "nullable": false
      },
      "config": {
        "type": "object",
        "nullable": false
      },
      "data_dir": {
        "type": "string",
        "nullable": false
      },
      "host": {
        "type": "object",
        "nullable": false
      },
      "locale": {
        "type": "string",
        "nullable": true
      },
      "protocol": {
        "type": "string",
        "nullable": false
      }
    }
  },
  "InitializeResult": {
    "required": [
      "protocol",
      "plugin"
    ],
    "properties": {
      "capabilities": {
        "type": "object",
        "nullable": false
      },
      "plugin": {
        "type": "object",
        "nullable": false
      },
      "protocol": {
        "type": "string",
        "nullable": false
      }
    }
  },
  "HookRunParams": {
    "required": [
      "event"
    ],
    "properties": {
      "bot": {
        "type": "string",
        "nullable": true
      },
      "event": {
        "type": "string",
        "nullable": false
      },
      "input": {
        "type": "any",
        "nullable": true
      },
      "node": {
        "type": "string",
        "nullable": true
      },
      "output": {
        "type": "any",
        "nullable": true
      },
      "room": {
        "type": "string",
        "nullable": true
      },
      "task": {
        "type": "string",
        "nullable": true
      },
      "tool": {
        "type": "string",
        "nullable": true
      }
    }
  },
  "HookRunResult": {
    "required": [
      "decision"
    ],
    "properties": {
      "decision": {
        "type": "string",
        "nullable": false
      },
      "message": {
        "type": "string",
        "nullable": true
      }
    }
  },
  "ObserverJudgeParams": {
    "required": [
      "node",
      "goal",
      "objective"
    ],
    "properties": {
      "check": {
        "type": "string",
        "nullable": true
      },
      "diff": {
        "type": "object",
        "nullable": true
      },
      "goal": {
        "type": "string",
        "nullable": false
      },
      "node": {
        "type": "string",
        "nullable": false
      },
      "objective": {
        "type": "object",
        "nullable": false
      },
      "trace": {
        "type": "object",
        "nullable": true
      }
    }
  },
  "ObserverJudgeResult": {
    "required": [
      "verdict"
    ],
    "properties": {
      "notes": {
        "type": "string",
        "nullable": true
      },
      "score": {
        "type": "number",
        "nullable": true,
        "minimum": 0,
        "maximum": 1
      },
      "signatures": {
        "type": "array",
        "nullable": false
      },
      "verdict": {
        "type": "string",
        "nullable": false
      }
    }
  },
  "ChannelSendParams": {
    "required": [
      "conversation",
      "text"
    ],
    "properties": {
      "cards": {
        "type": "array",
        "nullable": false
      },
      "conversation": {
        "type": "string",
        "nullable": false
      },
      "text": {
        "type": "string",
        "nullable": false
      }
    }
  },
  "ChannelSendResult": {
    "required": [
      "message_id"
    ],
    "properties": {
      "message_id": {
        "type": "string",
        "nullable": false
      }
    }
  },
  "ChannelReceiveNotification": {
    "required": [
      "conversation",
      "sender",
      "text"
    ],
    "properties": {
      "attachments": {
        "type": "array",
        "nullable": false
      },
      "conversation": {
        "type": "string",
        "nullable": false
      },
      "sender": {
        "type": "object",
        "nullable": false
      },
      "text": {
        "type": "string",
        "nullable": false
      }
    }
  },
  "ChannelStatusResult": {
    "required": [
      "state"
    ],
    "properties": {
      "detail": {
        "type": "string",
        "nullable": true
      },
      "state": {
        "type": "string",
        "nullable": false
      }
    }
  },
  "ModelListResult": {
    "required": [
      "models"
    ],
    "properties": {
      "models": {
        "type": "array",
        "nullable": false
      }
    }
  },
  "ModelCompleteParams": {
    "required": [
      "model",
      "messages"
    ],
    "properties": {
      "max_tokens": {
        "type": "integer",
        "nullable": true,
        "minimum": 0
      },
      "messages": {
        "type": "array",
        "nullable": false
      },
      "model": {
        "type": "string",
        "nullable": false
      },
      "session_id": {
        "type": "string",
        "nullable": true
      },
      "thinking": {
        "type": "boolean",
        "nullable": true
      },
      "tools": {
        "type": "array",
        "nullable": false
      }
    }
  },
  "ModelProgressData": {
    "required": [
      "delta"
    ],
    "properties": {
      "delta": {
        "type": "object",
        "nullable": false
      }
    }
  },
  "ModelCompleteResult": {
    "required": [
      "stop",
      "usage"
    ],
    "properties": {
      "reasoning": {
        "type": "string",
        "nullable": true
      },
      "stop": {
        "type": "string",
        "nullable": false
      },
      "text": {
        "type": "string",
        "nullable": false
      },
      "tool_calls": {
        "type": "array",
        "nullable": false
      },
      "usage": {
        "type": "object",
        "nullable": false
      }
    }
  },
  "MemoryPutParams": {
    "required": [
      "kind",
      "id",
      "text"
    ],
    "properties": {
      "id": {
        "type": "string",
        "nullable": false
      },
      "kind": {
        "type": "string",
        "nullable": false
      },
      "meta": {
        "type": "object",
        "nullable": false
      },
      "text": {
        "type": "string",
        "nullable": false
      }
    }
  },
  "MemoryQueryParams": {
    "required": [
      "text",
      "k"
    ],
    "properties": {
      "filter": {
        "type": "object",
        "nullable": false
      },
      "k": {
        "type": "integer",
        "nullable": false,
        "minimum": 1
      },
      "kind": {
        "type": "string",
        "nullable": true
      },
      "text": {
        "type": "string",
        "nullable": false
      }
    }
  },
  "MemoryQueryResult": {
    "required": [
      "items"
    ],
    "properties": {
      "items": {
        "type": "array",
        "nullable": false
      }
    }
  },
  "MemoryDeleteParams": {
    "required": [
      "id"
    ],
    "properties": {
      "id": {
        "type": "string",
        "nullable": false
      }
    }
  },
  "CardShowParams": {
    "required": [
      "kind",
      "title",
      "data"
    ],
    "properties": {
      "data": {
        "type": "any",
        "nullable": true
      },
      "kind": {
        "type": "string",
        "nullable": false
      },
      "room": {
        "type": "string",
        "nullable": true
      },
      "title": {
        "type": "string",
        "nullable": false
      }
    }
  },
  "CardShowResult": {
    "required": [
      "card"
    ],
    "properties": {
      "card": {
        "type": "string",
        "nullable": false
      }
    }
  },
  "CardUpdateParams": {
    "required": [
      "card",
      "data"
    ],
    "properties": {
      "card": {
        "type": "string",
        "nullable": false
      },
      "data": {
        "type": "any",
        "nullable": true
      }
    }
  },
  "HostNotifyParams": {
    "required": [
      "message"
    ],
    "properties": {
      "level": {
        "type": "string",
        "nullable": false
      },
      "message": {
        "type": "string",
        "nullable": false
      },
      "room": {
        "type": "string",
        "nullable": true
      }
    }
  },
  "HostArtifactGetParams": {
    "required": [
      "artifact"
    ],
    "properties": {
      "artifact": {
        "type": "string",
        "nullable": false
      },
      "limit": {
        "type": "integer",
        "nullable": true,
        "minimum": 0
      },
      "offset": {
        "type": "integer",
        "nullable": false,
        "minimum": 0
      }
    }
  },
  "HostArtifactGetResult": {
    "required": [
      "content",
      "encoding",
      "total_size",
      "eof"
    ],
    "properties": {
      "content": {
        "type": "string",
        "nullable": false
      },
      "encoding": {
        "type": "string",
        "nullable": false
      },
      "eof": {
        "type": "boolean",
        "nullable": false
      },
      "mime": {
        "type": "string",
        "nullable": true
      },
      "total_size": {
        "type": "integer",
        "nullable": false,
        "minimum": 0
      }
    }
  },
  "HostArtifactPutParams": {
    "required": [
      "content"
    ],
    "properties": {
      "content": {
        "type": "string",
        "nullable": false
      },
      "encoding": {
        "type": "string",
        "nullable": true
      },
      "mime": {
        "type": "string",
        "nullable": true
      }
    }
  },
  "HostArtifactPutResult": {
    "required": [
      "artifact",
      "size"
    ],
    "properties": {
      "artifact": {
        "type": "string",
        "nullable": false
      },
      "mime": {
        "type": "string",
        "nullable": true
      },
      "size": {
        "type": "integer",
        "nullable": false,
        "minimum": 0
      }
    }
  },
  "HostTraceQueryParams": {
    "required": [],
    "properties": {
      "failure_code": {
        "type": "string",
        "nullable": true
      },
      "limit": {
        "type": "integer",
        "nullable": true,
        "minimum": 0
      },
      "node": {
        "type": "string",
        "nullable": true
      },
      "since_ms": {
        "type": "integer",
        "nullable": true
      },
      "task": {
        "type": "string",
        "nullable": true
      }
    }
  },
  "HostTraceQueryResult": {
    "required": [
      "items"
    ],
    "properties": {
      "items": {
        "type": "array",
        "nullable": false
      }
    }
  },
  "HostConfigGetParams": {
    "required": [],
    "properties": {
      "key": {
        "type": "string",
        "nullable": true
      }
    }
  },
  "HostConfigGetResult": {
    "required": [
      "config"
    ],
    "properties": {
      "config": {
        "type": "object",
        "nullable": false
      }
    }
  }
});
