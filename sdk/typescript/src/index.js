import process from "node:process";
import readline from "node:readline";
import {
  ERROR_CODES,
  MAX_MESSAGE_BYTES,
  METHODS,
  PROTOCOL_MAJOR,
  PROTOCOL_VERSION,
} from "./generated.js";
import { assertMatchesRule, PluginRpcError } from "./validate.js";

export * from "./generated.js";
export { assertMatchesRule, PluginRpcError } from "./validate.js";

function parseMajorVersion(version) {
  if (typeof version !== "string") return null;
  const head = version.split(".")[0];
  const n = Number(head);
  return Number.isInteger(n) && n >= 0 ? n : null;
}

class JsonRpcPeer {
  constructor(pluginName, input, output, errStream) {
    this.pluginName = pluginName;
    this.input = input;
    this.output = output;
    this.errStream = errStream;
    this.seq = 0;
    this.pending = new Map();
    this.cancellations = new Map();
  }

  log(message) {
    this.errStream.write(`[${this.pluginName}] ${String(message)}\n`);
  }

  sendFrame(frame) {
    const line = `${JSON.stringify(frame)}\n`;
    if (Buffer.byteLength(line, "utf8") > MAX_MESSAGE_BYTES) {
      throw new PluginRpcError(
        ERROR_CODES.MESSAGE_TOO_LARGE,
        `JSON-RPC message exceeds ${MAX_MESSAGE_BYTES} bytes`
      );
    }
    this.output.write(line);
  }

  sendResult(id, result) {
    try {
      this.sendFrame({ jsonrpc: "2.0", id, result });
    } catch (err) {
      if (err instanceof PluginRpcError) {
        this.sendError(id, err.code, err.message, err.data);
        return;
      }
      throw err;
    }
  }

  sendError(id, code, message, data) {
    const error = { code, message: String(message) };
    if (data !== undefined && data !== null && Object.keys(data).length > 0) {
      error.data = data;
    }
    const line = `${JSON.stringify({ jsonrpc: "2.0", id, error })}\n`;
    this.output.write(line);
  }

  sendNotification(method, params) {
    const frame = { jsonrpc: "2.0", method };
    if (params !== undefined) frame.params = params;
    this.sendFrame(frame);
  }

  callHost(method, params) {
    this.seq += 1;
    const id = `${this.pluginName}-cb-${this.seq}`;
    return new Promise((resolve, reject) => {
      this.pending.set(String(id), { resolve, reject });
      try {
        this.sendFrame({ jsonrpc: "2.0", id, method, params });
      } catch (err) {
        this.pending.delete(String(id));
        reject(err);
      }
    });
  }

  handleIncomingResponse(msg) {
    const key = String(msg.id);
    const waiter = this.pending.get(key);
    if (!waiter) return false;
    this.pending.delete(key);
    if (msg.error !== undefined) {
      waiter.reject(
        new PluginRpcError(
          typeof msg.error.code === "number" ? msg.error.code : ERROR_CODES.INTERNAL_ERROR,
          msg.error.message || "host error",
          { data: msg.error.data }
        )
      );
    } else {
      waiter.resolve(msg.result);
    }
    return true;
  }

  rejectPending(reason) {
    for (const waiter of this.pending.values()) {
      waiter.reject(new PluginRpcError(ERROR_CODES.SHUTTING_DOWN, reason));
    }
    this.pending.clear();
  }
}

