//! `P2-4 钩子归位`：将老配置 `[[hooks]]` 作为内置只提供 `hook` 能力的兼容插件接入 `PluginHost`，
//! 并通过 `PluginHookBackend` 实现 `sa_tools::HookBackend`，让 `sa-kernel` 统一经 `PluginHost` 执行
//! 标准 v1.0 钩子插件与历史 `[[hooks]]` 规则（框架总纲 §5.10，02 第 4.1 节）。

use crate::host::PluginHost;
use async_trait::async_trait;
use sa_protocol::plugin::{HookDecision, HookEvent, HookRunParams, HookRunResult};
use sa_tools::{HookBackend, HookInvocationContext, HookOutcome, HookRule, HookRunner};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// 老配置 `config.toml [[hooks]]` 在插件宿主中的内置兼容插件名。
pub const LEGACY_HOOKS_PLUGIN_NAME: &str = "legacy-config-hooks";
/// 内置兼容插件版本号。
pub const LEGACY_HOOKS_VERSION: &str = "1.0.0";

/// 将老配置 `sa_tools::HookRule` 列表映射为协议 v1.0 订阅的 `HookEvent` 集合。
pub(crate) fn legacy_rules_to_protocol_events(rules: &[HookRule]) -> Vec<HookEvent> {
    let mut events = Vec::new();
    for rule in rules {
        if rule.command.trim().is_empty() {
            continue;
        }
        let mapped = match rule.event {
            sa_tools::HookEvent::PreToolUse => HookEvent::PreToolUse,
            sa_tools::HookEvent::PostToolUse => HookEvent::PostToolUse,
            sa_tools::HookEvent::Stop => HookEvent::TurnEnd,
        };
        if !events.contains(&mapped) {
            events.push(mapped);
        }
    }
    events
}

