//! 节点轨迹（04 第 5 节）：每个节点一个 JSONL 文件，第一行是头；写进文件前先隐去像密钥的串。

use crate::{now_ms, Engine, EngineError, Result};
use regex::{Captures, Regex};
use sa_protocol::{FailureCode, MessageId, Node, NodeId, RoomId, TaskId};
use sa_store::nodes;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

pub const REDACTED: &str = "[已隐去]";
/// 工具输出超过这么多字时只留头尾各一段，完整内容等产物库（P3-2）接入后用句柄引用。
const OUTPUT_EDGE_CHARS: usize = 2000;
const DEFAULT_SEARCH_LIMIT: u32 = 200;
const MAX_SEARCH_LIMIT: u32 = 2000;
const MAX_SEARCH_NODES: u32 = 500;
/// 对话轮次的轨迹放在轨迹目录的这个子目录下：`rooms/<房间>/<消息>.jsonl`。
pub(crate) const ROOM_TRACES: &str = "rooms";
/// 工具调用标题最多留多少字。
const TITLE_CHARS: usize = 200;

/// 一次对话轮次的轨迹放在哪。
pub fn room_trace_path(traces: &Path, room: &RoomId, message: &MessageId) -> PathBuf {
    traces
        .join(ROOM_TRACES)
        .join(room.as_str())
        .join(format!("{}.jsonl", message.as_str()))
}

fn key_patterns() -> &'static [(Regex, bool)] {
    static PATTERNS: OnceLock<Vec<(Regex, bool)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        // 第二项为 true 时保留第一个捕获组（例如 `Bearer `、`api_key=`），只隐去后面的值。
        [
            (r"\b(?:sk|pk|rk)[-_][A-Za-z0-9_\-]{16,}", false),
            (r"\bgh[pousr]_[A-Za-z0-9]{20,}", false),
            (r"\bgithub_pat_[A-Za-z0-9_]{20,}", false),
            (r"\bglpat-[A-Za-z0-9_\-]{20,}", false),
            (r"\bxox[abprs]-[A-Za-z0-9\-]{10,}", false),
            (r"\bAKIA[0-9A-Z]{16}\b", false),
            (r"\bAIza[0-9A-Za-z_\-]{30,}", false),
            (r"\b\d{8,10}:[A-Za-z0-9_\-]{30,}", false),
            (r"(?i)(bearer\s+)[A-Za-z0-9._~+/\-]{16,}=*", true),
            (
                r#"(?i)((?:api[_-]?key|access[_-]?token|auth[_-]?token|token|secret|password|passwd)["']?\s*[:=]\s*["']?)[^\s"',;&]{8,}"#,
                true,
            ),
        ]
        .into_iter()
        .map(|(re, keep)| (Regex::new(re).expect("轨迹密钥正则"), keep))
        .collect()
    })
}

fn random_run() -> &'static Regex {
    static RUN: OnceLock<Regex> = OnceLock::new();
    RUN.get_or_init(|| Regex::new(r"[A-Za-z0-9+_\-]{32,}={0,2}").expect("轨迹随机串正则"))
}

/// 大小写字母和数字都有的长串像随机生成的密钥；纯十六进制（提交号、哈希）不算。
fn looks_random(run: &str) -> bool {
    let body = run.trim_end_matches('=');
    let hex = body.chars().all(|c| c.is_ascii_hexdigit());
    !hex && body.chars().any(|c| c.is_ascii_uppercase())
        && body.chars().any(|c| c.is_ascii_lowercase())
        && body.chars().any(|c| c.is_ascii_digit())
}

/// 隐去文本里像密钥的部分（06 第 3 节：常见前缀、长随机串）。
pub fn redact_secrets(text: &str) -> String {
    let mut out = text.to_string();
    for (re, keep) in key_patterns() {
        if re.is_match(&out) {
            out = re
                .replace_all(&out, |c: &Captures| {
                    if *keep {
                        format!("{}{REDACTED}", &c[1])
                    } else {
                        REDACTED.to_string()
                    }
                })
                .into_owned();
        }
    }
    random_run()
        .replace_all(&out, |c: &Captures| {
            if looks_random(&c[0]) {
                REDACTED.to_string()
            } else {
                c[0].to_string()
            }
        })
        .into_owned()
}