function buildCapabilityDispatch(spec, getContext) {
  const routes = new Map();
  const declaredCaps = {};

  if (spec.hook) {
    const events = Array.isArray(spec.hook.events) ? spec.hook.events : [];
    declaredCaps.hook = { events };
    routes.set(METHODS.HOOK_RUN, {
      paramRule: "HookRunParams",
      resultRule: "HookRunResult",
      handler: spec.hook.run,
    });
  }
  if (spec.observer) {
    declaredCaps.observer = {};
    routes.set(METHODS.OBSERVER_JUDGE, {
      paramRule: "ObserverJudgeParams",
      resultRule: "ObserverJudgeResult",
      handler: spec.observer.judge,
    });
  }
  if (spec.channel) {
    declaredCaps.channel = {};
    routes.set(METHODS.CHANNEL_SEND, {
      paramRule: "ChannelSendParams",
      resultRule: "ChannelSendResult",
      handler: spec.channel.send,
    });
    routes.set(METHODS.CHANNEL_STATUS, {
      paramRule: null,
      resultRule: "ChannelStatusResult",
      handler: spec.channel.status,
    });
  }
  if (spec.model) {
    declaredCaps.model = {};
    routes.set(METHODS.MODEL_LIST, {
      paramRule: null,
      resultRule: "ModelListResult",
      handler: spec.model.list,
    });
    routes.set(METHODS.MODEL_COMPLETE, {
      paramRule: "ModelCompleteParams",
      resultRule: "ModelCompleteResult",
      handler: spec.model.complete,
    });
  }
  if (spec.memory) {
    declaredCaps.memory = {};
    routes.set(METHODS.MEMORY_PUT, {
      paramRule: "MemoryPutParams",
      resultRule: null,
      handler: spec.memory.put,
    });
    routes.set(METHODS.MEMORY_QUERY, {
      paramRule: "MemoryQueryParams",
      resultRule: "MemoryQueryResult",
      handler: spec.memory.query,
    });
    routes.set(METHODS.MEMORY_DELETE, {
      paramRule: "MemoryDeleteParams",
      resultRule: null,
      handler: spec.memory.delete,
    });
  }

  return { routes, declaredCaps, getContext };
}

function createHostApi(peer) {
  return {
    async notify(params) {
      assertMatchesRule("HostNotifyParams", params);
      return peer.callHost(METHODS.HOST_NOTIFY, params);
    },
    async getConfig(params = {}) {
      assertMatchesRule("HostConfigGetParams", params);
      return peer.callHost(METHODS.HOST_CONFIG_GET, params);
    },
    async showCard(params) {
      assertMatchesRule("CardShowParams", params);
      return peer.callHost(METHODS.CARD_SHOW, params);
    },
    async updateCard(params) {
      assertMatchesRule("CardUpdateParams", params);
      return peer.callHost(METHODS.CARD_UPDATE, params);
    },
    async artifactGet(params) {
      assertMatchesRule("HostArtifactGetParams", params);
      return peer.callHost(METHODS.HOST_ARTIFACT_GET, params);
    },
    async artifactPut(params) {
      assertMatchesRule("HostArtifactPutParams", params);
      return peer.callHost(METHODS.HOST_ARTIFACT_PUT, params);
    },
    async traceQuery(params = {}) {
      assertMatchesRule("HostTraceQueryParams", params);
      return peer.callHost(METHODS.HOST_TRACE_QUERY, params);
    },
    receiveChannel(params) {
      assertMatchesRule("ChannelReceiveNotification", params);
      peer.sendNotification(METHODS.CHANNEL_RECEIVE, params);
    },
  };
}

/**
 * Define and expose a Myriad Plugin Protocol v1.0 server over stdio JSON-RPC 2.0.
 */
