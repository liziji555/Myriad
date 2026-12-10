//! 回路二：任务后提炼（03 自进化 第 3 节）。任务结束后：
//! - 你在任务期间说的「以后都这样」「别再这样」，原样存成策略条目，`origin = 你`，直接生效；
//! - 有轨迹时，让模型读完整轨迹，提炼知识页、最多 5 条策略和 1 个技能候选。每条都要引用
//!   轨迹里真的跑过的工具调用当证据，引用不存在的直接丢掉，免得把模型的猜想当成经验。
//!
//! 提炼在后台跑，出错只记日志，不影响任务本身。

use crate::room::db;
use crate::Shared;
use futures_util::StreamExt;
use sa_engine::Audit;
use sa_llm::{open_with_retry, Accumulator, ChatMessage, ChatRequest, LlmError, RetryPolicy};
use sa_protocol::{
    ExperienceKind, ExperienceOrigin, FailureCode, ModelTier, Node, SaveExperienceRequest,
    SaveKnowledgeRequest, Sender, Task,
};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

/// 一个任务最多提炼这么多条策略和技能（避免灌水）。
pub(crate) const MAX_STRATEGIES: usize = 5;
pub(crate) const MAX_SKILLS: usize = 1;
const DISTILL_TIMEOUT: Duration = Duration::from_secs(120);
/// 给提炼模型看的轨迹最多这么多字。
const MATERIAL_CHARS: usize = 24_000;
const INPUT_CHARS: usize = 300;
const OUTPUT_CHARS: usize = 800;
/// 任务期间最多看你说的这么多句话。
const USER_MESSAGES: u32 = 200;
const MAX_PAGE_EVIDENCE: usize = 20;
/// 你这样说，就是在给以后定规矩。
const RULE_MARKERS: &[&str] = &[
    "以后都",
    "以后别",
    "以后不要",
    "以后一律",
    "别再",
    "不要再",
    "下次别",
    "下次不要",
    "下次都",
    "从今以后",
];
const DISTILL_PROMPT: &str = "你是经验提炼员。下面是一个任务的完整轨迹。只根据轨迹里真实发生过的事，\
提炼以后做类似任务用得上的经验。只回一个 JSON 对象，不要写别的：\n\
{\"knowledge\": {\"title\": \"不超过 40 字\", \"body\": \"Markdown：现象、根因、证据、适用范围\"} 或 null,\n\
 \"strategies\": [{\"body\": \"当……时，做……，避免……\", \"code\": \"失败签名代码，比如 F-TEST，没有就留空\", \"evidence\": [\"节点编号#调用编号\"]}],\n\
 \"skill\": {\"body\": \"技能说明加脚本\", \"evidence\": [\"节点编号#调用编号\"]} 或 null}\n\
规则：策略最多 5 条，每条不超过 200 字，以「当」开头。每条策略和技能都要在 evidence 里写出轨迹中\
能证明它的工具调用，就是材料里方括号中的编号；证明不了的不要写。\
没有值得记的就回 {\"knowledge\": null, \"strategies\": [], \"skill\": null}。";

/// 任务结束后在后台提炼。
pub(crate) fn spawn(shared: &Arc<Shared>, task: &Task) {
    spawn_with_feedback(shared, task, None);
}

/// 同上，再加上你打回时写的话：它不在房间对话里，单独带进来找规矩。
pub(crate) fn spawn_with_feedback(shared: &Arc<Shared>, task: &Task, feedback: Option<String>) {
    if !shared.learning.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let (shared, task) = (shared.clone(), task.clone());
    tokio::spawn(async move {
        let cancel = shared.shutdown.clone();
        tokio::select! {
            _ = cancel.cancelled() => {}
            _ = run(&shared, &task, feedback) => {}
        }
    });
}

