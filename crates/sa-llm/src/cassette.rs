//! 录制与回放（04 数据与存储 第 6 节）：每次模型调用按「模型 + 规范化后的请求」算哈希，
//! 完整的响应存进 `cassettes/`。回放时哈希命中就直接用录下的响应，不花钱；不命中才真的调用模型。
//!
//! 规范化：工作目录这类每次运行都不同的路径、`tsk_…` 这类随机编号，在请求和录下的响应里都换成按出现顺序编号的占位符；
//! 放的时候再换回这次运行的真实值。这样换一个数据目录、编号全变了，同样的对话仍然命中。

use crate::{
    ChatMessage, ChatRequest, EventStream, LlmError, ModelCaps, Provider, StopReason, StreamEvent,
    ToolSpec, Usage,
};
use async_trait::async_trait;
use futures_util::{stream, StreamExt};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CassetteMode {
    /// 不录也不放。
    Off,
    /// 每次都真的调用模型，把响应录下来。
    #[default]
    Record,
    /// 录过的直接放，没录过的调用模型并录下来（确定性回放测试用）。
    Replay,
    /// 候选真实评测模式（T3-2）：强制走真实模型调用并录下新响应，避免旧提示词录制假命中导致零差异幻觉。
    LiveEval,
}

/// 命中统计。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct CassetteStats {
    /// 录了多少条响应。
    pub recorded: u64,
    pub hits: u64,
    pub misses: u64,
}

/// 一个录制目录。
#[derive(Debug, Clone)]
pub struct Cassettes {
    dir: PathBuf,
    mode: CassetteMode,
}

impl Cassettes {
    pub fn new(dir: impl Into<PathBuf>, mode: CassetteMode) -> Self {
        Self {
            dir: dir.into(),
            mode,
        }
    }

    pub fn mode(&self) -> CassetteMode {
        self.mode
    }

