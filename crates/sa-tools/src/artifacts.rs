//! 产物库：大块内容按 SHA-256 内容寻址存成文件（04 第 2 节），写过就不改。
//!
//! 工具结果超过上限时，全文进产物库，模型拿到的是「开头和结尾各 40 行 + 句柄 + 一行统计」（01 第 7 节），
//! 要看别的部分用 [`ArtifactReadTool`] 按行号或关键字取。

use crate::{parse_input, Permission, Tool, ToolCtx, ToolError, ToolResult};
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 摘要里开头、结尾各留多少行。
pub const PACK_EDGE_LINES: usize = 40;
/// 有产物库时，一条命令的每路输出最多留这么多字节，再多的丢掉中间。
pub const MAX_ARCHIVED_STREAM_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    pub id: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactSlice {
    pub bytes: Vec<u8>,
    pub total: u64,
    pub eof: bool,
}

#[derive(Debug, Clone)]
pub struct ArtifactStore {
    root: PathBuf,
}

impl ArtifactStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 存一份内容，返回句柄。同样的内容只存一次。
    pub fn put(&self, bytes: &[u8]) -> std::io::Result<Artifact> {
        let hex = hex::encode(Sha256::digest(bytes));
        let artifact = Artifact {
            id: format!("a_{hex}"),
            size: bytes.len() as u64,
        };
        let path = self.path_of(&hex);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() == artifact.size) {
            return Ok(artifact);
        }
        let dir = path.parent().expect("产物路径总有上级目录");
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(dir)?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let tmp = dir.join(format!(".{}-{stamp}.tmp", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        // 产物里是工具的输出，可能有文件内容，只给当前用户读写。
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let written = options
            .open(&tmp)
            .and_then(|mut file| file.write_all(bytes));
        if let Err(error) = written.and_then(|()| std::fs::rename(&tmp, &path)) {
            let _ = std::fs::remove_file(&tmp);
            return Err(error);
        }
        Ok(artifact)
    }

    /// 句柄对应的文件。句柄不是 `a_` 加 64 位小写十六进制就是 `None`，拼不出产物库外面的路径。
    pub fn locate(&self, id: &str) -> Option<PathBuf> {
        let hex = id.strip_prefix("a_")?;
        let valid = hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        valid.then(|| self.path_of(hex))
    }

    /// 从 `offset` 字节起读最多 `limit` 字节。
    pub fn read(&self, id: &str, offset: u64, limit: usize) -> std::io::Result<ArtifactSlice> {
        let mut file = self.open(id)?;
        let total = file.metadata()?.len();
        let start = offset.min(total);
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.take(limit as u64).read_to_end(&mut bytes)?;
        let eof = start + bytes.len() as u64 >= total;
        Ok(ArtifactSlice { bytes, total, eof })
    }

    fn open(&self, id: &str) -> std::io::Result<std::fs::File> {
        let path = self.locate(id).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("{id} 不是产物句柄"),
            )
        })?;
        std::fs::File::open(path)
    }

    fn path_of(&self, hex: &str) -> PathBuf {
        self.root.join(&hex[..2]).join(&hex[2..])
    }
}

/// 给模型看的摘要：开头和结尾各 [`PACK_EDGE_LINES`] 行（每段再按字数截一次，防止一行就很长），加句柄和统计。
pub fn pack(text: &str, artifact: &Artifact, max_chars: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    let edge = (max_chars / 2).max(200);
    let head_end = total.min(PACK_EDGE_LINES);
    let tail_start = total.saturating_sub(PACK_EDGE_LINES).max(head_end);
    if tail_start == head_end && tail_start == total {
        // 行数少但每行很长：开头结尾各留一截，免得结尾整段丢掉。
        let mut out = clip_middle(text, edge);
        out.push_str(&footer(artifact, total));
        return out;
    }
    let mut out = clip_chars(&lines[..head_end].join("\n"), edge, false);
    if tail_start > head_end {
        out.push_str(&format!("\n…（中间省略了 {} 行）…", tail_start - head_end));
    }
    if tail_start < total {
        out.push('\n');
        out.push_str(&clip_chars(&lines[tail_start..].join("\n"), edge, true));
    }
    out.push_str(&footer(artifact, total));
    out
}

fn footer(artifact: &Artifact, total: usize) -> String {
    format!(
        "\n\n[产物 {}：完整结果共 {total} 行、{} 字节，没有放进上下文。要看别的部分，用 artifact_read 按行号或关键字取。]",
        artifact.id, artifact.size
    )
}

fn clip_middle(text: &str, edge: usize) -> String {
    let count = text.chars().count();
    if count <= edge * 2 {
        return text.to_string();
    }
    let head: String = text.chars().take(edge).collect();
    let tail: String = text.chars().skip(count - edge).collect();
    format!("{head}\n…（中间省略了 {} 字）…\n{tail}", count - edge * 2)
}