/// 在 `PluginHost::run_hooks_with_workdir` 中执行兼容内置插件 `legacy-config-hooks`。
pub(crate) async fn execute_legacy_hook(
    runner: &HookRunner,
    params: &HookRunParams,
    workdir: Option<&Path>,
    cancel: &CancellationToken,
) -> HookRunResult {
    let effective = match workdir {
        Some(wd) => runner.with_workdir(wd.to_path_buf()),
        None => runner.clone(),
    };
    match params.event {
        HookEvent::PreToolUse => {
            let tool = params.tool.as_deref().unwrap_or("");
            let input = params.input.as_ref().cloned().unwrap_or_else(|| json!({}));
            match effective.run_pre_tool(tool, &input, cancel).await {
                HookOutcome::Block(reason) => HookRunResult {
                    decision: HookDecision::Block,
                    message: Some(reason),
                },
                HookOutcome::Allow {
                    feedback: Some(note),
                } if !note.trim().is_empty() => HookRunResult {
                    decision: HookDecision::Annotate,
                    message: Some(note),
                },
                HookOutcome::Allow { .. } => HookRunResult {
                    decision: HookDecision::Allow,
                    message: None,
                },
            }
        }
        HookEvent::PostToolUse => {
            let tool = params.tool.as_deref().unwrap_or("");
            let input = params.input.as_ref().cloned().unwrap_or_else(|| json!({}));
            let (ok, output_str) = match params.output.as_ref() {
                Some(Value::Object(map)) => (
                    map.get("ok").and_then(Value::as_bool).unwrap_or(true),
                    map.get("output")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                ),
                Some(Value::String(s)) => (true, s.clone()),
                Some(other) => (true, other.to_string()),
                None => (true, String::new()),
            };
            match effective
                .run_post_tool(tool, &input, ok, &output_str, cancel)
                .await
            {
                Some(note) if !note.trim().is_empty() => HookRunResult {
                    decision: HookDecision::Annotate,
                    message: Some(note),
                },
                _ => HookRunResult {
                    decision: HookDecision::Allow,
                    message: None,
                },
            }
        }
        HookEvent::TurnEnd => {
            let reply_text = match params.output.as_ref() {
                Some(Value::Object(map)) => map
                    .get("reply")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                Some(Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
                None => String::new(),
            };
            match effective.run_stop(&reply_text, cancel).await {
                HookOutcome::Block(reason) => HookRunResult {
                    decision: HookDecision::Block,
                    message: Some(reason),
                },
                HookOutcome::Allow {
                    feedback: Some(note),
                } if !note.trim().is_empty() => HookRunResult {
                    decision: HookDecision::Annotate,
                    message: Some(note),
                },
                HookOutcome::Allow { .. } => HookRunResult {
                    decision: HookDecision::Allow,
                    message: None,
                },
            }
        }
        _ => HookRunResult {
            decision: HookDecision::Allow,
            message: None,
        },
    }
}

/// 将 `PluginHost` 适配为 Layer 3 `sa_tools::HookBackend`，供 `sa-kernel` 在工具调用前后与回复结束时统一回调。
#[derive(Clone)]
pub struct PluginHookBackend {
    host: Arc<PluginHost>,
}

impl PluginHookBackend {
    pub fn new(host: Arc<PluginHost>) -> Self {
        Self { host }
    }
}

#[async_trait]
impl HookBackend for PluginHookBackend {
    async fn run_pre_tool(
        &self,
        tool: &str,
        input: &Value,
        workdir: &Path,
        ctx: &HookInvocationContext,
        cancel: &CancellationToken,
    ) -> HookOutcome {
        let params = HookRunParams {
            event: HookEvent::PreToolUse,
            room: ctx.room.clone(),
            bot: ctx.bot.clone(),
            task: ctx.task.clone(),
            node: ctx.node.clone(),
            tool: Some(tool.to_string()),
            input: Some(input.clone()),
            output: None,
        };
        match self
            .host
            .run_hooks_with_workdir(params, Some(workdir), cancel.clone())
            .await
        {
            Ok(res) => match res.decision {
                HookDecision::Block => HookOutcome::Block(
                    res.message
                        .filter(|m| !m.trim().is_empty())
                        .unwrap_or_else(|| "PreToolUse 钩子拦截了本次操作。".into()),
                ),
                HookDecision::Annotate | HookDecision::Allow | HookDecision::Other => {
                    HookOutcome::Allow {
                        feedback: res.message.filter(|m| !m.trim().is_empty()),
                    }
                }
            },
            Err(err) => {
                tracing::warn!("PreToolUse 钩子执行异常，按放行处理：{err}");
                HookOutcome::Allow { feedback: None }
            }
        }
    }

    async fn run_post_tool(
        &self,
        tool: &str,
        input: &Value,
        ok: bool,
        output: &str,
        workdir: &Path,
        ctx: &HookInvocationContext,
        cancel: &CancellationToken,
    ) -> Option<String> {
        let snippet: String = output.chars().take(4_000).collect();
        let params = HookRunParams {
            event: HookEvent::PostToolUse,
            room: ctx.room.clone(),
            bot: ctx.bot.clone(),
            task: ctx.task.clone(),
            node: ctx.node.clone(),
            tool: Some(tool.to_string()),
            input: Some(input.clone()),
            output: Some(json!({
                "ok": ok,
                "output": snippet,
            })),
        };
        match self
            .host
            .run_hooks_with_workdir(params, Some(workdir), cancel.clone())
            .await
        {
            Ok(res) => res.message.filter(|m| !m.trim().is_empty()),
            Err(err) => {
                tracing::warn!("PostToolUse 钩子执行异常，已忽略：{err}");
                None
            }
        }
    }

    async fn run_stop(
        &self,
        reply_text: &str,
        workdir: &Path,
        ctx: &HookInvocationContext,
        cancel: &CancellationToken,
    ) -> HookOutcome {
        let snippet: String = reply_text.chars().take(4_000).collect();
        let params = HookRunParams {
            event: HookEvent::TurnEnd,
            room: ctx.room.clone(),
            bot: ctx.bot.clone(),
            task: ctx.task.clone(),
            node: ctx.node.clone(),
            tool: None,
            input: None,
            output: Some(json!({ "reply": snippet })),
        };
        match self
            .host
            .run_hooks_with_workdir(params, Some(workdir), cancel.clone())
            .await
        {
            Ok(res) => match res.decision {
                HookDecision::Block => HookOutcome::Block(
                    res.message
                        .filter(|m| !m.trim().is_empty())
                        .unwrap_or_else(|| "TurnEnd 钩子要求修正回复。".into()),
                ),
                HookDecision::Annotate | HookDecision::Allow | HookDecision::Other => {
                    HookOutcome::Allow {
                        feedback: res.message.filter(|m| !m.trim().is_empty()),
                    }
                }
            },
            Err(err) => {
                tracing::warn!("TurnEnd 钩子执行异常，按放行处理：{err}");
                HookOutcome::Allow { feedback: None }
            }
        }
    }
}
