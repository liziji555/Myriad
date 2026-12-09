//! 节点轨迹（04 第 5 节）：每个节点一个 JSONL 文件，第一行是头；写进文件前先隐去像密钥的串。

use crate::{now_ms, Engine, EngineError, Result};
use regex::{Captures, Regex};
use sa_protocol::{FailureCode, Node, NodeId, TaskId};
use sa_store::nodes;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

pub const REDACTED: &str = "[已隐去]";
/// 工具输出超过这么多字时只留头尾各一段，完整内容等产物库（P3-2）接入后用句柄引用。
const OUTPUT_EDGE_CHARS: usize = 2000;
const DEFAULT_SEARCH_LIMIT: u32 = 200;
const MAX_SEARCH_LIMIT: u32 = 2000;
const MAX_SEARCH_NODES: u32 = 500;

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
    /// 开始了还没结束的工具调用：调用编号 →（工具、参数、开始时刻）。
    pending: Mutex<HashMap<String, (String, Value, Instant)>>,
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
        let input = serde_json::from_str::<Value>(arguments)
            .unwrap_or_else(|_| Value::String(arguments.to_string()));
        self.pending.lock().unwrap().insert(
            call_id.to_string(),
            (tool.to_string(), input, Instant::now()),
        );
    }

    /// `state` 用 `ok` / `error` / `cancelled`。
    pub fn tool_finished(&self, call_id: &str, state: &str, output: &str) {
        let Some((tool, input, started)) = self.pending.lock().unwrap().remove(call_id) else {
            return;
        };
        self.push(
            "tool_call",
            json!({
                "id": call_id,
                "tool": tool,
                "input": input,
                "state": state,
                "output": clip_output(output),
                "artifact": Self::archived_artifact(output),
                "ms": started.elapsed().as_millis() as u64,
            }),
        );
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

    /// 按节点、任务、失败签名、时间和文字查轨迹；每条结果带上所属节点。
    pub fn search_traces(&self, query: &TraceQuery) -> Result<Vec<Value>> {
        let limit = query
            .limit
            .unwrap_or(DEFAULT_SEARCH_LIMIT)
            .clamp(1, MAX_SEARCH_LIMIT) as usize;
        let candidates = match &query.node {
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
        for node in candidates {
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
                map.insert("node".into(), node.id.to_string().into());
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
}