export function definePlugin(spec) {
  if (!spec || typeof spec.name !== "string" || typeof spec.version !== "string") {
    throw new Error("definePlugin requires string 'name' and 'version'");
  }

  return {
    spec,
    async serve(io = {}) {
      const input = io.input ?? process.stdin;
      const output = io.output ?? process.stdout;
      const errStream = io.stderr ?? process.stderr;
      const exitFn = io.exit ?? ((code) => process.exit(code));

      const peer = new JsonRpcPeer(spec.name, input, output, errStream);
      const hostApi = createHostApi(peer);

      let initialized = false;
      let shuttingDown = false;
      let state = {
        host: { name: "myriad", version: "0.0.0" },
        hostCapabilities: {},
        config: {},
        dataDir: "",
        locale: "zh-CN",
      };

      const { routes, declaredCaps } = buildCapabilityDispatch(spec, () => state);

      const handleRequest = async (msg) => {
        const { id, method, params } = msg;

        if (method === METHODS.PING) {
          peer.sendResult(id, {});
          return;
        }
        if (method === METHODS.INITIALIZE) {
          try {
            assertMatchesRule("InitializeParams", params);
            const major = parseMajorVersion(params.protocol);
            if (major !== PROTOCOL_MAJOR) {
              peer.sendError(
                id,
                ERROR_CODES.UNSUPPORTED_PROTOCOL_OR_CAPABILITY,
                `unsupported protocol version: ${params.protocol}`
              );
              return;
            }
            state = {
              host: params.host,
              hostCapabilities: params.capabilities ?? {},
              config: params.config ?? {},
              dataDir: params.data_dir,
              locale: params.locale ?? "zh-CN",
            };
            if (spec.onInitialize) {
              await spec.onInitialize(state, hostApi);
            }
            peer.sendResult(id, {
              protocol: PROTOCOL_VERSION,
              plugin: { name: spec.name, version: spec.version },
              capabilities: declaredCaps,
            });
          } catch (err) {
            const code = err instanceof PluginRpcError ? err.code : ERROR_CODES.INVALID_PARAMS;
            peer.sendError(id, code, err instanceof Error ? err.message : String(err));
          }
          return;
        }
        if (method === METHODS.SHUTDOWN) {
          shuttingDown = true;
          try {
            if (spec.onShutdown) {
              await spec.onShutdown();
            }
            peer.sendResult(id, null);
          } catch (err) {
            peer.sendError(
              id,
              ERROR_CODES.INTERNAL_ERROR,
              err instanceof Error ? err.message : String(err)
            );
          }
          return;
        }
        if (shuttingDown) {
          peer.sendError(id, ERROR_CODES.SHUTTING_DOWN, "plugin is shutting down");
          return;
        }
        if (!initialized) {
          peer.sendError(id, ERROR_CODES.INVALID_REQUEST, "plugin not initialized yet");
          return;
        }

        const route = routes.get(method);
        if (!route) {
          peer.sendError(id, ERROR_CODES.METHOD_NOT_FOUND, `method not found: ${method}`);
          return;
        }

        const key = String(id);
        const abortController = new AbortController();
        peer.cancellations.set(key, abortController);
        const ctx = {
          plugin: { name: spec.name, version: spec.version },
          hostInfo: state.host,
          hostCapabilities: state.hostCapabilities,
          config: state.config,
          dataDir: state.dataDir,
          locale: state.locale,
          signal: abortController.signal,
          host: hostApi,
          log: (m) => peer.log(m),
          progress: (data) => {
            if (method === METHODS.MODEL_COMPLETE) {
              assertMatchesRule("ModelProgressData", data, ERROR_CODES.INTERNAL_ERROR);
            }
            peer.sendNotification(METHODS.PROGRESS, { id, data });
          },
        };

        try {
          if (route.paramRule) {
            assertMatchesRule(route.paramRule, params ?? {});
          }
          const result = await route.handler(params ?? {}, ctx);
          if (abortController.signal.aborted) {
            peer.sendError(id, ERROR_CODES.CANCELLED, "request cancelled");
            return;
          }
          if (route.resultRule) {
            assertMatchesRule(route.resultRule, result, ERROR_CODES.INTERNAL_ERROR);
          }
          peer.sendResult(id, result ?? {});
        } catch (err) {
          if (abortController.signal.aborted) {
            peer.sendError(id, ERROR_CODES.CANCELLED, "request cancelled");
            return;
          }
          if (err instanceof PluginRpcError) {
            peer.sendError(id, err.code, err.message, err.data);
          } else {
            peer.sendError(
              id,
              ERROR_CODES.INTERNAL_ERROR,
              err instanceof Error ? err.message : String(err)
            );
          }
        } finally {
          peer.cancellations.delete(key);
        }
      };

      const handleNotification = (msg) => {
        if (msg.method === METHODS.INITIALIZED) {
          initialized = true;
          return;
        }
        if (msg.method === METHODS.CANCEL) {
          const targetId = msg.params?.id;
          if (targetId !== undefined && targetId !== null) {
            const ac = peer.cancellations.get(String(targetId));
            if (ac) ac.abort();
          }
          return;
        }
        if (msg.method === METHODS.EXIT) {
          peer.rejectPending("plugin exiting");
          exitFn(0);
        }
      };

      const rl = readline.createInterface({ input, crlfDelay: Infinity });
      await new Promise((resolve) => {
        rl.on("line", (raw) => {
          const trimmed = raw.trim();
          if (!trimmed) return;
          if (Buffer.byteLength(raw, "utf8") > MAX_MESSAGE_BYTES) {
            peer.log(`incoming JSON-RPC line exceeds ${MAX_MESSAGE_BYTES} bytes, dropping`);
            return;
          }
          let msg;
          try {
            msg = JSON.parse(trimmed);
          } catch {
            peer.sendError(null, ERROR_CODES.PARSE_ERROR, "parse error");
            return;
          }
          if (!msg || typeof msg !== "object" || msg.jsonrpc !== "2.0") {
            return;
          }
          if (
            Object.prototype.hasOwnProperty.call(msg, "id") &&
            typeof msg.method !== "string" &&
            (Object.prototype.hasOwnProperty.call(msg, "result") ||
              Object.prototype.hasOwnProperty.call(msg, "error"))
          ) {
            peer.handleIncomingResponse(msg);
            return;
          }
          if (typeof msg.method !== "string") return;
          if (Object.prototype.hasOwnProperty.call(msg, "id")) {
            void handleRequest(msg);
          } else {
            handleNotification(msg);
          }
        });

        rl.on("close", () => {
          peer.rejectPending("stdin closed");
          resolve();
        });
      });
    },
  };
}

