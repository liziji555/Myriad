// DO NOT EDIT — generated from protocol/plugin/v1/*.schema.json by sdk/codegen/generate.mjs.

export declare const PROTOCOL_VERSION: "1.0";
export declare const PROTOCOL_MAJOR: 1;
export declare const PROTOCOL_MINOR: 0;
export declare const MAX_MESSAGE_BYTES: 4194304;
export declare const ARTIFACT_HANDLE_THRESHOLD_BYTES: 262144;
export declare const HANDSHAKE_TIMEOUT_SECS: 10;
export declare const HEARTBEAT_INTERVAL_SECS: 30;
export declare const HEARTBEAT_TIMEOUT_SECS: 5;
export declare const HEARTBEAT_MAX_MISSES: 3;
export declare const DEFAULT_HOOK_PRIORITY: 100;
export declare const DEFAULT_HOOK_TIMEOUT_SECS: 15;
export declare const MAX_HOOK_TIMEOUT_SECS: 120;
export declare const PLUGIN_NAME_PATTERN: "^[a-z][a-z0-9-]{1,40}$";

export declare const METHODS: Readonly<{
  readonly INITIALIZE: "initialize";
  readonly INITIALIZED: "initialized";
  readonly SHUTDOWN: "shutdown";
  readonly EXIT: "exit";
  readonly PING: "ping";
  readonly CANCEL: "$/cancel";
  readonly PROGRESS: "$/progress";
  readonly HOOK_RUN: "hook/run";
  readonly OBSERVER_JUDGE: "observer/judge";
  readonly CHANNEL_SEND: "channel/send";
  readonly CHANNEL_RECEIVE: "channel/receive";
  readonly CHANNEL_STATUS: "channel/status";
  readonly MODEL_LIST: "model/list";
  readonly MODEL_COMPLETE: "model/complete";
  readonly MEMORY_PUT: "memory/put";
  readonly MEMORY_QUERY: "memory/query";
  readonly MEMORY_DELETE: "memory/delete";
  readonly CARD_SHOW: "card/show";
  readonly CARD_UPDATE: "card/update";
  readonly HOST_NOTIFY: "host/notify";
  readonly HOST_ARTIFACT_GET: "host/artifact/get";
  readonly HOST_ARTIFACT_PUT: "host/artifact/put";
  readonly HOST_TRACE_QUERY: "host/trace/query";
  readonly HOST_CONFIG_GET: "host/config/get";
}>;

export declare const ERROR_CODES: Readonly<{
  readonly BUDGET_EXCEEDED: -32005;
  readonly CANCELLED: -32800;
  readonly DEPENDENCY_UNAVAILABLE: -32006;
  readonly INTERNAL_ERROR: -32603;
  readonly INVALID_PARAMS: -32602;
  readonly INVALID_REQUEST: -32600;
  readonly MESSAGE_TOO_LARGE: -32004;
  readonly METHOD_NOT_FOUND: -32601;
  readonly PARSE_ERROR: -32700;
  readonly PERMISSION_DENIED: -32001;
  readonly SHUTTING_DOWN: -32010;
  readonly TIMEOUT: -32002;
  readonly UNSUPPORTED_PROTOCOL_OR_CAPABILITY: -32003;
}>;

/** 产物句柄（02 第 7.3 节）：大于 256 KiB 的内容通过句柄引用，接收方用 `host/artifact/get` 分段读取。 */
export interface ArtifactHandle {
  artifact: string;
  mime?: string | null;
  size?: number | null;
}

/** 产物读取权限声明：没有时只能读自己存进去的产物。 */
export interface ArtifactPermission {
  read?: boolean;
}

/** `$/cancel` 通知参数（02 第 3.2 节）。 */
export interface CancelNotification {
  id: JsonRpcId;
}

/** 宿主允许的固定界面卡片类型（02 第 3.1、4.6 节）。 */
export declare const CARD_KINDS: readonly ["markdown", "table", "kv", "progress", "image"];
export type CardKind = (typeof CARD_KINDS)[number] | (string & {});

/** `← card/show` 请求参数（02 第 4.6 节）。 */
export interface CardShowParams {
  data: unknown;
  kind: CardKind;
  room?: string | null;
  title: string;
}

/** `← card/show` 响应结果。 */
export interface CardShowResult {
  card: string;
}

/** `← card/update` 请求参数（02 第 4.6 节）。 */
export interface CardUpdateParams {
  card: string;
  data: unknown;
}

