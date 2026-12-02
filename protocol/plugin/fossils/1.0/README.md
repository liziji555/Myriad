# Myriad Plugin Protocol v1.0 — Frozen Fossil Plugin

本目录是 **Myriad 插件协议 v1.0** 的冻结化石插件（对应 [docs/框架/02-插件协议.md](../../../../docs/框架/02-插件协议.md) 第 1.5、8.2、8.3 节）。

## 铁律

- **写好后永不修改**：后续协议次版本或核心重构若导致本化石插件测试失败，必须修复核心或转换层，**禁止修改本目录内任何文件**。
- **零 SDK / 零外部依赖**：全部使用原生 Node.js ESM（`node:readline` / `node:fs` / `node:path` / `node:process`）手写 JSON-RPC 2.0 与标准 MCP 2025-06-18 传输，与宿主 Rust 代码及未来 SDK 彻底解耦。

## 覆盖能力

| 能力 | 入口 | 说明 |
|---|---|---|
| `tools` (MCP) | `mcp.mjs` | 标准 MCP 2025-06-18 stdio 服务（`fossil_echo`、`fossil_add`） |
| `hooks` | `plugin.mjs` | 全部 6 类事件、`allow`/`annotate`/`block`、宿主回调（`card/show`/`card/update`/`host/notify`/`host/config/get`）与故障注入 |
| `observer` | `plugin.mjs` | `observer/judge` 评审及「不得推翻客观失败」边界用例 |
| `channel` | `plugin.mjs` | `channel/send`、`channel/status` 与故障注入 |
| `model` | `plugin.mjs` | `model/list`、`model/complete`（含 `$/progress` 流式输出） |
| `memory` | `plugin.mjs` | `memory/put`、`memory/query`、`memory/delete`（持久化至 `data_dir`） |
| `skills` / `prompts` / `strategies` | `skills/`、`prompts/`、`strategies.toml` | 纯数据资产发现与热卸载撤销 |
