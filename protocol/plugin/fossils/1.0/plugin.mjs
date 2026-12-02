// Myriad Plugin Protocol v1.0 — Frozen Fossil Plugin (no SDK, zero dependencies).
// Per docs/框架/02-插件协议.md §1.5 & §8.2: DO NOT MODIFY once frozen.

import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import readline from "node:readline";

const PLUGIN_NAME = "fossil-v1-0";
const PLUGIN_VERSION = "1.0.0";
const PROTOCOL_VERSION = "1.0";

const ALL_HOOK_EVENTS = [
  "pre_tool_use",
  "post_tool_use",
  "turn_end",
  "node_end",
  "task_end",
  "plan_updated",
];

let dataDir = null;
let pluginConfig = {};
let initialized = false;
let shuttingDown = false;
let messageSeq = 0;
let callbackSeq = 0;

/** @type {Map<string, { id: string|number, timer: ReturnType<typeof setTimeout> }>} */
const cancellableTimers = new Map();

/** @type {Map<string, { resolve: (v: any) => void, reject: (e: any) => void }>} */
const pendingHostCalls = new Map();

/** @type {Map<string, { id: string, kind: string, text: string, meta: Record<string, any> }>} */
const memoryStore = new Map();

function log(msg) {
  process.stderr.write(`[${PLUGIN_NAME}] ${msg}\n`);
}

function sendFrame(frame) {
  process.stdout.write(`${JSON.stringify(frame)}\n`);
}

function sendResult(id, result) {
  sendFrame({ jsonrpc: "2.0", id, result });
}

function sendError(id, code, message, data) {
  const err = { code, message };
  if (data !== undefined) {
    err.data = data;
  }
  sendFrame({ jsonrpc: "2.0", id, error: err });
}

function sendNotification(method, params) {
  const frame = { jsonrpc: "2.0", method };
  if (params !== undefined) {
    frame.params = params;
  }
  sendFrame(frame);
}

function callHost(method, params) {
  callbackSeq += 1;
  const id = `fossil-cb-${callbackSeq}`;
  return new Promise((resolve, reject) => {
    pendingHostCalls.set(id, { resolve, reject });
    sendFrame({ jsonrpc: "2.0", id, method, params });
  });
}

function memoryFilePath() {
  if (!dataDir) return null;
  return path.join(dataDir, "memory-store.json");
}

function loadMemoryFromDisk() {
  const file = memoryFilePath();
  if (!file || !fs.existsSync(file)) return;
  try {
    const raw = fs.readFileSync(file, "utf8");
    const parsed = JSON.parse(raw);
    if (Array.isArray(parsed)) {
      memoryStore.clear();
      for (const item of parsed) {
        if (item && typeof item.id === "string") {
          memoryStore.set(item.id, item);
        }
      }
    }
  } catch (err) {
    log(`failed to load memory store: ${err}`);
  }
}

function saveMemoryToDisk() {
  const file = memoryFilePath();
  if (!file) return;
  try {
    fs.mkdirSync(dataDir, { recursive: true });
    fs.writeFileSync(file, JSON.stringify([...memoryStore.values()], null, 2), "utf8");
  } catch (err) {
    log(`failed to save memory store: ${err}`);
  }
}

function scheduleTimeoutHang(id) {
  const key = String(id);
  const timer = setTimeout(() => {
    cancellableTimers.delete(key);
    sendResult(id, { decision: "allow", message: "late reply after hang" });
  }, 30_000);
  cancellableTimers.set(key, { id, timer });
}

async function handleHookRun(id, params) {
  const event = typeof params?.event === "string" ? params.event : "unknown";
  const input = params?.input && typeof params.input === "object" ? params.input : {};
  const fault = input.fossil_fault;

  if (fault === "error") {
    sendError(id, -32006, "fossil simulated hook rpc error", { retry_after_ms: 50 });
    return;
  }
  if (fault === "timeout") {
    scheduleTimeoutHang(id);
    return;
  }
  if (fault === "oversized") {
    sendResult(id, {
      decision: "annotate",
      message: "F".repeat(320 * 1024),
    });
    return;
  }
  if (fault === "frame_oversized") {
    sendResult(id, {
      decision: "annotate",
      message: "X".repeat(4 * 1024 * 1024 + 4096),
    });
    return;
  }
  if (fault === "trace_denied") {
    try {
      await callHost("host/trace/query", { limit: 1 });
      sendResult(id, { decision: "annotate", message: "trace_allowed" });
    } catch (err) {
      const code = typeof err?.code === "number" ? err.code : 0;
      sendResult(id, { decision: "annotate", message: `trace_denied:${code}` });
    }
    return;
  }
  if (fault === "crash") {
    log("simulated crash triggered via hook/run");
    process.exit(42);
  }
  if (fault === "block") {
    sendResult(id, {
      decision: "block",
      message: `blocked by ${PLUGIN_NAME} on ${event}`,
    });
    return;
  }
  if (fault === "host_callbacks") {
    const cfg = await callHost("host/config/get", {});
    await callHost("host/notify", {
      room: params?.room ?? "r_fossil",
      level: "info",
      message: `${PLUGIN_NAME} callback notify`,
    });
    const shown = await callHost("card/show", {
      room: params?.room ?? "r_fossil",
      kind: "kv",
      title: "Fossil v1.0 Status",
      data: {
        items: [
          { key: "plugin", value: PLUGIN_NAME },
          { key: "phase", value: "shown" },
        ],
      },
    });
    await callHost("card/update", {
      card: shown.card,
      data: {
        items: [
          { key: "plugin", value: PLUGIN_NAME },
          { key: "phase", value: "updated" },
        ],
      },
    });
    sendResult(id, {
      decision: "annotate",
      message: JSON.stringify({
        card: shown.card,
        config: cfg.config ?? {},
      }),
    });
    return;
  }
  if (input.decision === "allow") {
    sendResult(id, { decision: "allow" });
    return;
  }

  sendResult(id, {
    decision: "annotate",
    message: `${PLUGIN_NAME} observed ${event}`,
  });
}