/** 渠道连接状态（02 第 4.3 节）。 */
export declare const CHANNEL_CONNECTION_STATES: readonly ["connected", "reconnecting", "failed"];
export type ChannelConnectionState = (typeof CHANNEL_CONNECTION_STATES)[number] | (string & {});

/** `← channel/receive` 通知参数（02 第 4.3 节）。 */
export interface ChannelReceiveNotification {
  attachments?: ArtifactHandle[];
  conversation: string;
  sender: ChannelSender;
  text: string;
}

/** `→ channel/send` 请求参数（02 第 4.3 节）。 */
export interface ChannelSendParams {
  cards?: CardShowParams[];
  conversation: string;
  text: string;
}

/** `→ channel/send` 响应结果。 */
export interface ChannelSendResult {
  message_id: string;
}

/** 渠道消息发送者信息。 */
export interface ChannelSender {
  id: string;
  name: string;
}

/** `→ channel/status` 响应结果（02 第 4.3 节）。 */
export interface ChannelStatusResult {
  detail?: string | null;
  state: ChannelConnectionState;
}

/** `[config.<key>]` 在插件页渲染的单个配置项定义。 */
export interface ConfigFieldSpec {
  default?: unknown;
  description?: string | null;
  label?: string | null;
  required?: boolean;
  type: ConfigFieldType;
}

/** `[config.<key>]` 配置项字段类型（02 第 6 节）。 */
export declare const CONFIG_FIELD_TYPES: readonly ["string", "integer", "number", "boolean", "array", "object"];
export type ConfigFieldType = (typeof CONFIG_FIELD_TYPES)[number] | (string & {});

/** 宿主空能力占位对象（如 `"host/notify": {}`）。 */
export type EmptyCapability = Record<string, unknown>;

/** `→ initialized` / `→ shutdown` / `→ exit` / `ping` 的空参数/结果对象。 */
export type EmptyParams = Record<string, unknown>;

/** `[provides.harness]` 外部 Agent CLI（ACP）声明（command 与 url 互斥，必须且只能声明其一）。 */
export interface HarnessEndpoint {
  command?: string[];
  protocol?: string | null;
  token_env?: string | null;
  url?: string;
}

/** 钩子裁决（02 第 4.1 节）。 */
export declare const HOOK_DECISIONS: readonly ["allow", "block", "annotate"];
export type HookDecision = (typeof HOOK_DECISIONS)[number] | (string & {});

/** `[provides.hooks]` 钩子能力声明（command 与 url 互斥，必须且只能声明其一）。 */
export interface HookEndpoint {
  command?: string[];
  events?: HookEvent[];
  priority?: number | null;
  token_env?: string | null;
  url?: string;
}

/** 钩子触发事件类型（02 第 4.1 节）。 */
export declare const HOOK_EVENTS: readonly ["pre_tool_use", "post_tool_use", "turn_end", "node_end", "task_end", "plan_updated"];
export type HookEvent = (typeof HOOK_EVENTS)[number] | (string & {});

/** `→ hook/run` 请求参数（02 第 4.1 节）。 */
export interface HookRunParams {
  bot?: string | null;
  event: HookEvent;
  input?: unknown;
  node?: string | null;
  output?: unknown;
  room?: string | null;
  task?: string | null;
  tool?: string | null;
}

/** `→ hook/run` 响应结果（02 第 4.1 节）：decision 为 block 时 message 必填且非空。 */
export interface HookRunResult {
  decision: HookDecision;
  message?: string | null;
}

/** 宿主声明的产物能力：`read` 为真时能读任意产物，否则只能读自己存进去的。 */
export interface HostArtifactCapability {
  read?: boolean;
  [key: string]: unknown;
}

/** `← host/artifact/get` 请求参数（按字节偏移分段读取产物）。 */
export interface HostArtifactGetParams {
  artifact: string;
  limit?: number | null;
  offset?: number;
}

/** `← host/artifact/get` 响应结果。 */
export interface HostArtifactGetResult {
  content: string;
  encoding: string;
  eof: boolean;
  mime?: string | null;
  total_size: number;
}

/** `← host/artifact/put` 请求参数。 */
export interface HostArtifactPutParams {
  content: string;
  encoding?: string | null;
  mime?: string | null;
}

/** `← host/artifact/put` 响应结果（返回产物句柄）。 */
export interface HostArtifactPutResult {
  artifact: string;
  mime?: string | null;
  size: number;
}