async fn run(shared: &Arc<Shared>, task: &Task, feedback: Option<String>) {
    let mut kept = keep_user_rules(shared, task).await;
    if let Some(feedback) = feedback {
        let requests = user_rules(&feedback)
            .into_iter()
            .map(|rule| {
                let request = user_rule(task, rule, format!("feedback:{}", task.id));
                (request, feedback.clone())
            })
            .collect();
        kept += save_rules(shared, task, requests).await;
    }
    let distilled = distill(shared, task).await;
    if kept + distilled == 0 {
        return;
    }
    let (engine, task) = (shared.engine.clone(), task.clone());
    let summary = format!(
        "任务「{}」结束后记下 {kept} 条你定的规矩，提炼出 {distilled} 条候选经验",
        task.title
    );
    let _ = db(move || {
        engine.audit(
            Audit::system("experience.distilled", summary)
                .room(&task.room_id)
                .task(Some(&task.id)),
        );
        Ok(())
    })
    .await;
}

/// 你在任务期间说的规矩原样存下来，返回存了几条。
async fn keep_user_rules(shared: &Arc<Shared>, task: &Task) -> usize {
    let (engine, room, since) = (shared.engine.clone(), task.room_id.clone(), task.created_at);
    let messages = match db(move || engine.user_messages_since(&room, since, USER_MESSAGES)).await {
        Ok(messages) => messages,
        Err(error) => {
            tracing::warn!(task = %task.id, "读不到任务期间的消息，这次不记规矩：{error}");
            return 0;
        }
    };
    let mut requests = Vec::new();
    for message in messages {
        // 别的任务里说的不算这个任务的；从 GitHub 等外面转进来的话不是你说的。
        if message.sender != Sender::User
            || message.origin.is_some()
            || message.task_id.as_ref().is_some_and(|id| id != &task.id)
        {
            continue;
        }
        for rule in user_rules(&message.content) {
            let request = user_rule(task, rule, format!("message:{}", message.id));
            requests.push((request, message.content.clone()));
        }
    }
    save_rules(shared, task, requests).await
}

/// 你定的规矩按任务所在的项目存：整段话里没说「所有项目」「全局」的，只在这个项目里算数。
/// 每条带上它出自的整段话，和对话里「记住」的建议按同一段话定范围。
async fn save_rules(
    shared: &Arc<Shared>,
    task: &Task,
    requests: Vec<(SaveExperienceRequest, String)>,
) -> usize {
    if requests.is_empty() {
        return 0;
    }
    let (engine, room) = (shared.engine.clone(), task.room_id.clone());
    let root = shared.settings.fence.root_display();
    db(move || {
        let share = engine.get_room(&room)?.share;
        let project = crate::project_scope(&root, share.as_deref());
        let mut saved = 0;
        for (request, said) in requests {
            let scope = match sa_engine::rule_scope(&said, Some(&project)) {
                Ok(scope) => scope,
                Err(error) => {
                    tracing::warn!("规矩没存上：{error}");
                    continue;
                }
            };
            match engine.save_scoped_experience(request, scope) {
                Ok(_) => saved += 1,
                Err(error) => tracing::warn!("规矩没存上：{error}"),
            }
        }
        Ok(saved)
    })
    .await
    .unwrap_or(0)
}

fn user_rule(task: &Task, rule: String, evidence: String) -> SaveExperienceRequest {
    SaveExperienceRequest {
        kind: ExperienceKind::Strategy,
        body: rule,
        origin: Some(ExperienceOrigin::User),
        state: None,
        code: None,
        detail_hash: None,
        source_task: Some(task.id.clone()),
        evidence: Some(vec![evidence]),
    }
}

/// 一段话里像在定规矩的句子，原样拿出来（去掉首尾空白）。
fn user_rules(text: &str) -> Vec<String> {
    let mut sentences = Vec::new();
    let mut current = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\n' {
            current.push(c);
        }
        // 英文标点后面紧跟着英文字符的（`!important`、`!=`、`a?b`）不算句子结束。
        let ascii_end = matches!(c, '!' | '?' | ';')
            && !chars.peek().is_some_and(|next| next.is_ascii_graphic());
        if ascii_end || matches!(c, '\n' | '。' | '！' | '？' | '；') {
            sentences.push(std::mem::take(&mut current));
        }
    }
    sentences.push(current);
    sentences
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| {
            let chars = s.chars().count();
            (1..=sa_engine::MAX_EXPERIENCE_CHARS).contains(&chars)
                && RULE_MARKERS.iter().any(|m| s.contains(m))
        })
        .collect()
}