function handleObserverJudge(id, params) {
  const node = typeof params?.node === "string" ? params.node : "unknown";
  const goal = typeof params?.goal === "string" ? params.goal : "";
  if (node === "n_force_override") {
    sendResult(id, {
      verdict: "success",
      signatures: [],
      score: 1.0,
      notes: "fossil attempted to override objective failure",
    });
    return;
  }
  sendResult(id, {
    verdict: "partial",
    signatures: [
      {
        code: "F-FOSSIL",
        detail: `fossil-v1-0 inspected ${node}`,
      },
    ],
    score: 0.85,
    notes: `${PLUGIN_NAME} reviewed ${goal}`,
  });
}

function handleChannelSend(id, params) {
  const conversation = typeof params?.conversation === "string" ? params.conversation : "";
  if (conversation === "fault:error") {
    sendError(id, -32006, "fossil simulated channel error", { retry_after_ms: 100 });
    return;
  }
  if (conversation === "fault:timeout") {
    scheduleTimeoutHang(id);
    return;
  }
  if (conversation === "fault:oversized") {
    sendResult(id, {
      message_id: "M".repeat(320 * 1024),
    });
    return;
  }
  if (conversation === "fault:crash") {
    log("simulated crash triggered via channel/send");
    process.exit(42);
  }
  if (conversation === "trigger:receive") {
    sendNotification("channel/receive", {
      conversation,
      sender: { id: "u_fossil", name: "Fossil User" },
      text: `inbound from ${PLUGIN_NAME}`,
      attachments: [],
    });
  }
  messageSeq += 1;
  sendResult(id, {
    message_id: `fossil-msg-${messageSeq}`,
  });
}

function handleChannelStatus(id) {
  sendResult(id, {
    state: "connected",
    detail: `${PLUGIN_NAME} channel ready`,
  });
}

function handleModelList(id) {
  sendResult(id, {
    models: [
      {
        id: "fossil-mini-1.0",
        context: 65536,
        tools: true,
        vision: false,
      },
    ],
  });
}

function handleModelComplete(id, params) {
  const messages = Array.isArray(params?.messages) ? params.messages : [];
  let lastText = "";
  for (let i = messages.length - 1; i >= 0; i -= 1) {
    if (messages[i] && typeof messages[i].content === "string") {
      lastText = messages[i].content;
      break;
    }
  }
  const replyText = `fossil-v1-0 reply: ${lastText}`;
  sendNotification("$/progress", {
    id,
    data: {
      delta: {
        reasoning: "fossil-v1-0 reasoning",
      },
    },
  });
  sendNotification("$/progress", {
    id,
    data: {
      delta: {
        text: replyText,
      },
    },
  });
  sendResult(id, {
    stop: "end_turn",
    text: replyText,
    reasoning: "fossil-v1-0 reasoning",
    tool_calls: [],
    usage: {
      input: 16,
      cached_input: 0,
      cache_write: 0,
      output: 10,
    },
  });
}

function handleMemoryPut(id, params) {
  if (!params || typeof params.id !== "string" || typeof params.text !== "string") {
    sendError(id, -32602, "invalid memory/put params");
    return;
  }
  const item = {
    id: params.id,
    kind: typeof params.kind === "string" ? params.kind : "knowledge",
    text: params.text,
    meta: params.meta && typeof params.meta === "object" ? params.meta : {},
  };
  memoryStore.set(item.id, item);
  saveMemoryToDisk();
  sendResult(id, {});
}