/** 宿主在 `initialize` 里向插件声明的能力集（未知能力字段按 §8.1 规则保留忽略，不报错）。 */
export interface HostCapabilities {
  card?: HostCardCapability | null;
  "host/artifact"?: HostArtifactCapability | null;
  "host/notify"?: EmptyCapability | null;
  "host/trace"?: HostTraceCapability | null;
  [key: string]: unknown;
}

/** 宿主声明的界面卡片能力与支持的卡片种类。 */
export interface HostCardCapability {
  kinds?: CardKind[];
  [key: string]: unknown;
}

/** `← host/config/get` 请求参数。 */
export interface HostConfigGetParams {
  key?: string | null;
}

/** `← host/config/get` 响应结果。 */
export interface HostConfigGetResult {
  config: Record<string, unknown>;
}

/** 宿主基本信息。 */
export interface HostInfo {
  name: string;
  version: string;
}

/** 宿主通知级别（02 第 4.7 节）。 */
export declare const HOST_NOTIFY_LEVELS: readonly ["info", "warn", "error"];
export type HostNotifyLevel = (typeof HOST_NOTIFY_LEVELS)[number] | (string & {});

/** `← host/notify` 请求参数（02 第 4.7 节）。 */
export interface HostNotifyParams {
  level?: HostNotifyLevel;
  message: string;
  room?: string | null;
}

/** 宿主声明的轨迹读取能力。 */
export interface HostTraceCapability {
  read?: boolean;
  [key: string]: unknown;
}

/** `← host/trace/query` 请求参数（需要 `trace.read` 权限）。 */
export interface HostTraceQueryParams {
  failure_code?: string | null;
  limit?: number | null;
  node?: string | null;
  since_ms?: number | null;
  task?: string | null;
}

/** `← host/trace/query` 响应结果。 */
export interface HostTraceQueryResult {
  items: unknown[];
}

/** `→ initialize` 请求参数（02 第 3.1 节）。 */
export interface InitializeParams {
  capabilities?: HostCapabilities;
  config?: Record<string, unknown>;
  data_dir: string;
  host: HostInfo;
  locale?: string | null;
  protocol: string;
}

/** `→ initialize` 响应结果（02 第 3.1 节）。 */
export interface InitializeResult {
  capabilities?: PluginCapabilities;
  plugin: PluginInfo;
  protocol: string;
}

/** JSON-RPC 2.0 错误对象。 */
export interface JsonRpcError {
  code: number;
  data?: PluginErrorData | null;
  message: string;
}

/** JSON-RPC 2.0 错误响应（id 键必填且未知请求时可为 null，error 必填，不得含 result）。 */
export interface JsonRpcErrorResponse {
  error: JsonRpcError;
  id: JsonRpcId | null;
  jsonrpc: "2.0";
}

/** JSON-RPC 请求编号：整数或字符串。 */
export type JsonRpcId = number | string;

/** JSON-RPC 2.0 通知消息（无 id，无需响应；显式拒绝 id 字段但允许其他扩展字段）。 */
export interface JsonRpcNotification {
  jsonrpc: "2.0";
  method: string;
  params?: unknown;
}

/** JSON-RPC 2.0 请求消息（带 id，需要响应）。 */
export interface JsonRpcRequest {
  id: JsonRpcId;
  jsonrpc: "2.0";
  method: string;
  params?: unknown;
}

/** JSON-RPC 2.0 响应消息：互斥的成功响应（含 result，可为 null）或错误响应（含 error）。 */
export type JsonRpcResponse = JsonRpcSuccessResponse | JsonRpcErrorResponse;

/** JSON-RPC 2.0 成功响应（result 必填且可为 null，如 shutdown 回复；不得含 error）。 */
export interface JsonRpcSuccessResponse {
  id: JsonRpcId;
  jsonrpc: "2.0";
  result: unknown;
}

/** `plugins.lock` 里的单个已安装插件锁定记录。 */
export interface LockedPlugin {
  config?: Record<string, unknown>;
  enabled?: boolean;
  name: string;
  sha256: string;
  source: string;
  version: string;
}

/** `→ memory/delete` 请求参数。 */
export interface MemoryDeleteParams {
  id: string;
}

/** 记忆检索命中的单条结果。 */
export interface MemoryItem {
  id: string;
  meta?: Record<string, unknown>;
  score: number;
  text: string;
}

