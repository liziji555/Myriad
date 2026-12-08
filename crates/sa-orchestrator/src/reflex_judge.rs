//! 反射规则的判断模型复核（E3）：传感器的正则命中后，带复核问题的再问一次便宜模型。
//! 模型出错、超时、答得不合规矩时，按正则的结果算，不让复核拖住 Bot。

use crate::Shared;
use futures_util::StreamExt;
use sa_engine::{ReflexScope, Suspect};
use sa_llm::{open_with_retry, Accumulator, ChatMessage, ChatRequest, LlmError, RetryPolicy};
use sa_protocol::{ModelTier, ReflexEvent, ReflexId, SessionId};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// 判断模型最多等这么久，过了只看正则。
const JUDGE_TIMEOUT: Duration = Duration::from_secs(20);
/// 给判断模型看的内容最多这么多字。
const JUDGE_CHARS: usize = 4_000;
const JUDGE_PROMPT: &str = "你是规则复核员。下面这段内容已经被几条规则的正则粗筛命中，\
你逐个判断每个问题对这段内容是否成立。每个问题答一行，格式是「编号 是」或「编号 否」，不要写别的。\
拿不准时答「是」。";

/// 问判断模型，返回被它否掉的规则。没有要复核的规则时不调模型；出错时一条也不否。
pub(crate) async fn vetoes(
    shared: &Arc<Shared>,
    scope: &ReflexScope,
    event: ReflexEvent,
    tool: Option<&str>,
    text: &str,
    cancel: &CancellationToken,
) -> HashSet<ReflexId> {
    let (engine, s, owned_tool, owned_text) = (
        shared.engine.clone(),
        scope.clone(),
        tool.map(str::to_string),
        text.to_string(),
    );
    let suspects = match crate::room::db(move || {
        engine.reflex_suspects(&s, event, owned_tool.as_deref(), &owned_text)
    })
    .await
    {
        Ok(suspects) => suspects,
        Err(error) => {
            tracing::warn!("反射规则出错，这次不复核：{error}");
            return HashSet::new();
        }
    };
    if suspects.is_empty() {
        return HashSet::new();
    }
    let material = material(event, tool, text, &suspects);
    let answer = tokio::time::timeout(JUDGE_TIMEOUT, ask(shared, scope, &material, cancel)).await;
    match answer {
        Ok(Ok(reply)) => verdicts(&reply, &suspects),
        Ok(Err(error)) => {
            tracing::warn!("判断模型没答上来，这次只看正则：{error}");
            HashSet::new()
        }
        Err(_) => {
            tracing::warn!("判断模型超时，这次只看正则");
            HashSet::new()
        }
    }
}

fn material(event: ReflexEvent, tool: Option<&str>, text: &str, suspects: &[Suspect]) -> String {
    let moment = match event {
        ReflexEvent::UserMessage => "用户说的话".to_string(),
        ReflexEvent::ModelMessage => "Bot 的回复".to_string(),
        ReflexEvent::ToolCall => format!("调用工具 {} 的参数", tool.unwrap_or("")),
        ReflexEvent::ToolResult => format!("工具 {} 的结果", tool.unwrap_or("")),
    };
    let clipped: String = text.chars().take(JUDGE_CHARS).collect();
    let mut out = format!("内容（{moment}）：\n<<<\n{clipped}\n>>>\n问题：\n");
    for (index, suspect) in suspects.iter().enumerate() {
        out.push_str(&format!("{} {}\n", index + 1, suspect.question));
    }
    out
}

/// 只有明确答「否」的才否掉；漏答、答不清、同一题又答过「是」的按正则算。
fn verdicts(reply: &str, suspects: &[Suspect]) -> HashSet<ReflexId> {
    let mut no = HashSet::new();
    let mut not_no = HashSet::new();
    for line in reply.lines() {
        let line = line.trim();
        let digits: String = line.chars().take_while(char::is_ascii_digit).collect();
        let Ok(number) = digits.parse::<usize>() else {
            continue;
        };
        let rest = line[digits.len()..]
            .trim_start_matches(|c: char| c.is_whitespace() || ".:：、)）".contains(c))
            .to_lowercase();
        let answer = rest.trim_end_matches(|c: char| {
            c.is_whitespace() || c.is_ascii_punctuation() || "。！".contains(c)
        });
        let Some(suspect) = number.checked_sub(1).and_then(|i| suspects.get(i)) else {
            continue;
        };
        if matches!(answer, "否" | "no" | "false") {
            no.insert(suspect.id.clone());
        } else {
            not_no.insert(suspect.id.clone());
        }
    }
    no.retain(|id| !not_no.contains(id));
    no
}

async fn ask(
    shared: &Arc<Shared>,
    scope: &ReflexScope,
    material: &str,
    cancel: &CancellationToken,
) -> Result<String, LlmError> {
    let model = shared
        .models
        .resolve(ModelTier::Cheap)
        .map_err(LlmError::Auth)?;
    let request = ChatRequest {
        model: model.model.clone(),
        messages: vec![
            ChatMessage::system(JUDGE_PROMPT.to_string()),
            ChatMessage::user(material.to_string()),
        ],
        tools: vec![],
        max_tokens: Some(200),
        thinking: Some(false),
        session_id: Some(format!("reflex_{}", scope.session)),
    };
    let mut reply = Accumulator::default();
    let provider = crate::budget::guard(shared, model.provider.clone(), None);
    let mut stream =
        open_with_retry(provider.as_ref(), &request, cancel, RetryPolicy::default()).await?;
    let failure = loop {
        let event = tokio::select! {
            biased;
            _ = cancel.cancelled() => break Some(LlmError::Cancelled),
            event = stream.next() => event,
        };
        match event {
            Some(Ok(event)) => reply.push(&event),
            Some(Err(error)) => break Some(error),
            None => break None,
        }
    };
    if let Some(usage) = reply.usage {
        // 记在这次会话名下，任务的花费里也就算上了复核。
        let session = SessionId::from(scope.session.clone());
        crate::budget::record(
            shared,
            &scope.room_id,
            Some(&scope.bot_id),
            Some(&session),
            &model.model,
            usage,
        )
        .await;
    }
    match failure {
        Some(error) => Err(error),
        None => Ok(reply.text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn suspect(name: &str) -> Suspect {
        Suspect {
            id: ReflexId::new(),
            name: name.into(),
            question: format!("{name}？"),
        }
    }

    #[test]
    fn only_a_clear_no_overrules_the_regex() {
        let all = [suspect("a"), suspect("b"), suspect("c"), suspect("d")];
        let vetoed = verdicts(
            "1 否\n2. 是\n3：No.\n4 no clear answer\n9 否\n随便说说 否\n2 否",
            &all,
        );
        assert_eq!(
            vetoed,
            HashSet::from([all[0].id.clone(), all[2].id.clone()])
        );
        assert!(verdicts("4 not sure", &all).is_empty());
        assert!(verdicts("", &all).is_empty());
    }

    #[test]
    fn the_judge_sees_the_moment_the_text_and_numbered_questions() {
        let all = [suspect("推送")];
        let text = material(ReflexEvent::ToolCall, Some("shell"), "git push", &all);
        assert!(text.contains("调用工具 shell 的参数"), "{text}");
        assert!(text.contains("<<<\ngit push\n>>>"), "{text}");
        assert!(text.ends_with("1 推送？\n"), "{text}");
    }
}