fn clip_chars(text: &str, max: usize, keep_end: bool) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    if keep_end {
        let kept: String = text.chars().skip(count - max).collect();
        format!("…{kept}")
    } else {
        let kept: String = text.chars().take(max).collect();
        format!("{kept}…")
    }
}

/// 一次最多交回这么多字节，结果不会大到又被归档。
const READ_OUTPUT_BYTES: usize = 8_000;
const DEFAULT_LINES: usize = 200;
const MAX_LINES: usize = 1_000;
const MAX_LINE_CHARS: usize = 500;

/// 按行号或关键字读产物。
pub struct ArtifactReadTool {
    pub store: Arc<ArtifactStore>,
}

#[derive(Deserialize)]
struct ReadInput {
    artifact: String,
    start_line: Option<usize>,
    lines: Option<usize>,
    pattern: Option<String>,
    column: Option<usize>,
}

#[async_trait]
impl Tool for ArtifactReadTool {
    fn name(&self) -> &'static str {
        "artifact_read"
    }

    fn description(&self) -> String {
        "读取被归档的长结果（句柄形如 a_ 加 64 位十六进制）。不给 pattern 时从 start_line（从 1 开始）往后读 lines 行；\
         给了 pattern 就从 start_line 往后找包含这段文字的行。每行前面带行号，一次最多交回约 8000 字节。"
            .into()
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "artifact": { "type": "string", "description": "产物句柄" },
                "start_line": { "type": "integer", "minimum": 1, "description": "从第几行开始，默认 1" },
                "lines": { "type": "integer", "minimum": 1, "maximum": MAX_LINES, "description": "最多读几行，默认 200" },
                "pattern": { "type": "string", "description": "只要包含这段文字的行（区分大小写）" },
                "column": { "type": "integer", "minimum": 1, "description": "超长的行从第几个字开始看（从 1 开始）" }
            },
            "required": ["artifact"]
        })
    }

    fn title(&self, input: &Value) -> String {
        format!("读取产物 {}", crate::arg(input, "artifact"))
    }

    fn is_read_only(&self, _input: &Value) -> bool {
        true
    }

    fn is_concurrency_safe(&self, _input: &Value) -> bool {
        true
    }

    async fn check_permission(&self, _input: &Value, _ctx: &ToolCtx) -> Permission {
        Permission::Allow
    }

    async fn call(&self, input: Value, _ctx: &ToolCtx) -> ToolResult {
        let input: ReadInput = parse_input(input)?;
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || read_lines(&store, &input))
            .await
            .map_err(|e| ToolError(format!("读产物失败：{e}")))?
    }
}

/// 超长的行只交回一截：给了 column 从那一字起；否则有关键字时以第一次出现的位置为中心。
fn line_view(line: &str, pattern: Option<&str>, column: Option<usize>) -> String {
    let count = line.chars().count();
    if count <= MAX_LINE_CHARS && column.is_none_or(|c| c <= 1) {
        return line.to_string();
    }
    let start = match (column, pattern.and_then(|p| line.find(p))) {
        (Some(c), _) => c.max(1) - 1,
        (None, Some(byte)) => line[..byte]
            .chars()
            .count()
            .saturating_sub(MAX_LINE_CHARS / 2),
        (None, None) => 0,
    }
    .min(count);
    let end = (start + MAX_LINE_CHARS).min(count);
    let part: String = line.chars().skip(start).take(end - start).collect();
    let before = if start > 0 { "…" } else { "" };
    let after = if end < count {
        format!(
            "…（本行共 {count} 字，这里是第 {}–{end} 字；用 column 接着读）",
            start + 1
        )
    } else {
        String::new()
    };
    format!("{before}{part}{after}")
}