/** 记忆条目分类（02 第 4.5 节）。 */
export declare const MEMORY_KINDS: readonly ["strategy", "knowledge", "episode"];
export type MemoryKind = (typeof MEMORY_KINDS)[number] | (string & {});

/** `→ memory/put` 请求参数。 */
export interface MemoryPutParams {
  id: string;
  kind: MemoryKind;
  meta?: Record<string, unknown>;
  text: string;
}

/** `→ memory/query` 请求参数。 */
export interface MemoryQueryParams {
  filter?: Record<string, unknown>;
  k: number;
  kind?: MemoryKind | null;
  text: string;
}

/** `→ memory/query` 响应结果。 */
export interface MemoryQueryResult {
  items: MemoryItem[];
}

/** `→ model/complete` 请求参数（02 第 4.4 节）。 */
export interface ModelCompleteParams {
  max_tokens?: number | null;
  messages: ModelMessage[];
  model: string;
  session_id?: string | null;
  thinking?: boolean | null;
  tools?: ModelToolDef[];
}

/** `→ model/complete` 最终响应结果（02 第 4.4 节）。 */
export interface ModelCompleteResult {
  reasoning?: string | null;
  stop: ModelStopReason;
  text?: string;
  tool_calls?: ModelToolCall[];
  usage: ModelUsage;
}

/** `$/progress` 中模型流式片段 `delta` 内容（02 第 4.4 节）。 */
export interface ModelDelta {
  reasoning?: string | null;
  text?: string | null;
  tool_call?: ModelToolCallDelta | null;
}

/** 模型能力描述（`→ model/list` 返回条目）。 */
export interface ModelDescriptor {
  context: number;
  id: string;
  tools?: boolean;
  vision?: boolean;
}

/** `→ model/list` 响应结果（02 第 4.4 节）。 */
export interface ModelListResult {
  models: ModelDescriptor[];
}

/** 与 `sa-llm::ChatMessage` 对齐的对话消息格式。 */
export interface ModelMessage {
  content: string;
  reasoning?: string | null;
  role: ModelRole;
  tool_call_id?: string | null;
  tool_calls?: ModelToolCall[];
}

/** 模型流式 `$/progress.data` 载荷。 */
export interface ModelProgressData {
  delta: ModelDelta;
}

/** 与 sa-llm::Role 对齐的对话角色（02 第 4.4 节）。 */
export declare const MODEL_ROLES: readonly ["system", "user", "assistant", "tool"];
export type ModelRole = (typeof MODEL_ROLES)[number] | (string & {});

/** 模型生成结束原因（02 第 4.4 节）。 */
export declare const MODEL_STOP_REASONS: readonly ["end_turn", "tool_use", "max_tokens"];
export type ModelStopReason = (typeof MODEL_STOP_REASONS)[number] | (string & {});

/** 与 `sa-llm::ToolCall` 对齐的工具调用记录。 */
export interface ModelToolCall {
  arguments: string;
  id: string;
  name: string;
}

/** 流式工具调用增量。 */
export interface ModelToolCallDelta {
  arguments_delta?: string | null;
  id: string;
  name?: string | null;
}

/** 与 `sa-llm::ToolSpec` 对齐的工具定义。 */
export interface ModelToolDef {
  description: string;
  name: string;
  parameters: unknown;
}

/** Token 用量统计（02 第 4.4 节）。 */
export interface ModelUsage {
  cache_write?: number;
  cached_input?: number;
  input: number;
  output: number;
}

/** 网络访问权限：`false`（禁用）、`true`（不限）或允许访问的域名列表。 */
export type NetworkPermission = boolean | string[];

/** 核心传递给观察器插件的客观检查结论（若 `verdict == failure`，插件不可推翻为 `success`）。 */
export interface ObjectiveSummary {
  exit_code?: number | null;
  tests?: ObjectiveTests | null;
  verdict: ObserverVerdict;
}

/** 客观测试统计。 */
export interface ObjectiveTests {
  failed: number;
  passed: number;
}

/** `→ observer/judge` 请求参数（02 第 4.2 节）。 */
export interface ObserverJudgeParams {
  check?: string | null;
  diff?: ArtifactHandle | null;
  goal: string;
  node: string;
  objective: ObjectiveSummary;
  trace?: ArtifactHandle | null;
}

/** `→ observer/judge` 响应结果（02 第 4.2 节）。 */
export interface ObserverJudgeResult {
  notes?: string | null;
  score?: number | null;
  signatures?: ObserverSignature[];
  verdict: ObserverVerdict;
}

