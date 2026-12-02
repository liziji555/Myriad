// Myriad Plugin Protocol v1.0 — Frozen Fossil MCP Server (no SDK, zero dependencies).
// Implements plain MCP 2025-06-18 stdio JSON-RPC 2.0 per docs/框架/02-插件协议.md §1.2 & §8.2.
// DO NOT MODIFY once frozen.

import process from "node:process";
import readline from "node:readline";

const SERVER_INFO = {
  name: "fossil-v1-0-mcp",
  version: "1.0.0",
};

const TOOLS = [
  {
    name: "fossil_echo",
    description: "Echo input text from the frozen v1.0 fossil MCP tool",
    inputSchema: {
      type: "object",
      properties: {
        text: { type: "string", description: "Text to echo" },
      },
      required: ["text"],
    },
    annotations: {
      readOnlyHint: true,
      destructiveHint: false,
      idempotentHint: true,
      openWorldHint: false,
    },
  },
  {
    name: "fossil_add",
    description: "Add two numbers in the frozen v1.0 fossil MCP tool",
    inputSchema: {
      type: "object",
      properties: {
        a: { type: "number" },
        b: { type: "number" },
      },
      required: ["a", "b"],
    },
    annotations: {
      readOnlyHint: true,
      destructiveHint: false,
      idempotentHint: true,
      openWorldHint: false,
    },
  },
];

function send(obj) {
  process.stdout.write(`${JSON.stringify(obj)}\n`);
}

function sendResult(id, result) {
  send({ jsonrpc: "2.0", id, result });
}

function sendError(id, code, message) {
  send({ jsonrpc: "2.0", id, error: { code, message } });
}

function handleRequest(msg) {
  const { id, method, params } = msg;

  switch (method) {
    case "initialize": {
      const requested =
        typeof params?.protocolVersion === "string" ? params.protocolVersion : "2025-06-18";
      sendResult(id, {
        protocolVersion: requested,
        capabilities: { tools: {} },
        serverInfo: SERVER_INFO,
      });
      return;
    }
    case "ping": {
      sendResult(id, {});
      return;
    }
    case "tools/list": {
      sendResult(id, { tools: TOOLS });
      return;
    }
    case "tools/call": {
      const name = params?.name;
      const args = params?.arguments && typeof params.arguments === "object" ? params.arguments : {};
      if (name === "fossil_echo") {
        const text = typeof args.text === "string" ? args.text : "";
        sendResult(id, {
          content: [{ type: "text", text: `fossil-echo:${text}` }],
          isError: false,
        });
        return;
      }
      if (name === "fossil_add") {
        const a = Number(args.a);
        const b = Number(args.b);
        if (!Number.isFinite(a) || !Number.isFinite(b)) {
          sendResult(id, {
            content: [{ type: "text", text: "invalid numbers" }],
            isError: true,
          });
          return;
        }
        sendResult(id, {
          content: [{ type: "text", text: String(a + b) }],
          isError: false,
        });
        return;
      }
      sendError(id, -32602, `unknown tool: ${name}`);
      return;
    }
    default:
      sendError(id, -32601, `method not found: ${method}`);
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
  } catch {
    return;
  }
  if (!msg || typeof msg !== "object" || typeof msg.method !== "string") return;
  if (Object.prototype.hasOwnProperty.call(msg, "id")) {
    handleRequest(msg);
  }
});

rl.on("close", () => {
  process.exit(0);
});
