import type { Readable, Writable } from "node:stream";
import type {
  CardShowParams,
  CardShowResult,
  CardUpdateParams,
  ChannelReceiveNotification,
  ChannelSendParams,
  ChannelSendResult,
  ChannelStatusResult,
  HookEvent,
  HookRunParams,
  HookRunResult,
  HostArtifactGetParams,
  HostArtifactGetResult,
  HostArtifactPutParams,
  HostArtifactPutResult,
  HostCapabilities,
  HostConfigGetParams,
  HostConfigGetResult,
  HostInfo,
  HostNotifyParams,
  HostTraceQueryParams,
  HostTraceQueryResult,
  MemoryDeleteParams,
  MemoryPutParams,
  MemoryQueryParams,
  MemoryQueryResult,
  ModelCompleteParams,
  ModelCompleteResult,
  ModelListResult,
  ModelProgressData,
  ObserverJudgeParams,
  ObserverJudgeResult,
  PluginInfo,
} from "./generated.js";
import { PluginRpcError } from "./validate.js";

export * from "./generated.js";
export * from "./validate.js";

export interface HostClient {
  notify(params: HostNotifyParams): Promise<Record<string, unknown>>;
  getConfig(params?: HostConfigGetParams): Promise<HostConfigGetResult>;
  showCard(params: CardShowParams): Promise<CardShowResult>;
  updateCard(params: CardUpdateParams): Promise<Record<string, unknown>>;
  artifactGet(params: HostArtifactGetParams): Promise<HostArtifactGetResult>;
  artifactPut(params: HostArtifactPutParams): Promise<HostArtifactPutResult>;
  traceQuery(params?: HostTraceQueryParams): Promise<HostTraceQueryResult>;
  receiveChannel(params: ChannelReceiveNotification): void;
}

export interface PluginContext {
  readonly plugin: PluginInfo;
  readonly hostInfo: HostInfo;
  readonly hostCapabilities: HostCapabilities;
  readonly config: Record<string, unknown>;
  readonly dataDir: string;
  readonly locale: string;
  readonly signal: AbortSignal;
  readonly host: HostClient;
  log(message: string): void;
  progress(data: ModelProgressData | unknown): void;
}

export interface PluginDefinition {
  name: string;
  version: string;
  hook?: {
    events: HookEvent[];
    run(params: HookRunParams, ctx: PluginContext): Promise<HookRunResult> | HookRunResult;
  };
  observer?: {
    judge(params: ObserverJudgeParams, ctx: PluginContext): Promise<ObserverJudgeResult> | ObserverJudgeResult;
  };
  channel?: {
    send(params: ChannelSendParams, ctx: PluginContext): Promise<ChannelSendResult> | ChannelSendResult;
    status(params: Record<string, unknown>, ctx: PluginContext): Promise<ChannelStatusResult> | ChannelStatusResult;
  };
  model?: {
    list(params: Record<string, unknown>, ctx: PluginContext): Promise<ModelListResult> | ModelListResult;
    complete(params: ModelCompleteParams, ctx: PluginContext): Promise<ModelCompleteResult> | ModelCompleteResult;
  };
  memory?: {
    put(params: MemoryPutParams, ctx: PluginContext): Promise<Record<string, unknown> | void> | Record<string, unknown> | void;
    query(params: MemoryQueryParams, ctx: PluginContext): Promise<MemoryQueryResult> | MemoryQueryResult;
    delete(params: MemoryDeleteParams, ctx: PluginContext): Promise<Record<string, unknown> | void> | Record<string, unknown> | void;
  };
  onInitialize?(state: {
    host: HostInfo;
    hostCapabilities: HostCapabilities;
    config: Record<string, unknown>;
    dataDir: string;
    locale: string;
  }, host: HostClient): Promise<void> | void;
  onShutdown?(): Promise<void> | void;
}

export interface ServeIo {
  input?: Readable;
  output?: Writable;
  stderr?: Writable;
  exit?: (code: number) => void;
}

export interface PluginServer {
  readonly spec: PluginDefinition;
  serve(io?: ServeIo): Promise<void>;
}

export declare function definePlugin(spec: PluginDefinition): PluginServer;

export interface McpToolAnnotations {
  readOnlyHint?: boolean;
  destructiveHint?: boolean;
  idempotentHint?: boolean;
  openWorldHint?: boolean;
}

export interface McpToolContent {
  type: "text";
  text: string;
}

export interface McpCallToolResult {
  content: McpToolContent[];
  isError?: boolean;
}

export interface McpToolDefinition {
  name: string;
  description: string;
  inputSchema: Record<string, unknown>;
  annotations?: McpToolAnnotations;
  handler(args: Record<string, unknown>): Promise<string | McpCallToolResult | unknown> | string | McpCallToolResult | unknown;
}

export interface McpServerDefinition {
  name: string;
  version: string;
  tools: McpToolDefinition[];
}

export interface McpServerHandle {
  readonly spec: McpServerDefinition;
  serve(io?: ServeIo): Promise<void>;
}

export declare function defineMcpServer(spec: McpServerDefinition): McpServerHandle;
export { PluginRpcError };