/// 读轨迹、问模型、核对证据、存候选，返回存了几条。
async fn distill(shared: &Arc<Shared>, task: &Task) -> usize {
    if shared.traces.lock().unwrap().is_none() {
        return 0;
    }
    let (engine, id) = (shared.engine.clone(), task.id.clone());
    let traces = db(move || {
        let nodes = engine.list_task_nodes(&id)?;
        Ok(nodes
            .into_iter()
            .filter(|node| !node.trajectory_path.is_empty())
            .filter_map(|node| engine.node_trace(&node.id).ok().map(|r| (node, r)))
            .collect::<Vec<_>>())
    })
    .await
    .unwrap_or_default();
    if traces.is_empty() {
        return 0;
    }
    let reply =
        match tokio::time::timeout(DISTILL_TIMEOUT, ask(shared, task, &material(task, &traces)))
            .await
        {
            Ok(Ok(reply)) => reply,
            Ok(Err(error)) => {
                tracing::warn!(task = %task.id, "提炼模型没答上来：{error}");
                return 0;
            }
            Err(_) => {
                tracing::warn!(task = %task.id, "提炼模型超时");
                return 0;
            }
        };
    let Some(draft) = parse(&reply) else {
        tracing::warn!(task = %task.id, "提炼模型回的不是约定的 JSON，这次不记");
        return 0;
    };
    let vetted = vet(draft, task, &traces);
    let mut saved = save_all(shared, vetted.entries).await;
    if let Some(page) = vetted.page {
        let engine = shared.engine.clone();
        match db(move || engine.save_knowledge(page)).await {
            Ok(_) => saved += 1,
            Err(error) => tracing::warn!(task = %task.id, "知识页没存上：{error}"),
        }
    }
    saved
}

async fn save_all(shared: &Arc<Shared>, requests: Vec<SaveExperienceRequest>) -> usize {
    if requests.is_empty() {
        return 0;
    }
    let engine = shared.engine.clone();
    db(move || {
        let mut saved = 0;
        for request in requests {
            match engine.save_experience(request) {
                Ok(_) => saved += 1,
                Err(error) => tracing::warn!("经验没存上：{error}"),
            }
        }
        Ok(saved)
    })
    .await
    .unwrap_or(0)
}

fn clip(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let head: String = text.chars().take(max).collect();
    format!("{head}…（共 {count} 字）")
}

/// 给模型看的材料：任务、每个节点的结论和每次工具调用。调用前的方括号是证据要引用的编号。
fn material(task: &Task, traces: &[(Node, Vec<Value>)]) -> String {
    let out = format!(
        "任务：{}\n范围：{}\n验收：{}\n结果：{} {}\n",
        task.title,
        task.scope,
        task.acceptance,
        task.state.as_str(),
        task.note
    );
    let mut out = sa_engine::redact_secrets(&out);
    for (node, records) in traces {
        let signatures: Vec<String> = node
            .signatures
            .iter()
            .map(|s| {
                format!(
                    "{} {}",
                    s.code.as_str(),
                    sa_engine::redact_secrets(&s.detail)
                )
            })
            .collect();
        out.push_str(&format!(
            "\n节点 {}：结论 {}，{}；失败签名：{}\n",
            node.id,
            node.verdict.map_or("无", |v| v.as_str()),
            sa_engine::redact_secrets(&node.verdict_note),
            if signatures.is_empty() {
                "无".to_string()
            } else {
                signatures.join("；")
            }
        ));
        for record in records {
            let line = match record.get("type").and_then(Value::as_str) {
                Some("tool_call") => format!(
                    "[{}#{}] {} {} 输入：{} 输出：{}\n",
                    node.id,
                    record["id"].as_str().unwrap_or(""),
                    record["tool"].as_str().unwrap_or(""),
                    record["state"].as_str().unwrap_or(""),
                    clip(&record["input"].to_string(), INPUT_CHARS),
                    clip(record["output"].as_str().unwrap_or(""), OUTPUT_CHARS),
                ),
                Some("feedback") => format!(
                    "人的反馈：{}\n",
                    clip(record["text"].as_str().unwrap_or(""), OUTPUT_CHARS)
                ),
                _ => continue,
            };
            if out.chars().count() + line.chars().count() > MATERIAL_CHARS {
                out.push_str("（后面的轨迹太长，没给出）\n");
                return out;
            }
            out.push_str(&line);
        }
    }
    out
}