/// 键名像凭据（`password`、`api_key`、`authorization`……）的字段，值整个隐去。
fn credential_key(key: &str) -> bool {
    let key: String = key
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    [
        "password",
        "passwd",
        "passphrase",
        "secret",
        "token",
        "apikey",
        "accesskey",
        "privatekey",
        "authorization",
        "cookie",
        "credential",
        "credentials",
    ]
    .iter()
    .any(|k| key.ends_with(k))
}

/// 把 JSON 里所有字符串（包括键名）都过一遍 [`redact_secrets`]；凭据字段的值整个隐去。
pub fn redact_value(value: &mut Value) {
    match value {
        Value::String(s) => *s = redact_secrets(s),
        Value::Array(items) => items.iter_mut().for_each(redact_value),
        Value::Object(map) => {
            let old = std::mem::take(map);
            for (k, mut v) in old {
                if credential_key(&k) && matches!(v, Value::String(_) | Value::Number(_)) {
                    v = Value::String(REDACTED.into());
                }
                redact_value(&mut v);
                map.insert(redact_secrets(&k), v);
            }
        }
        _ => {}
    }
}

/// 短输出原样放；长输出只留头尾。
fn clip_output(text: &str) -> Value {
    let count = text.chars().count();
    if count <= OUTPUT_EDGE_CHARS * 2 {
        return json!({ "text": text });
    }
    let head: String = text.chars().take(OUTPUT_EDGE_CHARS).collect();
    let tail: String = text.chars().skip(count - OUTPUT_EDGE_CHARS).collect();
    json!({ "head": head, "tail": tail, "chars": count })
}

fn object(fields: Value) -> Map<String, Value> {
    match fields {
        Value::Object(map) => map,
        Value::Null => Map::new(),
        other => Map::from_iter([("value".to_string(), other)]),
    }
}

/// 一个节点运行期间的轨迹，结束时一次写成文件。
pub struct TraceRecorder {
    records: Mutex<Vec<Value>>,
    /// 开始了还没结束的工具调用：调用编号 →（工具、标题、参数、开始时刻）。
    pending: Mutex<HashMap<String, (String, String, Value, Instant)>>,
}

impl TraceRecorder {
    pub fn new(header: Value) -> Self {
        let mut map = object(header);
        map.insert("type".into(), "header".into());
        map.entry("started_at").or_insert_with(|| now_ms().into());
        let mut header = Value::Object(map);
        redact_value(&mut header);
        Self {
            records: Mutex::new(vec![header]),
            pending: Mutex::default(),
        }
    }

    /// 往头里补字段（例如这一轮用的模型、结束时的结果）。
    pub fn annotate(&self, fields: Value) {
        let mut fields = Value::Object(object(fields));
        redact_value(&mut fields);
        let mut records = self.records.lock().unwrap();
        if let (Some(Value::Object(header)), Value::Object(mut extra)) =
            (records.first_mut(), fields)
        {
            header.append(&mut extra);
        }
    }

    /// 记下这一轮收到的一段话；`steer` 为真表示是说到一半时插进来的。
    pub fn input(&self, text: &str, steer: bool) {
        self.push(
            "input",
            json!({ "steer": steer, "content": clip_output(&redact_secrets(text)) }),
        );
    }