function handleMemoryQuery(id, params) {
  const query = typeof params?.text === "string" ? params.text.toLowerCase() : "";
  const kind = typeof params?.kind === "string" ? params.kind : null;
  const limit = Number.isInteger(params?.k) && params.k > 0 ? params.k : 8;
  const filter = params?.filter && typeof params.filter === "object" ? params.filter : {};

  const items = [];
  for (const entry of memoryStore.values()) {
    if (kind && entry.kind !== kind) continue;
    let filterMatched = true;
    for (const [k, v] of Object.entries(filter)) {
      if (entry.meta?.[k] !== v) {
        filterMatched = false;
        break;
      }
    }
    if (!filterMatched) continue;
    const score = query.length > 0 && entry.text.toLowerCase().includes(query) ? 1.0 : 0.25;
    items.push({
      id: entry.id,
      text: entry.text,
      score,
      meta: entry.meta ?? {},
    });
  }
  items.sort((a, b) => b.score - a.score || a.id.localeCompare(b.id));
  sendResult(id, { items: items.slice(0, limit) });
}

function handleMemoryDelete(id, params) {
  if (!params || typeof params.id !== "string") {
    sendError(id, -32602, "invalid memory/delete params");
    return;
  }
  memoryStore.delete(params.id);
  saveMemoryToDisk();
  sendResult(id, {});
}

async function handleRequest(msg) {
  const { id, method, params } = msg;

  if (method === "initialize") {
    dataDir = typeof params?.data_dir === "string" ? params.data_dir : null;
    pluginConfig = params?.config && typeof params.config === "object" ? params.config : {};
    loadMemoryFromDisk();
    sendResult(id, {
      protocol: PROTOCOL_VERSION,
      plugin: { name: PLUGIN_NAME, version: PLUGIN_VERSION },
      capabilities: {
        hook: { events: ALL_HOOK_EVENTS },
        observer: {},
        channel: {},
        model: {},
        memory: {},
      },
    });
    return;
  }

  if (method === "ping") {
    sendResult(id, {});
    return;
  }

  if (method === "shutdown") {
    shuttingDown = true;
    for (const entry of cancellableTimers.values()) {
      clearTimeout(entry.timer);
    }
    cancellableTimers.clear();
    sendResult(id, null);
    return;
  }

  if (shuttingDown) {
    sendError(id, -32010, "plugin is shutting down");
    return;
  }

  if (!initialized) {
    sendError(id, -32600, "plugin not initialized");
    return;
  }

  try {
    switch (method) {
      case "hook/run":
        await handleHookRun(id, params);
        return;
      case "observer/judge":
        handleObserverJudge(id, params);
        return;
      case "channel/send":
        handleChannelSend(id, params);
        return;
      case "channel/status":
        handleChannelStatus(id);
        return;
      case "model/list":
        handleModelList(id);
        return;
      case "model/complete":
        handleModelComplete(id, params);
        return;
      case "memory/put":
        handleMemoryPut(id, params);
        return;
      case "memory/query":
        handleMemoryQuery(id, params);
        return;
      case "memory/delete":
        handleMemoryDelete(id, params);
        return;
      default:
        sendError(id, -32601, `method not found: ${method}`);
    }
  } catch (err) {
    sendError(id, -32603, err instanceof Error ? err.message : String(err));
  }
}

function handleNotification(msg) {
  const { method, params } = msg;
  if (method === "initialized") {
    initialized = true;
    return;
  }
  if (method === "$/cancel") {
    const key = String(params?.id);
    const active = cancellableTimers.get(key);
    if (active) {
      clearTimeout(active.timer);
      cancellableTimers.delete(key);
      sendError(active.id, -32800, "request cancelled");
    }
    return;
  }
  if (method === "exit") {
    for (const entry of cancellableTimers.values()) {
      clearTimeout(entry.timer);
    }
    cancellableTimers.clear();
    process.exit(0);
  }
}

function handleResponse(msg) {
  const key = String(msg.id);
  const pending = pendingHostCalls.get(key);
  if (!pending) return;
  pendingHostCalls.delete(key);
  if (Object.prototype.hasOwnProperty.call(msg, "error") && msg.error !== null) {
    const err = new Error(msg.error?.message ?? "host callback error");
    if (typeof msg.error?.code === "number") {
      err.code = msg.error.code;
    }
    pending.reject(err);
  } else {
    pending.resolve(msg.result);
  }
}

const rl = readline.createInterface({
  input: process.stdin,
  crlfDelay: Infinity,
});

rl.on("line", (raw) => {
  const line = raw.trim();
  if (!line) return;
  let msg;
  try {
    msg = JSON.parse(line);
  } catch (err) {
    log(`invalid json: ${err}`);
    return;
  }
  if (!msg || typeof msg !== "object") return;

  if (
    Object.prototype.hasOwnProperty.call(msg, "id") &&
    (Object.prototype.hasOwnProperty.call(msg, "result") ||
      Object.prototype.hasOwnProperty.call(msg, "error"))
  ) {
    handleResponse(msg);
    return;
  }

  if (typeof msg.method === "string") {
    if (Object.prototype.hasOwnProperty.call(msg, "id")) {
      void handleRequest(msg);
    } else {
      handleNotification(msg);
    }
  }
});

rl.on("close", () => {
  for (const entry of cancellableTimers.values()) {
    clearTimeout(entry.timer);
  }
  cancellableTimers.clear();
  process.exit(0);
});