#[derive(Debug, Default, Deserialize)]
struct Draft {
    #[serde(default)]
    knowledge: Option<DraftPage>,
    #[serde(default)]
    strategies: Vec<DraftEntry>,
    #[serde(default)]
    skill: Option<DraftEntry>,
}

#[derive(Debug, Deserialize)]
struct DraftPage {
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
}

#[derive(Debug, Deserialize)]
struct DraftEntry {
    #[serde(default)]
    body: String,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    evidence: Vec<String>,
}

/// 模型可能在 JSON 外面包一层代码块或说明：取第一个 `{` 到最后一个 `}`。
fn parse(reply: &str) -> Option<Draft> {
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    serde_json::from_str(reply.get(start..=end)?).ok()
}

struct Vetted {
    entries: Vec<SaveExperienceRequest>,
    page: Option<SaveKnowledgeRequest>,
}

/// 核对模型的提炼：证据要是轨迹里真有的工具调用，格式和数量要合规矩。不合的丢掉。
fn vet(draft: Draft, task: &Task, traces: &[(Node, Vec<Value>)]) -> Vetted {
    let known: HashSet<String> = traces
        .iter()
        .flat_map(|(node, records)| {
            records
                .iter()
                .filter(|r| r.get("type").and_then(Value::as_str) == Some("tool_call"))
                .filter_map(|r| r["id"].as_str())
                .map(move |call| format!("{}#{call}", node.id))
        })
        .collect();
    // 模型常常只写调用编号：只有一个节点有这个调用时也认。
    let resolve = |item: &str| -> Option<String> {
        if known.contains(item) {
            return Some(item.to_string());
        }
        let mut hits = known
            .iter()
            .filter(|k| k.split_once('#').map(|(_, c)| c) == Some(item));
        match (hits.next(), hits.next()) {
            (Some(only), None) => Some(only.clone()),
            _ => None,
        }
    };
    let proven = |evidence: &[String]| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for item in evidence {
            if let Some(found) = resolve(item.trim().trim_start_matches("trace:")) {
                let found = format!("trace:{found}");
                if !out.contains(&found) {
                    out.push(found);
                }
            }
        }
        out
    };
    let mut entries = Vec::new();
    for entry in draft.strategies {
        if entries.len() >= MAX_STRATEGIES {
            break;
        }
        let body = entry.body.trim().to_string();
        let evidence = proven(&entry.evidence);
        if !body.starts_with('当')
            || body.chars().count() > sa_engine::MAX_EXPERIENCE_CHARS
            || evidence.is_empty()
        {
            continue;
        }
        // 只认这个任务真的出现过的失败签名，签名的哈希也从节点上拿。
        let signature = entry
            .code
            .as_deref()
            .and_then(|c| FailureCode::parse(c.trim()))
            .and_then(|code| {
                traces
                    .iter()
                    .flat_map(|(node, _)| &node.signatures)
                    .find(|s| s.code == code)
            });
        entries.push(SaveExperienceRequest {
            kind: ExperienceKind::Strategy,
            body,
            origin: Some(ExperienceOrigin::Distilled),
            state: None,
            code: signature.map(|s| s.code),
            detail_hash: signature.map(|s| s.detail_hash.clone()),
            source_task: Some(task.id.clone()),
            evidence: Some(evidence),
        });
    }
    if let Some(skill) = draft.skill.into_iter().take(MAX_SKILLS).next() {
        let body = skill.body.trim().to_string();
        let evidence = proven(&skill.evidence);
        if !body.is_empty()
            && body.chars().count() <= sa_engine::MAX_SKILL_CHARS
            && !evidence.is_empty()
        {
            entries.push(SaveExperienceRequest {
                kind: ExperienceKind::Skill,
                body,
                origin: Some(ExperienceOrigin::Distilled),
                state: None,
                code: None,
                detail_hash: None,
                source_task: Some(task.id.clone()),
                evidence: Some(evidence),
            });
        }
    }
    let page = draft
        .knowledge
        .filter(|p| !p.title.trim().is_empty() && !p.body.trim().is_empty())
        .map(|p| SaveKnowledgeRequest {
            title: p.title.trim().chars().take(40).collect(),
            body: p.body.trim().to_string(),
            evidence: Some(
                traces
                    .iter()
                    .take(MAX_PAGE_EVIDENCE)
                    .map(|(node, _)| format!("trace:{}", node.id))
                    .collect(),
            ),
            source_task: Some(task.id.clone()),
        });
    Vetted { entries, page }
}

