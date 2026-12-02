import test from "node:test";
import assert from "node:assert/strict";
import { PassThrough } from "node:stream";
import readline from "node:readline";
import {
  defineMcpServer,
  definePlugin,
  ERROR_CODES,
  METHODS,
  PluginRpcError,
} from "../src/index.js";

function createRpcHarness(server) {
  const input = new PassThrough();
  const output = new PassThrough();
  const stderr = new PassThrough();
  const lines = [];
  const waiters = [];

  const rl = readline.createInterface({ input: output, crlfDelay: Infinity });
  rl.on("line", (line) => {
    const parsed = JSON.parse(line);
    if (waiters.length > 0) {
      const w = waiters.shift();
      w(parsed);
    } else {
      lines.push(parsed);
    }
  });

  const done = server.serve({
    input,
    output,
    stderr,
    exit: () => {},
  });

  return {
    send(msg) {
      input.write(`${JSON.stringify(msg)}\n`);
    },
    nextFrame() {
      if (lines.length > 0) return Promise.resolve(lines.shift());
      return new Promise((resolve) => waiters.push(resolve));
    },
    async close() {
      input.end();
      await done;
      rl.close();
    },
  };
}

test("plugin lifecycle, schema validation, cancellation, and host callback", async () => {
  let cancelled = false;
  const plugin = definePlugin({
    name: "ts-test-plugin",
    version: "0.1.0",
    hook: {
      events: ["pre_tool_use"],
      async run(params, ctx) {
        if (params.tool === "slow") {
          await new Promise((resolve) => {
            ctx.signal.addEventListener("abort", () => {
              cancelled = true;
              resolve();
            });
          });
          throw new PluginRpcError(ERROR_CODES.CANCELLED, "cancelled");
        }
        const cfg = await ctx.host.getConfig({ key: "greeting" });
        return { decision: "annotate", message: String(cfg.config.greeting ?? "ok") };
      },
    },
  });

  const h = createRpcHarness(plugin);
  h.send({
    jsonrpc: "2.0",
    id: 1,
    method: METHODS.INITIALIZE,
    params: {
      protocol: "1.0",
      host: { name: "myriad", version: "1.2.2" },
      capabilities: { "host/notify": {} },
      config: { greeting: "hi" },
      data_dir: "/tmp/ts-test",
    },
  });
  const initResp = await h.nextFrame();
  assert.equal(initResp.id, 1);
  assert.equal(initResp.result.plugin.name, "ts-test-plugin");
  assert.deepEqual(initResp.result.capabilities.hook.events, ["pre_tool_use"]);

  h.send({ jsonrpc: "2.0", method: METHODS.INITIALIZED, params: {} });

  // Ping
  h.send({ jsonrpc: "2.0", id: 2, method: METHODS.PING, params: {} });
  assert.deepEqual((await h.nextFrame()).result, {});

  // Invalid params (-32602)
  h.send({ jsonrpc: "2.0", id: 3, method: METHODS.HOOK_RUN, params: {} });
  const badResp = await h.nextFrame();
  assert.equal(badResp.error.code, ERROR_CODES.INVALID_PARAMS);

  // Unknown method (-32601)
  h.send({ jsonrpc: "2.0", id: 4, method: METHODS.OBSERVER_JUDGE, params: {} });
  assert.equal((await h.nextFrame()).error.code, ERROR_CODES.METHOD_NOT_FOUND);

  // Hook run + host/config/get callback
  h.send({ jsonrpc: "2.0", id: 5, method: METHODS.HOOK_RUN, params: { event: "pre_tool_use" } });
  const cbReq = await h.nextFrame();
  assert.equal(cbReq.method, METHODS.HOST_CONFIG_GET);
  h.send({ jsonrpc: "2.0", id: cbReq.id, result: { config: { greeting: "hello-sdk" } } });
  const hookResp = await h.nextFrame();
  assert.deepEqual(hookResp.result, { decision: "annotate", message: "hello-sdk" });

  // Card helper allows data: null (required nullable any) and rejects null for non-nullable optional fields
  h.send({
    jsonrpc: "2.0",
    id: 6,
    method: METHODS.HOOK_RUN,
    params: { event: "pre_tool_use" },
  });
  // Hook calls getConfig first; let's verify assertMatchesRule directly via imported helper below as well.
  const cbReqNull = await h.nextFrame();
  h.send({ jsonrpc: "2.0", id: cbReqNull.id, result: { config: { greeting: "ok" } } });
  await h.nextFrame();

  // $/cancel
  h.send({ jsonrpc: "2.0", id: 7, method: METHODS.HOOK_RUN, params: { event: "pre_tool_use", tool: "slow" } });
  h.send({ jsonrpc: "2.0", method: METHODS.CANCEL, params: { id: 7 } });
  const cancelResp = await h.nextFrame();
  assert.equal(cancelResp.id, 7);
  assert.equal(cancelResp.error.code, ERROR_CODES.CANCELLED);
  assert.equal(cancelled, true);

  // Shutdown
  h.send({ jsonrpc: "2.0", id: 8, method: METHODS.SHUTDOWN, params: {} });
  assert.equal((await h.nextFrame()).result, null);
  await h.close();
});

test("validate rejects non-nullable null while allowing required data: null", async () => {
  const { assertMatchesRule } = await import("../src/index.js");
  assertMatchesRule("CardUpdateParams", { card: "c_1", data: null });
  assertMatchesRule("CardShowParams", { kind: "markdown", title: "Empty", data: null });
  assert.throws(
    () => assertMatchesRule("HostNotifyParams", { message: "hi", level: null }),
    (err) => err instanceof PluginRpcError && err.code === ERROR_CODES.INVALID_PARAMS
  );
});

test("mcp server lists and invokes tools", async () => {
  const mcp = defineMcpServer({
    name: "ts-mcp",
    version: "0.1.0",
    tools: [
      {
        name: "echo",
        description: "echo text",
        inputSchema: { type: "object", properties: { text: { type: "string" } }, required: ["text"] },
        handler: ({ text }) => `echo:${text}`,
      },
    ],
  });

  const h = createRpcHarness(mcp);
  h.send({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-06-18" } });
  const init = await h.nextFrame();
  assert.equal(init.result.serverInfo.name, "ts-mcp");

  h.send({ jsonrpc: "2.0", id: 2, method: "tools/list", params: {} });
  const list = await h.nextFrame();
  assert.equal(list.result.tools[0].name, "echo");

  h.send({ jsonrpc: "2.0", id: 3, method: "tools/call", params: { name: "echo", arguments: { text: "ok" } } });
  const call = await h.nextFrame();
  assert.equal(call.result.content[0].text, "echo:ok");
  await h.close();
});