/** 观察器返回的失败签名条目。 */
export interface ObserverSignature {
  code: string;
  detail: string;
}

/** 观察器结论（02 第 4.2 节）。 */
export declare const OBSERVER_VERDICTS: readonly ["success", "failure", "partial"];
export type ObserverVerdict = (typeof OBSERVER_VERDICTS)[number] | (string & {});

/** 插件在 `initialize` 里向宿主声明的能力集（核心不认识的能力按 §8.1 忽略，不报错）。 */
export interface PluginCapabilities {
  channel?: EmptyCapability | null;
  hook?: PluginHookCapability | null;
  memory?: EmptyCapability | null;
  model?: EmptyCapability | null;
  observer?: EmptyCapability | null;
  [key: string]: unknown;
}

/** JSON-RPC 2.0 错误附加数据（02 第 5 节：可带 `retry_after_ms` 供核心退避）。 */
export interface PluginErrorData {
  retry_after_ms?: number | null;
  [key: string]: unknown;
}

/** 插件在 `initialize` 里声明的钩子能力与订阅事件列表。 */
export interface PluginHookCapability {
  events?: HookEvent[];
  [key: string]: unknown;
}

/** 插件基本信息。 */
export interface PluginInfo {
  name: string;
  version: string;
}

/** `[limits]` 插件资源限制。 */
export interface PluginLimits {
  max_processes?: number | null;
  memory_mb?: number | null;
  timeout_secs?: number | null;
}

/** 完整的 `myriad-plugin.toml` 插件清单（02 第 6 节）。 */
export interface PluginManifest {
  config?: Record<string, ConfigFieldSpec>;
  limits?: PluginLimits;
  permissions?: PluginPermissions;
  plugin: PluginMeta;
  provides?: PluginProvides;
  requires: PluginRequires;
}

/** `[plugin]` 基础元信息。 */
export interface PluginMeta {
  authors?: string[];
  description?: string | null;
  homepage?: string | null;
  license?: string | null;
  name: string;
  origin?: PluginOrigin;
  version: string;
}

/** 插件来源标记（02 第 6 节）。 */
export declare const PLUGIN_ORIGINS: readonly ["human", "evolved"];
export type PluginOrigin = (typeof PLUGIN_ORIGINS)[number] | (string & {});

/** `[permissions]` 插件权限声明（02 第 6 节）。 */
export interface PluginPermissions {
  artifact?: ArtifactPermission;
  exec?: boolean;
  network?: NetworkPermission;
  read?: string[];
  secrets?: string[];
  trace?: TracePermission;
  write?: string[];
}

/** `[provides]` 插件提供的全部能力声明（未识别的未来能力键按 §8.1 保留忽略）。 */
export interface PluginProvides {
  channel?: ServiceEndpoint | null;
  harness?: HarnessEndpoint | null;
  hooks?: HookEndpoint | null;
  memory?: ServiceEndpoint | null;
  model?: ServiceEndpoint | null;
  observer?: ServiceEndpoint | null;
  prompts?: string | null;
  skills?: string | null;
  strategies?: string | null;
  tools?: ServiceEndpoint | null;
  [key: string]: unknown;
}

/** `[requires]` 协议与依赖声明。 */
export interface PluginRequires {
  myriad?: string | null;
  protocol: string;
  services?: string[];
}

/** 完整的 `plugins.lock` 文件结构（作为配置版本的一项随版本回滚）。 */
export interface PluginsLock {
  plugin?: LockedPlugin[];
}

/** `$/progress` 通知参数（02 第 3.2 节）：流式结果与进度上报均走此通知。 */
export interface ProgressNotification {
  data: unknown;
  id: JsonRpcId;
}

/** 进程型或 HTTP 型能力入口声明（command 与 url 互斥，必须且只能声明其一）。 */
export interface ServiceEndpoint {
  command?: string[];
  token_env?: string | null;
  url?: string;
}

/** 轨迹读取权限声明。 */
export interface TracePermission {
  read?: boolean;
}

export interface PropertyRule {
  readonly type: string;
  readonly nullable: boolean;
  readonly minimum?: number;
  readonly maximum?: number;
}
export interface ObjectRule {
  readonly required: readonly string[];
  readonly properties: Readonly<Record<string, PropertyRule>>;
}
export declare const VALIDATION_RULES: Readonly<Record<string, ObjectRule>>;