    /// 已经结束的工具调用有几次。
    pub fn tool_calls(&self) -> usize {
        self.records
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.get("type").and_then(Value::as_str) == Some("tool_call"))
            .count()
    }

    pub fn push(&self, kind: &str, fields: Value) {
        let mut map = object(fields);
        let mut records = self.records.lock().unwrap();
        let mut record = Map::new();
        record.insert("type".into(), kind.into());
        record.insert("i".into(), records.len().into());
        record.insert("at".into(), now_ms().into());
        record.append(&mut map);
        let mut record = Value::Object(record);
        redact_value(&mut record);
        records.push(record);
    }

    pub fn tool_started(&self, call_id: &str, tool: &str, arguments: &str) {
        self.tool_started_titled(call_id, tool, "", arguments);
    }

    /// 带上给人看的标题：外部 harness 的步骤常常只有标题（「运行 cargo test」），没有参数。
    pub fn tool_started_titled(&self, call_id: &str, tool: &str, title: &str, arguments: &str) {
        let input = serde_json::from_str::<Value>(arguments)
            .unwrap_or_else(|_| Value::String(arguments.to_string()));
        self.pending.lock().unwrap().insert(
            call_id.to_string(),
            (tool.to_string(), title.to_string(), input, Instant::now()),
        );
    }

    /// `state` 用 `ok` / `error` / `cancelled`。
    pub fn tool_finished(&self, call_id: &str, state: &str, output: &str) {
        let Some((tool, title, input, started)) = self.pending.lock().unwrap().remove(call_id)
        else {
            return;
        };
        let mut fields = json!({
            "id": call_id,
            "tool": tool,
            "input": input,
            "state": state,
            "output": clip_output(output),
            "artifact": Self::archived_artifact(output),
            "ms": started.elapsed().as_millis() as u64,
        });
        if !title.is_empty() {
            // 先隐去再截短：截断可能把密钥切成认不出来的半截。
            fields["title"] =
                Value::String(redact_secrets(&title).chars().take(TITLE_CHARS).collect());
        }
        self.push("tool_call", fields);
    }

    /// 工具结果被归档进产物库时，摘要末尾写着句柄（见 `sa_tools::pack_artifact`）。
    fn archived_artifact(output: &str) -> Option<String> {
        let start = output.rfind("[产物 a_")? + "[产物 ".len();
        let id: String = output[start..].chars().take(66).collect();
        (id.len() == 66 && id[2..].bytes().all(|b| b.is_ascii_hexdigit())).then_some(id)
    }

    /// 节点结束时还没收到结果的工具调用记成取消。
    pub fn settle(&self) {
        let ids: Vec<String> = self.pending.lock().unwrap().keys().cloned().collect();
        for id in ids {
            self.tool_finished(&id, "cancelled", "");
        }
    }

    pub fn records(&self) -> Vec<Value> {
        self.records.lock().unwrap().clone()
    }

    /// 写成 JSONL：先写临时文件再改名，读的人不会看到半个文件。
    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("jsonl.tmp");
        {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create(true).truncate(true);
            // 轨迹里有工具的输入输出，只给当前用户读写。
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = std::io::BufWriter::new(options.open(&tmp)?);
            for record in self.records.lock().unwrap().iter() {
                serde_json::to_writer(&mut file, record)?;
                file.write_all(b"\n")?;
            }
            file.flush()?;
        }
        std::fs::rename(&tmp, path)
    }
}

/// 读一份轨迹；坏掉的行跳过。
pub fn read_trace(path: &Path) -> std::io::Result<Vec<Value>> {
    let text = std::fs::read_to_string(path)?;
    Ok(text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect())
}

/// 在节点结束后补一条记录（例如你打回时写的理由）。
pub fn append_trace(path: &Path, kind: &str, fields: Value) -> std::io::Result<()> {
    let count = read_trace(path)?.len();
    let mut record = Map::new();
    record.insert("type".into(), kind.into());
    record.insert("i".into(), count.into());
    record.insert("at".into(), now_ms().into());
    record.append(&mut object(fields));
    let mut record = Value::Object(record);
    redact_value(&mut record);
    let mut file = std::fs::OpenOptions::new().append(true).open(path)?;
    serde_json::to_writer(&mut file, &record)?;
    file.write_all(b"\n")
}

/// `sa trace grep`、`/api/trace/search` 和 `host/trace/query` 的条件。
#[derive(Debug, Clone, Default)]
pub struct TraceQuery {
    pub node: Option<NodeId>,
    pub task: Option<TaskId>,
    pub code: Option<FailureCode>,
    pub since_ms: Option<i64>,
    /// 只要原文里含这段字的记录；不给时每个节点只返回头和结论。
    pub text: Option<String>,
    pub limit: Option<u32>,
    /// 只看这个房间的（节点按它所属任务的房间算）。
    pub room: Option<RoomId>,
    /// 只看这个 harness 跑的，例如 `builtin`、`claude_code`、`codex`。
    pub harness: Option<String>,
    /// 也查对话轮次的轨迹。给了节点、任务或失败签名时不查：对话轮次不属于任务，也没有失败签名。
    pub chats: bool,
}

/// 轨迹从哪来：任务节点，或者房间里的一次对话轮次。
enum Source {
    Node(Box<Node>),
    Chat(PathBuf),
}