    /// 录下的响应放在哪个目录。
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 给模型套上录制层；`Off` 时原样返回。`roots` 是每次运行都可能不同的目录（工作目录、数据目录），规范化时换成占位符。
    pub fn wrap(
        self: &Arc<Self>,
        inner: Arc<dyn Provider>,
        roots: &[PathBuf],
    ) -> Arc<dyn Provider> {
        if self.mode == CassetteMode::Off {
            return inner;
        }
        // 同一个目录在提示词里可能是相对路径、绝对路径，Windows 上还可能带 `\\?\` 前缀：几种写法换成同一个占位符，
        // 放的时候用去掉前缀的绝对路径。
        // 占位符按传进来的顺序编号，不能排序：两次运行的目录名字典序可能不同。
        let roots: Vec<Vec<String>> = roots
            .iter()
            .filter(|r| !r.as_os_str().is_empty())
            .map(|r| {
                let given = r.display().to_string();
                let verbatim = given.starts_with(r"\\?\");
                let absolute = if verbatim {
                    given.clone()
                } else {
                    std::path::absolute(r)
                        .map(|a| a.display().to_string())
                        .unwrap_or_else(|_| given.clone())
                };
                let plain = match absolute.strip_prefix(r"\\?\") {
                    Some(short) if !short.starts_with("UNC\\") => short.to_string(),
                    _ => absolute.clone(),
                };
                let mut forms = vec![plain];
                for form in [absolute, given] {
                    if !forms.contains(&form) {
                        forms.push(form);
                    }
                }
                forms
            })
            .collect();
        Arc::new(Recorded {
            inner,
            cassettes: self.clone(),
            roots,
        })
    }

    /// 读目录里的录制条数和 `hits.log` 里的命中记录。
    pub fn stats(dir: &Path) -> std::io::Result<CassetteStats> {
        let mut out = CassetteStats::default();
        match std::fs::read_dir(dir) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry?;
                    if entry.file_type()?.is_dir() {
                        for file in std::fs::read_dir(entry.path())? {
                            if file?.path().extension().is_some_and(|e| e == "json") {
                                out.recorded += 1;
                            }
                        }
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(e),
        }
        match std::fs::read_to_string(dir.join(HITS_LOG)) {
            Ok(text) => {
                for line in text.lines() {
                    match line.split_whitespace().nth(1) {
                        Some("hit") => out.hits += 1,
                        Some("miss") => out.misses += 1,
                        _ => {}
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        Ok(out)
    }

    fn path(&self, hash: &str) -> PathBuf {
        self.dir
            .join(&hash[..2])
            .join(format!("{}.json", &hash[2..]))
    }

    fn load(&self, hash: &str) -> Option<Vec<StreamEvent>> {
        let text = std::fs::read_to_string(self.path(hash)).ok()?;
        let tape: Tape = serde_json::from_str(&text).ok()?;
        Some(tape.events.into_iter().map(StreamEvent::from).collect())
    }

    fn save(&self, hash: &str, model: &str, events: &[StreamEvent]) -> std::io::Result<()> {
        let path = self.path(hash);
        let parent = path.parent().expect("录制文件总在子目录里");
        private_dir(parent)?;
        let tape = Tape {
            model: model.to_string(),
            events: events.iter().map(Ev::from).collect(),
        };
        let tmp = parent.join(format!(".{}.tmp", tmp_name(hash)));
        private_file(&tmp, false)?.write_all(&serde_json::to_vec(&tape)?)?;
        std::fs::rename(&tmp, &path)
    }

    fn log(&self, hit: bool, hash: &str) {
        let line = format!(
            "{} {} {hash}\n",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_millis()),
            if hit { "hit" } else { "miss" }
        );
        let written = private_dir(&self.dir).and_then(|()| {
            private_file(&self.dir.join(HITS_LOG), true)?.write_all(line.as_bytes())
        });
        if let Err(e) = written {
            tracing::warn!("写录制命中记录失败：{e}");
        }
    }
}

const HITS_LOG: &str = "hits.log";

/// 录下来的是模型的推理和工具参数，可能带着密钥：目录和文件只给当前用户。
fn private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

fn private_file(path: &Path, append: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.create(true);
    if append {
        options.append(true);
    } else {
        options.write(true).truncate(true);
    }
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// 同一个哈希可能同时在录（并行的相同请求），临时文件名带上进程号和时间，免得互相覆盖。
fn tmp_name(hash: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{}-{}-{nanos}", &hash[..8], std::process::id())
}

static RANDOM_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[a-z]{2,8}_[0-9a-f]{32}\b").expect("固定的正则"));

/// 一次请求的规范化：真实值 ↔ 占位符。
struct Normalizer {
    /// 真实值 → 占位符，按真实值从长到短排，替换时长的先换，免得一个目录是另一个的前缀时换坏。
    /// 工具参数是 JSON，里面的 Windows 路径反斜杠是转义过的：转义后的写法也换成同一个占位符。
    pairs: Vec<(String, String)>,
    /// 占位符 → 放的时候用的真实值，和它在 JSON 里的写法。
    back: Vec<(String, String, String)>,
}

impl Normalizer {
    /// `roots` 的每一组是同一个目录的几种写法，第一种是放的时候用的。
    fn new(roots: &[Vec<String>], request: &Value) -> Self {
        let mut pairs: Vec<(String, String)> = Vec::new();
        let mut back = Vec::new();
        for (i, forms) in roots.iter().enumerate() {
            let mark = format!("⟦root{i}⟧");
            for form in forms {
                pairs.push((form.clone(), mark.clone()));
                let escaped = json_escape(form);
                if escaped != *form {
                    pairs.push((escaped, mark.clone()));
                }
            }
            back.push((mark, forms[0].clone(), json_escape(&forms[0])));
        }
        let mut ids = Vec::new();
        visit_strings(request, &mut |text| {
            for found in RANDOM_ID.find_iter(text) {
                if !ids.iter().any(|id| id == found.as_str()) {
                    ids.push(found.as_str().to_string());
                }
            }
        });
        for (i, id) in ids.into_iter().enumerate() {
            let mark = format!("⟦id{i}⟧");
            back.push((mark.clone(), id.clone(), id.clone()));
            pairs.push((id, mark));
        }
        pairs.sort_by_key(|(real, _)| std::cmp::Reverse(real.len()));
        Self { pairs, back }
    }

    fn mask(&self, text: &str) -> String {
        self.pairs
            .iter()
            .fold(text.to_string(), |text, (real, mark)| {
                text.replace(real, mark)
            })
    }

    /// `json`：`text` 是 JSON 片段（工具参数），换回去的值要转义。
    fn unmask(&self, text: &str, json: bool) -> String {
        self.back
            .iter()
            .fold(text.to_string(), |text, (mark, real, escaped)| {
                text.replace(mark, if json { escaped } else { real })
            })
    }
}

fn json_escape(text: &str) -> String {
    let quoted = serde_json::to_string(text).expect("字符串总能写成 JSON");
    quoted[1..quoted.len() - 1].to_string()
}

fn visit_strings(value: &Value, f: &mut impl FnMut(&str)) {
    match value {
        Value::String(text) => f(text),
        Value::Array(items) => items.iter().for_each(|v| visit_strings(v, f)),
        Value::Object(map) => map.values().for_each(|v| visit_strings(v, f)),
        _ => {}
    }
}

fn map_strings(value: &mut Value, f: &impl Fn(&str) -> String) {
    match value {
        Value::String(text) => *text = f(text),
        Value::Array(items) => items.iter_mut().for_each(|v| map_strings(v, f)),
        Value::Object(map) => map.values_mut().for_each(|v| map_strings(v, f)),
        _ => {}
    }
}

/// 请求里参与哈希的部分：模型、消息、工具、输出上限和思考开关。`session_id` 只用于网关路由，每次会话都不同，不算进去。
fn request_value(request: &ChatRequest) -> Value {
    json!({
        "model": request.model,
        "messages": request.messages.iter().map(message).collect::<Vec<_>>(),
        "tools": request.tools.iter().map(tool).collect::<Vec<_>>(),
        "max_tokens": request.max_tokens,
        "thinking": request.thinking,
    })
}

fn message(m: &ChatMessage) -> Value {
    json!({
        "role": m.role,
        "content": m.content,
        "reasoning": m.reasoning,
        "tool_calls": m.tool_calls,
        "tool_call_id": m.tool_call_id,
    })
}

fn tool(t: &ToolSpec) -> Value {
    json!({ "name": t.name, "description": t.description, "parameters": t.parameters })
}

/// 相邻的同类片段合成一段：编号、路径可能被拆在两个片段里，合起来才换得干净。
fn coalesce(events: &[StreamEvent]) -> Vec<StreamEvent> {
    let mut out: Vec<StreamEvent> = Vec::with_capacity(events.len());
    for event in events {
        match (out.last_mut(), event) {
            (Some(StreamEvent::TextDelta(a)), StreamEvent::TextDelta(b))
            | (Some(StreamEvent::ReasoningDelta(a)), StreamEvent::ReasoningDelta(b)) => {
                a.push_str(b)
            }
            (
                Some(StreamEvent::ToolCallArgsDelta {
                    id: a,
                    json_fragment: x,
                }),
                StreamEvent::ToolCallArgsDelta {
                    id: b,
                    json_fragment: y,
                },
            ) if a == b => x.push_str(y),
            _ => out.push(event.clone()),
        }
    }
    out
}

/// `f` 的第二个参数：这段文字是不是 JSON（工具参数）。
fn map_event(event: StreamEvent, f: impl Fn(&str, bool) -> String) -> StreamEvent {
    match event {
        StreamEvent::TextDelta(t) => StreamEvent::TextDelta(f(&t, false)),
        StreamEvent::ReasoningDelta(t) => StreamEvent::ReasoningDelta(f(&t, false)),
        StreamEvent::ToolCallStart { id, name } => StreamEvent::ToolCallStart {
            id: f(&id, false),
            name,
        },
        StreamEvent::ToolCallArgsDelta { id, json_fragment } => StreamEvent::ToolCallArgsDelta {
            id: f(&id, false),
            json_fragment: f(&json_fragment, true),
        },
        other => other,
    }
}

struct Recorded {
    inner: Arc<dyn Provider>,
    cassettes: Arc<Cassettes>,
    roots: Vec<Vec<String>>,
}

#[async_trait]
impl Provider for Recorded {
    async fn stream(
        &self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<EventStream, LlmError> {
        let mut value = request_value(&request);
        let normalizer = Arc::new(Normalizer::new(&self.roots, &value));
        map_strings(&mut value, &|text| normalizer.mask(text));
        let hash = hex::encode(Sha256::digest(value.to_string().as_bytes()));
        if self.cassettes.mode == CassetteMode::Replay {
            if let Some(events) = self.cassettes.load(&hash) {
                self.cassettes.log(true, &hash);
                if cancel.is_cancelled() {
                    return Err(LlmError::Cancelled);
                }
                // 录下来的响应不花钱：换成一条清零的用量，放在结尾前面。录制里没有用量也要补上，
                // 不然调用方会当成模型没报用量，按字数估一笔花费。
                let (done, body): (Vec<_>, Vec<_>) = events
                    .into_iter()
                    .filter(|e| !matches!(e, StreamEvent::Usage(_)))
                    .partition(|e| matches!(e, StreamEvent::Done { .. }));
                let events = body
                    .into_iter()
                    .map(move |e| map_event(e, |t, json| normalizer.unmask(t, json)))
                    .chain(std::iter::once(StreamEvent::Usage(Usage::default())))
                    .chain(done)
                    .map(Ok);
                return Ok(stream::iter(events).boxed());
            }
            self.cassettes.log(false, &hash);
        }
        let model = request.model.clone();
        let inner = self.inner.stream(request, cancel).await?;
        let cassettes = self.cassettes.clone();
        let mut seen = Vec::new();
        let mut finished = false;
        Ok(inner
            .inspect(move |event| {
                if finished {
                    return;
                }
                match event {
                    Ok(event) => {
                        seen.push(event.clone());
                        if matches!(event, StreamEvent::Done { .. }) {
                            finished = true;
                            let tape: Vec<_> = coalesce(&seen)
                                .into_iter()
                                .map(|e| map_event(e, |t, _| normalizer.mask(t)))
                                .collect();
                            if let Err(e) = cassettes.save(&hash, &model, &tape) {
                                tracing::warn!("录制模型响应失败：{e}");
                            }
                        }
                    }
                    // 中途出错的响应不录：下次还得真的调用。
                    Err(_) => finished = true,
                }
            })
            .boxed())
    }

    fn capabilities(&self, model: &str) -> ModelCaps {
        self.inner.capabilities(model)
    }
}

#[derive(Serialize, Deserialize)]
struct Tape {
    model: String,
    events: Vec<Ev>,
}

/// 录制文件里的事件格式，和 [`StreamEvent`] 一一对应。
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Ev {
    Text {
        text: String,
    },
    Reasoning {
        text: String,
    },
    ToolCallStart {
        id: String,
        name: String,
    },
    ToolCallArgs {
        id: String,
        json: String,
    },
    Usage {
        input: u64,
        output: u64,
        cached: u64,
        cache_write: u64,
    },
    Done {
        stop: String,
    },
}

impl From<&StreamEvent> for Ev {
    fn from(event: &StreamEvent) -> Self {
        match event.clone() {
            StreamEvent::TextDelta(text) => Ev::Text { text },
            StreamEvent::ReasoningDelta(text) => Ev::Reasoning { text },
            StreamEvent::ToolCallStart { id, name } => Ev::ToolCallStart { id, name },
            StreamEvent::ToolCallArgsDelta { id, json_fragment } => Ev::ToolCallArgs {
                id,
                json: json_fragment,
            },
            StreamEvent::Usage(u) => Ev::Usage {
                input: u.input_tokens,
                output: u.output_tokens,
                cached: u.cached_tokens,
                cache_write: u.cache_write_tokens,
            },
            StreamEvent::Done { stop } => Ev::Done {
                stop: match stop {
                    StopReason::EndTurn => "end_turn".into(),
                    StopReason::ToolUse => "tool_use".into(),
                    StopReason::MaxTokens => "max_tokens".into(),
                    StopReason::Other(other) => format!("other:{other}"),
                },
            },
        }
    }
}

impl From<Ev> for StreamEvent {
    fn from(event: Ev) -> Self {
        match event {
            Ev::Text { text } => StreamEvent::TextDelta(text),
            Ev::Reasoning { text } => StreamEvent::ReasoningDelta(text),
            Ev::ToolCallStart { id, name } => StreamEvent::ToolCallStart { id, name },
            Ev::ToolCallArgs { id, json } => StreamEvent::ToolCallArgsDelta {
                id,
                json_fragment: json,
            },
            Ev::Usage {
                input,
                output,
                cached,
                cache_write,
            } => StreamEvent::Usage(Usage {
                input_tokens: input,
                output_tokens: output,
                cached_tokens: cached,
                cache_write_tokens: cache_write,
            }),
            Ev::Done { stop } => StreamEvent::Done {
                stop: match stop.as_str() {
                    "end_turn" => StopReason::EndTurn,
                    "tool_use" => StopReason::ToolUse,
                    "max_tokens" => StopReason::MaxTokens,
                    other => StopReason::Other(other.trim_start_matches("other:").to_string()),
                },
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Accumulator, MockProvider, MockReply};

    fn request(text: &str, session: &str) -> ChatRequest {
        ChatRequest {
            model: "m".into(),
            messages: vec![ChatMessage::user(text)],
            tools: vec![],
            max_tokens: None,
            thinking: None,
            session_id: Some(session.into()),
        }
    }

    async fn call(provider: &dyn Provider, request: ChatRequest) -> Accumulator {
        let mut stream = provider
            .stream(request, CancellationToken::new())
            .await
            .unwrap();
        let mut acc = Accumulator::default();
        while let Some(event) = stream.next().await {
            acc.push(&event.unwrap());
        }
        acc
    }

    #[tokio::test]
    async fn a_second_identical_run_is_replayed_for_free() {
        let dir = tempfile::tempdir().unwrap();
        let mock = Arc::new(MockProvider::scripted([
            MockReply::tool_calls("看看", &[("c1", "read", r#"{"path":"a"}"#)]),
            MockReply::text("第二次"),
        ]));
        let cassettes = Arc::new(Cassettes::new(dir.path(), CassetteMode::Replay));
        let provider = cassettes.wrap(mock.clone(), &[]);

        let first = call(provider.as_ref(), request("你好", "s1")).await;
        assert!(first.usage.unwrap().output_tokens > 0);
        // 换了会话也命中；用量清零，模型没再被调用。
        let again = call(provider.as_ref(), request("你好", "s2")).await;
        assert_eq!(again.tool_calls, first.tool_calls);
        assert_eq!(again.text, first.text);
        assert_eq!(again.usage, Some(Usage::default()));
        assert_eq!(mock.requests().len(), 1);

        // 请求不同就真的调用。
        let other = call(provider.as_ref(), request("别的", "s1")).await;
        assert_eq!(other.text, "第二次");
        assert_eq!(mock.requests().len(), 2);

        let stats = Cassettes::stats(dir.path()).unwrap();
        assert_eq!(
            stats,
            CassetteStats {
                recorded: 2,
                hits: 1,
                misses: 2
            }
        );
    }

    #[tokio::test]
    async fn a_replay_of_a_reply_without_usage_still_reports_zero_usage() {
        let dir = tempfile::tempdir().unwrap();
        let mock = Arc::new(MockProvider::scripted([MockReply::Events(vec![
            StreamEvent::TextDelta("好".into()),
            StreamEvent::Done {
                stop: crate::StopReason::EndTurn,
            },
        ])]));
        let cassettes = Arc::new(Cassettes::new(dir.path(), CassetteMode::Replay));
        let provider = cassettes.wrap(mock.clone(), &[]);

        let first = call(provider.as_ref(), request("你好", "s1")).await;
        assert_eq!(first.usage, None);
        let again = call(provider.as_ref(), request("你好", "s2")).await;
        assert_eq!(again.text, "好");
        assert_eq!(again.usage, Some(Usage::default()));
        assert!(again.stop.is_some());
        assert_eq!(mock.requests().len(), 1);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let hash_dir = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap().path())
                .find(|p| p.is_dir())
                .unwrap();
            let tape = std::fs::read_dir(&hash_dir)
                .unwrap()
                .next()
                .unwrap()
                .unwrap();
            for path in [hash_dir.clone(), tape.path(), dir.path().join(HITS_LOG)] {
                let mode = std::fs::metadata(&path).unwrap().permissions().mode();
                assert_eq!(mode & 0o077, 0, "{} 别人能读", path.display());
            }
        }
    }

    #[tokio::test]
    async fn paths_and_random_ids_are_normalized_and_put_back_on_replay() {
        let dir = tempfile::tempdir().unwrap();
        let first_id = format!("tsk_{}", "a".repeat(32));
        let second_id = format!("tsk_{}", "b".repeat(32));
        let mock = Arc::new(MockProvider::scripted([MockReply::tool_calls(
            "看 /run/one/a.txt",
            &[("c1", "read", &format!(r#"{{"task":"{first_id}"}}"#))],
        )]));
        let cassettes = Arc::new(Cassettes::new(dir.path(), CassetteMode::Replay));
        let ask = |root: &str, id: &str| request(&format!("在 {root} 里做 {id}"), "s");

        let first = cassettes.wrap(mock.clone(), &[PathBuf::from("/run/one")]);
        call(first.as_ref(), ask("/run/one", &first_id)).await;

        // Windows 的规范化路径带 `\\?\`，提示词里写的是去掉前缀的样子。
        let second = cassettes.wrap(mock.clone(), &[PathBuf::from(r"\\?\C:\run\two")]);
        let again = call(second.as_ref(), ask(r"C:\run\two", &second_id)).await;
        assert_eq!(mock.requests().len(), 1);
        assert_eq!(again.text, r"看 C:\run\two/a.txt");
        assert_eq!(
            again.tool_calls[0].arguments,
            format!(r#"{{"task":"{second_id}"}}"#)
        );

        // 在 Linux 上录的工具参数里有路径，在 Windows 上放：换回去的路径在 JSON 里要转义。
        let path_mock = Arc::new(MockProvider::scripted([MockReply::tool_calls(
            "",
            &[("c2", "read", r#"{"path":"/run/one/a.txt"}"#)],
        )]));
        let linux = cassettes.wrap(path_mock.clone(), &[PathBuf::from("/run/one")]);
        call(linux.as_ref(), ask("/run/one", "读")).await;
        let windows = cassettes.wrap(path_mock.clone(), &[PathBuf::from(r"\\?\C:\run\two")]);
        let again = call(windows.as_ref(), ask(r"C:\run\two", "读")).await;
        assert_eq!(path_mock.requests().len(), 1);
        let args: Value = serde_json::from_str(&again.tool_calls[0].arguments).unwrap();
        assert_eq!(args["path"], r"C:\run\two/a.txt");

        // 数据目录写成相对路径时，提示词里是绝对路径。
        let third = cassettes.wrap(mock.clone(), &[PathBuf::from("rel/three")]);
        let absolute = std::path::absolute("rel/three")
            .unwrap()
            .display()
            .to_string();
        let again = call(third.as_ref(), ask(&absolute, &second_id)).await;
        assert_eq!(mock.requests().len(), 1);
        assert_eq!(again.text, format!("看 {absolute}/a.txt"));
    }

    #[tokio::test]
    async fn record_mode_always_calls_the_model_and_failed_replies_are_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mock = Arc::new(MockProvider::scripted([
            MockReply::FailAfter(
                vec![StreamEvent::TextDelta("半".into())],
                LlmError::Network("断了".into()),
            ),
            MockReply::text("好"),
            MockReply::text("又一次"),
        ]));
        let cassettes = Arc::new(Cassettes::new(dir.path(), CassetteMode::Record));
        let provider = cassettes.wrap(mock.clone(), &[]);

        let mut stream = provider
            .stream(request("你好", "s"), CancellationToken::new())
            .await
            .unwrap();
        while stream.next().await.is_some() {}
        assert_eq!(Cassettes::stats(dir.path()).unwrap().recorded, 0);

        call(provider.as_ref(), request("你好", "s")).await;
        let again = call(provider.as_ref(), request("你好", "s")).await;
        assert_eq!(again.text, "又一次");
        assert_eq!(mock.requests().len(), 3);
        assert_eq!(Cassettes::stats(dir.path()).unwrap().recorded, 1);
    }
}