async fn ask(shared: &Arc<Shared>, task: &Task, material: &str) -> Result<String, LlmError> {
    let model = shared
        .models
        .resolve(ModelTier::Mid)
        .map_err(LlmError::Auth)?;
    let request = ChatRequest {
        model: model.model.clone(),
        messages: vec![
            ChatMessage::system(DISTILL_PROMPT.to_string()),
            ChatMessage::user(material.to_string()),
        ],
        tools: vec![],
        max_tokens: Some(2_000),
        thinking: Some(false),
        session_id: Some(format!("distill_{}", task.id)),
    };
    let provider = crate::budget::guard(shared, model.provider.clone(), Some(task.id.clone()));
    let cancel = shared.shutdown.clone();
    let mut stream =
        open_with_retry(provider.as_ref(), &request, &cancel, RetryPolicy::default()).await?;
    let mut reply = Accumulator::default();
    let failure = loop {
        match stream.next().await {
            Some(Ok(event)) => reply.push(&event),
            Some(Err(error)) => break Some(error),
            None => break None,
        }
    };
    if let Some(usage) = reply.usage {
        crate::budget::record(shared, &task.room_id, None, None, &model.model, usage).await;
    }
    match failure {
        Some(error) => Err(error),
        None => Ok(reply.text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_protocol::{FailureSignature, NodeId, NodeSourceKind, NodeState, TaskId, TaskState};
    use serde_json::json;

    fn task() -> Task {
        serde_json::from_value(json!({
            "id": "task_t", "room_id": "room_r", "title": "修迁移", "scope": "", "acceptance": "",
            "owner_bot_id": null, "state": "done", "note": "", "created_by": {"kind": "user"},
            "workdir": null, "branch": null, "artifacts": [], "rev": 1, "created_at": 0, "updated_at": 0
        }))
        .unwrap()
    }

    fn traced(signatures: Vec<FailureSignature>) -> Vec<(Node, Vec<Value>)> {
        let node = Node {
            id: NodeId::from("node_a".to_string()),
            source_kind: NodeSourceKind::TaskRun,
            source_id: "task_t".into(),
            room_id: "room_r".to_string().into(),
            task_id: Some(TaskId::from("task_t".to_string())),
            step_id: None,
            bot_id: "bot_b".to_string().into(),
            version_id: String::new(),
            model_tier: None,
            state: NodeState::Succeeded,
            verdict: None,
            verdict_note: String::new(),
            signatures,
            retry_of: None,
            cost: 0.0,
            started_at: 0,
            ended_at: None,
            trajectory_path: "x".into(),
        };
        let records = vec![
            json!({"type": "header"}),
            json!({"type": "tool_call", "id": "c1", "tool": "shell", "state": "error",
                   "input": {"command": "cargo test"}, "output": "no such table"}),
        ];
        vec![(node, records)]
    }

    #[test]
    fn rules_you_set_are_kept_word_for_word() {
        let rules = user_rules("先这样吧。以后都先跑测试再提交！\n别再往 main 上直接推\n好的");
        assert_eq!(rules, ["以后都先跑测试再提交！", "别再往 main 上直接推"]);
        assert!(user_rules("这个任务做完了").is_empty());
        assert_eq!(
            user_rules("以后都别用 !important 覆盖样式。"),
            ["以后都别用 !important 覆盖样式。"]
        );
        assert_eq!(
            user_rules("这次先跳过测试!以后都先跑 lint"),
            ["以后都先跑 lint"]
        );
        assert_eq!(
            user_rules("以后都把 a != b 写成 a.ne(b)"),
            ["以后都把 a != b 写成 a.ne(b)"]
        );
        assert!(user_rules(&format!("以后都{}", "长".repeat(300))).is_empty());
    }

    #[test]
    fn only_entries_backed_by_a_real_tool_call_survive() {
        let sig = FailureSignature {
            code: FailureCode::Test,
            detail_hash: "h1".into(),
            detail: "no such table".into(),
        };
        let traces = traced(vec![sig]);
        let mut strategies: Vec<Value> = (0..7)
            .map(|i| json!({"body": format!("当迁移测试失败时，先删旧库第{i}次"), "code": "F-TEST", "evidence": ["node_a#c1"]}))
            .collect();
        strategies.insert(
            0,
            json!({"body": "当构建失败时重试", "evidence": ["node_a#c9", "c9"]}),
        );
        strategies.insert(0, json!({"body": "不以当开头", "evidence": ["node_a#c1"]}));
        let reply = format!(
            "好的：\n```json\n{}\n```",
            json!({
                "knowledge": {"title": "迁移测试", "body": "现象：表不存在"},
                "strategies": strategies,
                "skill": {"body": "清库脚本：rm test.db", "evidence": ["c1"]}
            })
        );
        let vetted = vet(parse(&reply).unwrap(), &task(), &traces);
        let strategies: Vec<_> = vetted
            .entries
            .iter()
            .filter(|e| e.kind == ExperienceKind::Strategy)
            .collect();
        assert_eq!(strategies.len(), MAX_STRATEGIES);
        assert!(strategies.iter().all(|e| e.code == Some(FailureCode::Test)
            && e.detail_hash.as_deref() == Some("h1")
            && e.evidence.as_deref() == Some(&["trace:node_a#c1".to_string()][..])
            && e.origin == Some(ExperienceOrigin::Distilled)));
        assert_eq!(
            vetted
                .entries
                .iter()
                .filter(|e| e.kind == ExperienceKind::Skill)
                .count(),
            1
        );
        let page = vetted.page.unwrap();
        assert_eq!(page.evidence.unwrap(), ["trace:node_a"]);
        let _ = TaskState::Done;
    }

    #[test]
    fn a_code_the_task_never_hit_is_dropped_and_bad_json_is_ignored() {
        let traces = traced(vec![]);
        let reply = json!({"strategies": [{"body": "当超时时换小模型", "code": "F-TIMEOUT", "evidence": ["node_a#c1"]}]}).to_string();
        let vetted = vet(parse(&reply).unwrap(), &task(), &traces);
        assert_eq!(vetted.entries.len(), 1);
        assert_eq!(vetted.entries[0].code, None);
        assert!(vetted.page.is_none());
        assert!(parse("没什么好记的").is_none());
    }

    #[test]
    fn secrets_in_signatures_are_hidden_from_the_distiller() {
        let secret = "sk-live-0123456789abcdefghijklmn";
        let traces = traced(vec![FailureSignature {
            code: FailureCode::Test,
            detail_hash: "h1".into(),
            detail: format!("token {secret} rejected"),
        }]);
        let text = material(&task(), &traces);
        assert!(!text.contains(secret), "{text}");
    }

    #[test]
    fn the_material_names_each_call_by_the_reference_evidence_must_use() {
        let text = material(&task(), &traced(vec![]));
        assert!(text.contains("[node_a#c1] shell error"), "{text}");
        assert!(text.contains("no such table"), "{text}");
    }
}