/// 轨迹头里写的 harness；以前的节点轨迹没写，都是内置的。
fn header_harness(header: &Value) -> &str {
    header
        .get("harness")
        .and_then(Value::as_str)
        .unwrap_or("builtin")
}

/// 最近写的对话轮次轨迹（按文件修改时间，新的在前），每个带上修改时间（毫秒）。
fn chat_traces(dir: &Path, room: Option<&RoomId>, since_ms: Option<i64>) -> Vec<(i64, PathBuf)> {
    let root = dir.join(ROOM_TRACES);
    let rooms: Vec<PathBuf> = match room {
        // 房间编号拼进路径：只认字母、数字、`_`、`-`，别的一律当查无此房间。
        Some(room)
            if room.as_str().is_empty()
                || !room
                    .as_str()
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') =>
        {
            return vec![]
        }
        Some(room) => vec![root.join(room.as_str())],
        None => std::fs::read_dir(&root)
            .map(|entries| entries.flatten().map(|e| e.path()).collect())
            .unwrap_or_default(),
    };
    let mut files = Vec::new();
    for room_dir in rooms {
        let Ok(entries) = std::fs::read_dir(&room_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let modified = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64);
            // 文件在这一轮结束时才写：改的时间比开始时间早，就一定比要的时间早。
            if since_ms.is_some_and(|s| modified < s) {
                continue;
            }
            files.push((modified, path));
        }
    }
    files.sort_by(|a, b| b.cmp(a));
    files.truncate(MAX_SEARCH_NODES as usize);
    files
}

fn read_node_trace(node: &Node) -> Result<Vec<Value>> {
    if node.trajectory_path.is_empty() {
        return Err(EngineError::NotFound("这个节点没有轨迹".into()));
    }
    read_trace(Path::new(&node.trajectory_path))
        .map_err(|e| EngineError::NotFound(format!("轨迹文件读不了：{e}")))
}

impl Engine {
    /// 一个节点的完整轨迹。
    pub fn node_trace(&self, id: &NodeId) -> Result<Vec<Value>> {
        read_node_trace(&self.get_node(id)?)
    }

    /// 轨迹目录。对话轮次的轨迹从这里找；没设时只查任务节点的。
    pub fn use_traces(&self, dir: PathBuf) {
        *self.traces.lock().unwrap() = Some(dir);
    }