fn read_lines(store: &ArtifactStore, input: &ReadInput) -> ToolResult {
    let file = store.open(&input.artifact).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => ToolError(format!("没有产物 {}。", input.artifact)),
        _ => ToolError(format!("打不开产物 {}：{e}", input.artifact)),
    })?;
    let start = input.start_line.unwrap_or(1).max(1);
    let want = input.lines.unwrap_or(DEFAULT_LINES).clamp(1, MAX_LINES);
    let pattern = input.pattern.as_deref().filter(|p| !p.is_empty());
    let mut out = String::new();
    let mut taken = 0;
    let mut last = start.saturating_sub(1);
    let reader = std::io::BufReader::new(file);
    for (index, line) in reader.split(b'\n').enumerate() {
        let number = index + 1;
        if number < start {
            continue;
        }
        let line = line.map_err(|e| ToolError(format!("读产物失败：{e}")))?;
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end_matches('\r');
        last = number;
        if pattern.is_some_and(|p| !line.contains(p)) {
            continue;
        }
        let entry = format!("{number}: {}\n", line_view(line, pattern, input.column));
        if out.len() + entry.len() > READ_OUTPUT_BYTES {
            out.push_str(&format!("…（到这里放不下了，下次从第 {number} 行开始）\n"));
            return Ok(out);
        }
        out.push_str(&entry);
        taken += 1;
        if taken == want {
            out.push_str(&format!(
                "…（读了 {taken} 行，下次从第 {} 行开始）\n",
                number + 1
            ));
            return Ok(out);
        }
    }
    if out.is_empty() {
        return Ok(match pattern {
            Some(p) => format!("第 {start} 行以后没有包含「{p}」的行（共 {last} 行）。"),
            None => format!("产物只有 {last} 行。"),
        });
    }
    out.push_str("（已到末尾）\n");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Fence;

    fn numbered(n: usize) -> String {
        (1..=n)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn put_is_content_addressed_private_and_rejects_bad_ids() {
        let dir = tempfile::tempdir().unwrap();
        let store = ArtifactStore::new(dir.path());
        let a = store.put(b"hello").unwrap();
        let b = store.put(b"hello").unwrap();
        assert_eq!(a, b);
        assert_eq!(a.size, 5);
        assert!(a.id.starts_with("a_") && a.id.len() == 66, "{}", a.id);
        let slice = store.read(&a.id, 1, 3).unwrap();
        assert_eq!(slice.bytes, b"ell");
        assert_eq!(slice.total, 5);
        assert!(!slice.eof);
        assert!(store.read(&a.id, 4, 10).unwrap().eof);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = store.locate(&a.id).unwrap();
            let mode = std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        for bad in ["a_../../etc/passwd", "b_00", &a.id.to_uppercase(), "a_"] {
            assert!(store.locate(bad).is_none(), "{bad}");
            assert!(store.read(bad, 0, 1).is_err());
        }
    }

    #[test]
    fn pack_keeps_edges_and_names_the_artifact() {
        let text = numbered(1000);
        let artifact = Artifact {
            id: "a_x".into(),
            size: text.len() as u64,
        };
        let packed = pack(&text, &artifact, 8000);
        assert!(packed.starts_with("line 1\n"));
        assert!(
            packed.contains("line 40\n…（中间省略了 920 行）…\nline 961\n"),
            "{packed}"
        );
        assert!(
            packed.contains("line 1000\n\n[产物 a_x：完整结果共 1000 行"),
            "{packed}"
        );
        assert!(!packed.contains("line 500\n"));
        let few = format!("{}\n{}END", "a".repeat(50_000), "b".repeat(50_000));
        let packed = pack(&few, &artifact, 8000);
        assert!(
            packed.starts_with("aaa") && packed.contains("bbbEND\n\n[产物 a_x"),
            "{packed}"
        );
        assert!(packed.chars().count() < 9000, "{}", packed.chars().count());
        let one_line = "x".repeat(100_000);
        assert!(pack(&one_line, &artifact, 8000).chars().count() < 9_000);
    }

    #[tokio::test]
    async fn artifact_read_reads_ranges_and_matches() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(ArtifactStore::new(dir.path().join("artifacts")));
        let a = store.put(numbered(5000).as_bytes()).unwrap();
        let tool = ArtifactReadTool { store };
        let ctx = ToolCtx::new(Fence::new(dir.path(), &[]).unwrap());
        let out = tool
            .call(
                json!({ "artifact": a.id, "start_line": 2500, "lines": 2 }),
                &ctx,
            )
            .await
            .unwrap();
        assert_eq!(
            out,
            "2500: line 2500\n2501: line 2501\n…（读了 2 行，下次从第 2502 行开始）\n"
        );
        let out = tool
            .call(json!({ "artifact": a.id, "pattern": "line 4999" }), &ctx)
            .await
            .unwrap();
        assert_eq!(out, "4999: line 4999\n（已到末尾）\n");

        let long = format!("{}NEEDLE{}", "x".repeat(2000), "y".repeat(2000));
        let wide = tool.store.put(long.as_bytes()).unwrap();
        let out = tool
            .call(json!({ "artifact": wide.id, "pattern": "NEEDLE" }), &ctx)
            .await
            .unwrap();
        assert!(out.starts_with("1: …x") && out.contains("NEEDLEy"), "{out}");
        assert!(out.contains("本行共 4006 字"), "{out}");
        let out = tool
            .call(json!({ "artifact": wide.id, "column": 3800 }), &ctx)
            .await
            .unwrap();
        assert!(
            out.starts_with("1: …yyy") && out.contains("（已到末尾）"),
            "{out}"
        );
        assert!(!out.contains("本行共"), "{out}");
        let out = tool
            .call(json!({ "artifact": a.id, "lines": 1000 }), &ctx)
            .await
            .unwrap();
        assert!(out.len() <= READ_OUTPUT_BYTES + 100, "{}", out.len());
        assert!(out.contains("放不下了"));
        let missing = format!("a_{}", "0".repeat(64));
        assert!(tool
            .call(json!({ "artifact": missing }), &ctx)
            .await
            .is_err());
        assert!(tool
            .call(json!({ "artifact": "../x" }), &ctx)
            .await
            .is_err());
    }
}
