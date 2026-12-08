//! 把反射规则接到 Bot 的一轮上：工具执行前后、回复写完时听事件，拦截走工具执行前的钩子。
//! 规则库读写出错时只记日志、照常放行，不让规则拖垮这一轮。

use crate::room::db;
use async_trait::async_trait;
use sa_engine::{Engine, ReflexScope};
type SharedEngine = Arc<Engine>;
use sa_kernel::UserInput;
use sa_protocol::ReflexEvent;
use sa_tools::{HookBackend, HookInvocationContext, HookOutcome, HookRunner};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

/// 这一轮的钩子：先过反射规则，再交给插件的钩子（有的话）。
pub(crate) fn hooks(
    engine: SharedEngine,
    scope: ReflexScope,
    plugins: Option<HookRunner>,
    workdir: PathBuf,
    context: HookInvocationContext,
) -> Arc<HookRunner> {
    let backend = ReflexHooks {
        engine,
        scope,
        plugins,
        early: Mutex::new(vec![]),
    };
    Arc::new(HookRunner::from_backend(Arc::new(backend), workdir).with_context(context))
}

/// 取这一轮新来的输入时：先听一遍人说的话，再把攒着的提醒和刚触发的提醒附在后面。
pub(crate) async fn remind(
    engine: &SharedEngine,
    scope: &ReflexScope,
    inputs: &mut Vec<UserInput>,
) {
    let (engine, scope) = (engine.clone(), scope.clone());
    let texts: Vec<String> = inputs
        .iter()
        .map(|i| spoken(&i.content).to_string())
        .collect();
    let notes = db(move || {
        let mut notes = engine.reflex_take_pending(&scope)?;
        for text in &texts {
            notes.extend(engine.reflex_sense(&scope, ReflexEvent::UserMessage, None, text)?);
        }
        Ok(notes)
    })
    .await
    .unwrap_or_else(|error| {
        tracing::warn!("反射规则出错，这次不提醒：{error}");
        vec![]
    });
    if !notes.is_empty() {
        inputs.push(UserInput {
            content: format!("[Myriad 规则提醒]\n{}", notes.join("\n")),
            message_id: None,
            message_seq: None,
        });
    }
}

/// 房间里的话前面带着「【用户】」这样的说话人标注，规则听的是后面的原话。
fn spoken(content: &str) -> &str {
    content
        .strip_prefix('【')
        .and_then(|rest| rest.split_once('】'))
        .map_or(content, |(_, said)| said)
}

/// 工具被拦下时不会有工具结果，这次触发的提醒附在拦截原因后面。
fn with_notes(reason: String, notes: &[String]) -> String {
    if notes.is_empty() {
        reason
    } else {
        format!("{reason}\n{}", notes.join("\n"))
    }
}

/// 一轮结束：只保持一轮的规则灭掉。
pub(crate) async fn end_turn(engine: &SharedEngine, scope: &ReflexScope) {
    let (engine, scope) = (engine.clone(), scope.clone());
    if let Err(error) = db(move || engine.reflex_end_turn(&scope)).await {
        tracing::warn!("反射规则收不了这一轮：{error}");
    }
}

struct ReflexHooks {
    engine: SharedEngine,
    scope: ReflexScope,
    plugins: Option<HookRunner>,
    /// 工具执行前触发的提醒，跟着这次工具结果一起给 Bot。
    early: Mutex<Vec<String>>,
}

impl ReflexHooks {
    fn plugins(&self, workdir: &Path, ctx: &HookInvocationContext) -> Option<HookRunner> {
        self.plugins.as_ref().map(|p| {
            p.with_workdir(workdir.to_path_buf())
                .with_context(ctx.clone())
        })
    }
}

/// 拿来匹配的工具参数：只有一个字符串时用原文，不然用整段 JSON。
fn input_text(input: &Value) -> String {
    match input {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[async_trait]
impl HookBackend for ReflexHooks {
    async fn run_pre_tool(
        &self,
        tool: &str,
        input: &Value,
        workdir: &Path,
        ctx: &HookInvocationContext,
        cancel: &CancellationToken,
    ) -> HookOutcome {
        let (engine, scope) = (self.engine.clone(), self.scope.clone());
        let (name, text) = (tool.to_string(), input_text(input));
        let mut notes = vec![];
        match db(move || engine.reflex_guard(&scope, &name, &text)).await {
            Ok(verdict) => {
                if let Some(reason) = verdict.blocked {
                    return HookOutcome::Block(with_notes(reason, &verdict.notes));
                }
                notes = verdict.notes;
            }
            Err(error) => tracing::warn!(tool, "反射规则出错，这次照常放行：{error}"),
        }
        let outcome = match self.plugins(workdir, ctx) {
            Some(p) => p.run_pre_tool(tool, input, cancel).await,
            None => HookOutcome::Allow { feedback: None },
        };
        match outcome {
            HookOutcome::Block(reason) => HookOutcome::Block(with_notes(reason, &notes)),
            other => {
                self.early.lock().unwrap().extend(notes);
                other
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
        let mut notes = std::mem::take(&mut *self.early.lock().unwrap());
        let (engine, scope) = (self.engine.clone(), self.scope.clone());
        let (name, text) = (tool.to_string(), output.to_string());
        match db(move || engine.reflex_sense(&scope, ReflexEvent::ToolResult, Some(&name), &text))
            .await
        {
            Ok(more) => notes.extend(more),
            Err(error) => tracing::warn!(tool, "反射规则出错，这次不提醒：{error}"),
        }
        if let Some(p) = self.plugins(workdir, ctx) {
            notes.extend(p.run_post_tool(tool, input, ok, output, cancel).await);
        }
        (!notes.is_empty()).then(|| notes.join("\n"))
    }

    async fn run_stop(
        &self,
        reply_text: &str,
        workdir: &Path,
        ctx: &HookInvocationContext,
        cancel: &CancellationToken,
    ) -> HookOutcome {
        let (engine, scope) = (self.engine.clone(), self.scope.clone());
        let text = reply_text.to_string();
        let sensed = db(move || {
            let notes = engine.reflex_sense(&scope, ReflexEvent::ModelMessage, None, &text)?;
            engine.reflex_defer(&scope, &notes)
        })
        .await;
        if let Err(error) = sensed {
            tracing::warn!("反射规则出错，这次不提醒：{error}");
        }
        match self.plugins(workdir, ctx) {
            Some(p) => p.run_stop(reply_text, cancel).await,
            None => HookOutcome::Allow { feedback: None },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_hear_what_was_said_not_who_said_it() {
        assert_eq!(spoken("【用户（@Butler）】deploy now"), "deploy now");
        assert_eq!(spoken("deploy now"), "deploy now");
        assert_eq!(spoken("【没有收尾"), "【没有收尾");
    }

    #[test]
    fn blocked_calls_carry_their_reminders() {
        assert_eq!(with_notes("拦下".into(), &[]), "拦下");
        assert_eq!(
            with_notes("拦下".into(), &["先跑测试".into()]),
            "拦下\n先跑测试"
        );
    }
}