    /// 按节点、任务、失败签名、房间、harness、时间和文字查轨迹。
    /// 每条结果带上所属节点（`node`），对话轮次的带上房间和消息（`room`、`message`）。
    pub fn search_traces(&self, query: &TraceQuery) -> Result<Vec<Value>> {
        let limit = query
            .limit
            .unwrap_or(DEFAULT_SEARCH_LIMIT)
            .clamp(1, MAX_SEARCH_LIMIT) as usize;
        let nodes = match &query.node {
            Some(id) => {
                let node = self.get_node(id)?;
                let in_task = query
                    .task
                    .as_ref()
                    .is_none_or(|t| node.task_id.as_ref() == Some(t));
                let in_time = query.since_ms.is_none_or(|s| node.started_at >= s);
                if in_task && in_time {
                    vec![node]
                } else {
                    vec![]
                }
            }
            None => self.store.read(|conn| {
                nodes::list_traced(conn, query.task.as_ref(), query.since_ms, MAX_SEARCH_NODES)
            })?,
        };
        let mut candidates: Vec<(i64, Source)> = nodes
            .into_iter()
            .map(|node| (node.started_at, Source::Node(Box::new(node))))
            .collect();
        let chats =
            query.chats && query.node.is_none() && query.task.is_none() && query.code.is_none();
        if let Some(dir) = self.traces.lock().unwrap().clone().filter(|_| chats) {
            candidates.extend(
                chat_traces(&dir, query.room.as_ref(), query.since_ms)
                    .into_iter()
                    .map(|(at, path)| (at, Source::Chat(path))),
            );
            candidates.sort_by_key(|c| std::cmp::Reverse(c.0));
        }
        let text = query
            .text
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty());
        // 记录按 JSON 比较，里面的引号和反斜杠是转义过的；查询也按转义后的样子再比一次。
        let escaped = text.map(|t| {
            let quoted = Value::from(t).to_string();
            quoted[1..quoted.len() - 1].to_string()
        });
        let mut items = Vec::new();
        for (_, source) in candidates {
            let (records, tags) = match source {
                Source::Node(node) => {
                    if node.trajectory_path.is_empty()
                        || query
                            .code
                            .is_some_and(|code| !node.signatures.iter().any(|s| s.code == code))
                    {
                        continue;
                    }
                    let Ok(records) = read_node_trace(&node) else {
                        continue;
                    };
                    (records, json!({ "node": node.id.to_string() }))
                }
                Source::Chat(path) => {
                    let Ok(records) = read_trace(&path) else {
                        continue;
                    };
                    let header = records.first().cloned().unwrap_or_default();
                    // 对话轮次的头一定写了开始时间；按它再筛一次，修改时间只是粗筛。
                    let started = header.get("started_at").and_then(Value::as_i64);
                    if query
                        .since_ms
                        .is_some_and(|s| started.is_none_or(|at| at < s))
                    {
                        continue;
                    }
                    let tags = json!({ "room": header["room"], "message": header["message"] });
                    (records, tags)
                }
            };
            let header = records.first().cloned().unwrap_or_default();
            if query.room.as_ref().is_some_and(|room| {
                header.get("room").and_then(Value::as_str) != Some(room.as_str())
            }) || query
                .harness
                .as_deref()
                .is_some_and(|h| header_harness(&header) != h)
            {
                continue;
            }
            // 晚到的停止会在末尾补一条对账后的结论：摘要只给最后那条。
            let last_verdict = records
                .iter()
                .rposition(|r| r.get("type").and_then(Value::as_str) == Some("verdict"));
            for (i, record) in records.into_iter().enumerate() {
                let keep = match text {
                    Some(t) => {
                        let line = record.to_string();
                        line.contains(t) || escaped.as_deref().is_some_and(|e| line.contains(e))
                    }
                    None => {
                        record.get("type").and_then(Value::as_str) == Some("header")
                            || Some(i) == last_verdict
                    }
                };
                if !keep {
                    continue;
                }
                let mut map = object(record);
                map.append(&mut object(tags.clone()));
                items.push(Value::Object(map));
                if items.len() >= limit {
                    return Ok(items);
                }
            }
        }
        Ok(items)
    }

    /// 给任务最近一个有轨迹的节点补一条记录。没有就什么也不做。
    pub fn append_task_trace(&self, task: &TaskId, kind: &str, fields: Value) {
        let node = self
            .store
            .read(|conn| nodes::list_traced(conn, Some(task), None, 1))
            .ok()
            .and_then(|mut n| n.pop());
        if let Some(node) = node {
            if let Err(error) = append_trace(Path::new(&node.trajectory_path), kind, fields) {
                tracing::warn!(task = %task, "轨迹没补上：{error}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_key_shapes_are_hidden() {
        let text = "export OPENAI_API_KEY=sk-test-abcdefghijklmnopqrstuvwxyz0123 && \
                    curl -H 'Authorization: Bearer abcDEF1234567890xyzXYZ' \
                    ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 token: hunter2hunter2 \
                    aZ3kP9qL2mX8vB7nC6xV5zA4sD1fG0hJkLmN";
        let out = redact_secrets(text);
        for secret in [
            "sk-test-abcdefghijklmnopqrstuvwxyz0123",
            "abcDEF1234567890xyzXYZ",
            "ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789",
            "hunter2hunter2",
            "aZ3kP9qL2mX8vB7nC6xV5zA4sD1fG0hJkLmN",
        ] {
            assert!(!out.contains(secret), "{secret} 没隐去：{out}");
        }
        assert!(out.contains("Bearer [已隐去]"), "{out}");
    }

    #[test]
    fn credential_fields_are_hidden_but_token_counts_kept() {
        let mut value = json!({
            "user": "me",
            "password": "pw",
            "db": { "API-Key": 1234, "authToken": "x" },
            "input_tokens": 50,
        });
        redact_value(&mut value);
        assert_eq!(value["user"], "me");
        assert_eq!(value["password"], REDACTED);
        assert_eq!(value["db"]["API-Key"], REDACTED);
        assert_eq!(value["db"]["authToken"], REDACTED);
        assert_eq!(value["input_tokens"], 50);
    }

    #[test]
    fn archived_results_record_their_artifact_handle() {
        let id = format!("a_{}", "0f".repeat(32));
        let output = format!("开头\n…\n[产物 {id}：完整结果共 9 行、99 字节，没有放进上下文。]");
        assert_eq!(TraceRecorder::archived_artifact(&output), Some(id));
        assert_eq!(TraceRecorder::archived_artifact("[产物 a_xyz]"), None);
        assert_eq!(TraceRecorder::archived_artifact("普通结果"), None);
    }

    #[test]
    fn ordinary_text_is_kept() {
        let text = "cargo test -p sa-engine; commit 0123456789abcdef0123456789abcdef01234567 \
                    crates/sa-orchestrator/tests/plugin_hooks.rs";
        assert_eq!(redact_secrets(text), text);
    }

    #[test]
    fn recorder_redacts_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t").join("n.jsonl");
        let trace = TraceRecorder::new(json!({ "node": "n_1" }));
        trace.tool_started(
            "c1",
            "shell",
            r#"{"command":"echo sk-live-0123456789abcdefghij"}"#,
        );
        trace.tool_finished("c1", "ok", &"x".repeat(10_000));
        trace.tool_started("c2", "shell", "{}");
        trace.settle();
        trace.write(&path).unwrap();
        append_trace(
            &path,
            "feedback",
            json!({ "kind": "reject", "text": "重做" }),
        )
        .unwrap();

        let records = read_trace(&path).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("sk-live-0123456789abcdefghij"));
        assert_eq!(records[0]["type"], "header");
        assert_eq!(records[1]["tool"], "shell");
        assert_eq!(records[1]["output"]["chars"], 10_000);
        assert_eq!(records[2]["state"], "cancelled");
        assert_eq!(records[3]["type"], "feedback");
        assert_eq!(records[3]["i"], 3);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    fn chat_trace(dir: &Path, room: &str, message: &str, harness: &str, said: &str) {
        let trace = TraceRecorder::new(json!({
            "room": room,
            "message": message,
            "harness": harness,
        }));
        trace.push("input", json!({ "text": said }));
        trace.annotate(json!({ "outcome": "complete", "model": "m" }));
        trace
            .write(&room_trace_path(
                dir,
                &RoomId::from(room.to_string()),
                &MessageId::from(message.to_string()),
            ))
            .unwrap();
    }

    #[test]
    fn chat_traces_are_found_by_room_and_harness() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Engine::new(sa_store::Store::open_in_memory().unwrap()).unwrap();
        chat_trace(dir.path(), "r_a", "m_1", "builtin", "读一下说明");
        chat_trace(dir.path(), "r_b", "m_2", "claude_code", "跑一下测试");
        let search = |query: TraceQuery| engine.search_traces(&query).unwrap();
        let all = TraceQuery {
            chats: true,
            ..Default::default()
        };
        // 没设轨迹目录时只查节点。
        assert!(search(all.clone()).is_empty());
        engine.use_traces(dir.path().to_path_buf());

        let headers = search(all.clone());
        assert_eq!(headers.len(), 2, "{headers:?}");
        assert!(headers.iter().all(|r| r["type"] == "header"));
        let header = headers.iter().find(|r| r["message"] == "m_1").unwrap();
        assert_eq!(header["room"], "r_a");
        assert_eq!(header["model"], "m");
        assert_eq!(header["outcome"], "complete");

        let codex = search(TraceQuery {
            harness: Some("claude_code".into()),
            ..all.clone()
        });
        assert_eq!(codex.len(), 1);
        assert_eq!(codex[0]["message"], "m_2");
        let in_room = search(TraceQuery {
            room: Some(RoomId::from("r_a".to_string())),
            text: Some("说明".into()),
            ..all.clone()
        });
        assert_eq!(in_room.len(), 1);
        assert_eq!(in_room[0]["type"], "input");
        assert_eq!(in_room[0]["room"], "r_a");
        // 房间编号不能拿来走出轨迹目录。
        assert!(search(TraceQuery {
            room: Some(RoomId::from("../rooms/r_a".to_string())),
            ..all.clone()
        })
        .is_empty());
        // 不要对话轮次的（插件查轨迹）、或者按任务查的，都不给。
        assert!(search(TraceQuery::default()).is_empty());
        assert!(search(TraceQuery {
            task: Some(TaskId::from("t_1".to_string())),
            ..all
        })
        .is_empty());
    }
}