/**
 * Define and expose a standard MCP 2025-06-18 stdio tool server (`[provides.tools]`).
 */
export function defineMcpServer(spec) {
  if (!spec || typeof spec.name !== "string" || typeof spec.version !== "string") {
    throw new Error("defineMcpServer requires string 'name' and 'version'");
  }
  const tools = Array.isArray(spec.tools) ? spec.tools : [];
  const toolMap = new Map(tools.map((t) => [t.name, t]));

  return {
    spec,
    async serve(io = {}) {
      const input = io.input ?? process.stdin;
      const output = io.output ?? process.stdout;
      const peer = new JsonRpcPeer(spec.name, input, output, io.stderr ?? process.stderr);

      const handleRequest = async (msg) => {
        const { id, method, params } = msg;
        switch (method) {
          case "initialize": {
            const requested =
              typeof params?.protocolVersion === "string" ? params.protocolVersion : "2025-06-18";
            peer.sendResult(id, {
              protocolVersion: requested,
              capabilities: { tools: {} },
              serverInfo: { name: spec.name, version: spec.version },
            });
            return;
          }
          case "ping": {
            peer.sendResult(id, {});
            return;
          }
          case "tools/list": {
            peer.sendResult(id, {
              tools: tools.map((t) => ({
                name: t.name,
                description: t.description,
                inputSchema: t.inputSchema ?? { type: "object", properties: {} },
                ...(t.annotations ? { annotations: t.annotations } : {}),
              })),
            });
            return;
          }
          case "tools/call": {
            const name = params?.name;
            const tool = typeof name === "string" ? toolMap.get(name) : undefined;
            if (!tool) {
              peer.sendError(id, ERROR_CODES.INVALID_PARAMS, `unknown tool: ${String(name)}`);
              return;
            }
            const args =
              params?.arguments && typeof params.arguments === "object" && !Array.isArray(params.arguments)
                ? params.arguments
                : {};
            try {
              const out = await tool.handler(args);
              if (typeof out === "string") {
                peer.sendResult(id, {
                  content: [{ type: "text", text: out }],
                  isError: false,
                });
              } else if (out && Array.isArray(out.content)) {
                peer.sendResult(id, out);
              } else {
                peer.sendResult(id, {
                  content: [{ type: "text", text: JSON.stringify(out ?? null) }],
                  isError: false,
                });
              }
            } catch (err) {
              peer.sendResult(id, {
                content: [{ type: "text", text: err instanceof Error ? err.message : String(err) }],
                isError: true,
              });
            }
            return;
          }
          default:
            peer.sendError(id, ERROR_CODES.METHOD_NOT_FOUND, `method not found: ${method}`);
        }
      };

      const rl = readline.createInterface({ input, crlfDelay: Infinity });
      await new Promise((resolve) => {
        rl.on("line", (raw) => {
          const trimmed = raw.trim();
          if (!trimmed) return;
          let msg;
          try {
            msg = JSON.parse(trimmed);
          } catch {
            peer.sendError(null, ERROR_CODES.PARSE_ERROR, "parse error");
            return;
          }
          if (!msg || typeof msg !== "object" || typeof msg.method !== "string") return;
          if (Object.prototype.hasOwnProperty.call(msg, "id")) {
            void handleRequest(msg);
          }
        });
        rl.on("close", resolve);
      });
    },
  };
}
