//! T2-4 拜师蒸馏：内置 Bot 没做成、紧接着换外部 harness（Claude Code / Codex 等）做成了，
//! 就从这一对对话轨迹里提炼一份 `SKILL.md` 技能草稿。
//!
//! 这里只管确定性的部分：找出「拜师对」、把大师那一轮的工具步骤脱敏整理成素材、
//! 把模型回的草稿拼成标准 `SKILL.md`、存进 `plugins-staging/` 并记成候选经验。
//! 调模型和预算在编排层。草稿不在任何技能目录里，你确认之前不会生效。

use crate::trace::{read_trace, redact_secrets, ROOM_TRACES};
use crate::{Audit, Engine, EngineError, Result, MAX_SKILL_CHARS};
use sa_protocol::{Experience, ExperienceKind, ExperienceOrigin, RoomId, SaveExperienceRequest};
use serde::Deserialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// 只看最近这么久写下的轨迹。
pub const DISTILL_SCAN_MS: i64 = 24 * 60 * 60 * 1000;
/// 内置那一轮结束后，外部 harness 要在这么久之内开工才算「紧接着」。
pub const MENTOR_WINDOW_MS: i64 = 15 * 60 * 1000;
/// 素材里最多放大师的多少个工具步骤。
pub const MAX_MENTOR_STEPS: usize = 40;
/// 草稿 frontmatter 里的来源标记。
pub const DISTILL_ORIGIN: &str = "distill";
/// 技能名和 `sa_tools::SkillSet` 一样最多 40 个字。
const MAX_SKILL_NAME_CHARS: usize = 40;
const MAX_DESCRIPTION_CHARS: usize = 200;
const STEP_CHARS: usize = 160;
const SAID_CHARS: usize = 300;
/// 不算干活的步骤：开工位、排队、思考、插话是 Myriad 自己记的；`todo` 只是更新计划。
const BOOKKEEPING_TOOLS: &[&str] = &["harness", "workdir", "think", "steer", "todo"];
/// 你换了 harness 时说的这些话，算是在否定上一轮内置 Bot 的结果。
const DENIALS: &[&str] = &[
    "不对",
    "不行",
    "错了",
    "没用",
    "不是这样",
    "没成功",
    "没做成",
    "失败了",
    "还是报错",
    "重来",
    "wrong",
    "doesn't work",
    "didn't work",
    "not working",
];

/// 一个对话轮次的轻量轨迹。
#[derive(Debug, Clone)]
pub struct ChatTurn {
    pub room: String,
    pub message: String,
    pub harness: String,
    pub started_at: i64,
    pub ended_at: i64,
    pub outcome: String,
    /// 这一轮里你说的话（已脱敏）。
    pub said: String,
    pub steered: u64,
    pub records: Vec<Value>,
}

impl ChatTurn {
    fn from_records(records: Vec<Value>) -> Option<Self> {
        let header = records.first().filter(|r| r["type"] == "header")?.clone();
        let text = |key: &str| header.get(key).and_then(Value::as_str).unwrap_or_default();
        let started_at = header.get("started_at").and_then(Value::as_i64)?;
        let footer = records.iter().rev().find(|r| r["type"] == "footer");
        let ended_at = footer
            .and_then(|f| f.get("ended_at").and_then(Value::as_i64))
            .unwrap_or(started_at);
        let steered = footer
            .and_then(|f| f.get("steered").and_then(Value::as_u64))
            .unwrap_or(0);
        let said = records
            .iter()
            .filter(|r| r["type"] == "input")
            .map(|r| input_text(&r["content"]))
            .collect::<Vec<_>>()
            .join("\n");
        Some(Self {
            room: text("room").to_string(),
            message: text("message").to_string(),
            harness: header
                .get("harness")
                .and_then(Value::as_str)
                .unwrap_or("builtin")
                .to_string(),
            started_at,
            ended_at,
            outcome: text("outcome").to_string(),
            said,
            steered,
            records,
        })
    }

    fn builtin(&self) -> bool {
        self.harness == "builtin"
    }

    /// 真正干活的工具调用（不算 Myriad 自己记的开工位、排队这些）。
    fn work_calls(&self) -> impl Iterator<Item = &Value> {
        self.records.iter().filter(|r| {
            r["type"] == "tool_call"
                && !BOOKKEEPING_TOOLS.contains(&r["tool"].as_str().unwrap_or_default())
        })
    }

    /// 没做成：出错、被停下、写到一半中断，或者中途被你插话改方向。
    fn stumbled(&self) -> bool {
        matches!(
            self.outcome.as_str(),
            "failed" | "cancelled" | "interrupted"
        ) || self.steered > 0
    }

    /// 正常说完，而且至少有一次干活的工具调用成功了。
    fn succeeded(&self) -> bool {
        self.outcome == "complete" && self.work_calls().any(|r| r["state"] == "ok")
    }

    fn denies_previous(&self) -> bool {
        let said = self.said.to_lowercase();
        DENIALS.iter().any(|d| said.contains(d))
    }

    fn workdir(&self) -> &str {
        self.records[0]
            .get("workdir")
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// 这一轮在轨迹目录里的相对位置，写进 `source_trace`。
    pub fn source_trace(&self) -> String {
        format!("{ROOM_TRACES}/{}/{}", self.room, self.message)
    }
}

fn input_text(content: &Value) -> String {
    match content.get("text").and_then(Value::as_str) {
        Some(text) => text.to_string(),
        None => content
            .get("head")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
    }
}

/// 「拜师对」：内置 Bot 没做成的那一轮，和紧接着外部 harness 做成的那一轮。
#[derive(Debug, Clone)]
pub struct MentorPair {
    pub stumble: ChatTurn,
    pub mentor: ChatTurn,
}

/// 在 `traces/rooms/` 下找最近 24 小时的拜师对，按大师那一轮开工时间排，早的在前。
///
/// 同一房间里按开工时间排好：每个做成了的外部轮次，往前找最近的一轮；
/// 那一轮是内置 Bot 的、在 15 分钟内结束、而且没做成（或者你换 harness 时说了「不对」这类话），就配成一对。
/// 中间隔着别的外部轮次就不算。
pub fn find_mentor_pairs(traces: &Path, now: i64) -> Vec<MentorPair> {
    let since = now - DISTILL_SCAN_MS;
    let Ok(rooms) = std::fs::read_dir(traces.join(ROOM_TRACES)) else {
        return vec![];
    };
    let mut rooms: Vec<PathBuf> = rooms.flatten().map(|e| e.path()).collect();
    rooms.sort();
    let mut pairs = vec![];
    for room in rooms {
        let Ok(files) = std::fs::read_dir(&room) else {
            continue;
        };
        let mut turns: Vec<ChatTurn> = files
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("jsonl"))
            .filter_map(|p| read_trace(&p).ok())
            .filter_map(ChatTurn::from_records)
            .filter(|t| t.ended_at >= since)
            .collect();
        turns.sort_by(|a, b| (a.started_at, &a.message).cmp(&(b.started_at, &b.message)));
        for (i, mentor) in turns.iter().enumerate() {
            if mentor.builtin() || !mentor.succeeded() || mentor.started_at < since || i == 0 {
                continue;
            }
            let previous = &turns[i - 1];
            if !previous.builtin() {
                continue;
            }
            let gap = mentor.started_at - previous.ended_at;
            if !(0..=MENTOR_WINDOW_MS).contains(&gap) {
                continue;
            }
            if previous.stumbled() || mentor.denies_previous() {
                pairs.push(MentorPair {
                    stumble: previous.clone(),
                    mentor: mentor.clone(),
                });
            }
        }
    }
    pairs.sort_by_key(|p| p.mentor.started_at);
    pairs
}

/// 大师那一轮的工具步骤，一行一步：「工具（结果）：做了什么」。
/// 工作目录换成 `.`、家目录换成 `~`，密钥隐去，每步截短。
pub fn mentor_steps(turn: &ChatTurn) -> Vec<String> {
    steps(turn, &[turn.workdir()])
}

fn steps(turn: &ChatTurn, workdirs: &[&str]) -> Vec<String> {
    turn.work_calls()
        .take(MAX_MENTOR_STEPS)
        .map(|call| {
            let tool = call["tool"].as_str().unwrap_or("?");
            let state = call["state"].as_str().unwrap_or("?");
            let what = call
                .get("title")
                .and_then(Value::as_str)
                .filter(|t| !t.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| key_argument(&call["input"]));
            let what = scrub(&what, workdirs);
            if what.is_empty() {
                format!("{tool}（{state}）")
            } else {
                format!("{tool}（{state}）：{what}")
            }
        })
        .collect()
}

/// 参数里最能说明这一步干了什么的那个：命令、路径、搜索词。
fn key_argument(input: &Value) -> String {
    const KEYS: &[&str] = &[
        "command",
        "cmd",
        "path",
        "file_path",
        "file",
        "pattern",
        "query",
        "url",
    ];
    match input {
        Value::String(text) => text.clone(),
        Value::Object(map) => KEYS
            .iter()
            .find_map(|k| map.get(*k))
            .map(|v| match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// 去掉项目里的敏感信息：工作目录、家目录、密钥；压成一行再截短。
fn scrub(text: &str, workdirs: &[&str]) -> String {
    let mut out = redact_secrets(text);
    let mut workdirs: Vec<&str> = workdirs
        .iter()
        .map(|w| w.trim_end_matches(['/', '\\']))
        .collect();
    // 长的先换：外部 harness 的独立目录常套在内置工作目录里面。
    workdirs.sort_by_key(|w| std::cmp::Reverse(w.len()));
    for workdir in workdirs {
        if workdir.len() > 1 {
            out = out.replace(workdir, ".");
        }
    }
    for home in [
        r"/home/[^/\s]+",
        r"/Users/[^/\s]+",
        r"(?i)[a-z]:\\Users\\[^\\\s]+",
    ] {
        let re = regex::Regex::new(home).expect("固定的正则");
        out = re.replace_all(&out, "~").into_owned();
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    clip(&out, STEP_CHARS)
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// 给模型的素材：内置那一轮怎么没做成、大师那一轮的工具步骤。只有步骤，不带外部 harness 的提示词和回复原文。
/// 两轮的工作目录都要去掉：外部 harness 常在自己的独立目录里干活。
pub fn mentor_material(pair: &MentorPair) -> String {
    let workdir = &[pair.stumble.workdir(), pair.mentor.workdir()][..];
    let mut out = String::new();
    out.push_str(&format!(
        "## 内置 Bot 那一轮（{}）\n你说：{}\n",
        pair.stumble.outcome,
        scrub(&pair.stumble.said, workdir)
            .chars()
            .take(SAID_CHARS)
            .collect::<String>()
    ));
    let error = pair.stumble.records[0]
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !error.is_empty() {
        out.push_str(&format!("出错：{}\n", scrub(error, workdir)));
    }
    for step in steps(&pair.stumble, workdir).iter().take(10) {
        out.push_str(&format!("- {step}\n"));
    }
    out.push_str(&format!(
        "\n## 换成 {} 后做成的那一轮\n你说：{}\n",
        pair.mentor.harness,
        scrub(&pair.mentor.said, workdir)
            .chars()
            .take(SAID_CHARS)
            .collect::<String>()
    ));
    for (i, step) in steps(&pair.mentor, workdir).iter().enumerate() {
        out.push_str(&format!("{}. {step}\n", i + 1));
    }
    out
}

/// 模型回的技能草稿。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SkillDraft {
    pub name: String,
    pub description: String,
    pub body: String,
}

/// 从模型回复里取出 JSON 草稿；允许外面包着代码块或说明文字。
pub fn parse_skill_draft(reply: &str) -> Option<SkillDraft> {
    let start = reply.find('{')?;
    let end = reply.rfind('}')?;
    serde_json::from_str(reply.get(start..=end)?).ok()
}

/// 技能名能当目录名用：空白换成 `-`，去掉路径分隔符、控制字符和 Windows 不认的字符。
fn clean_skill_name(raw: &str) -> Option<String> {
    let mut name = String::new();
    for c in raw.trim().chars() {
        if c.is_whitespace() {
            if !name.ends_with('-') {
                name.push('-');
            }
        } else if !c.is_control() && !r#"/\:*?"<>|"#.contains(c) {
            name.push(c);
        }
    }
    let name: String = name
        .trim_matches(['-', '.'])
        .chars()
        .take(MAX_SKILL_NAME_CHARS)
        .collect();
    let name = name.trim_end_matches(['-', '.']).to_string();
    (!name.is_empty()).then_some(name)
}

/// 拼成标准 `SKILL.md`：frontmatter 带 `name`、`description`、`origin: "distill"`、`source_trace`。
pub fn skill_markdown(draft: &SkillDraft, name: &str, source_trace: &str) -> Result<String> {
    let description = draft
        .description
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if description.is_empty() {
        return Err(EngineError::Invalid("技能草稿没有说明".into()));
    }
    let description = clip(&description, MAX_DESCRIPTION_CHARS);
    let body = draft.body.trim();
    if body.is_empty() {
        return Err(EngineError::Invalid("技能草稿没有正文".into()));
    }
    let text = format!(
        "---\nname: {name}\ndescription: {description}\norigin: \"{DISTILL_ORIGIN}\"\nsource_trace: {source_trace}\n---\n{body}\n"
    );
    let text = redact_secrets(&text);
    if text.chars().count() > MAX_SKILL_CHARS {
        return Err(EngineError::Invalid(format!(
            "技能草稿最多 {MAX_SKILL_CHARS} 个字"
        )));
    }
    Ok(text)
}

/// 存好的技能草稿。
#[derive(Debug, Clone)]
pub struct StagedSkill {
    pub name: String,
    pub path: PathBuf,
    pub experience: Experience,
}

fn trace_evidence(turn: &ChatTurn) -> String {
    format!("trace:{}", turn.source_trace())
}

impl Engine {
    /// 最近 24 小时里还没蒸馏过的拜师对。没设轨迹目录时是空的。
    pub fn mentor_pairs(&self, now: i64) -> Result<Vec<MentorPair>> {
        let Some(traces) = self.traces.lock().unwrap().clone() else {
            return Ok(vec![]);
        };
        let mut fresh = vec![];
        for pair in find_mentor_pairs(&traces, now) {
            let evidence = trace_evidence(&pair.mentor);
            if !self
                .store
                .read(|c| sa_store::experiences::has_evidence(c, &evidence))?
            {
                fresh.push(pair);
            }
        }
        Ok(fresh)
    }

    /// 把草稿写到 `<staging>/<技能名>/SKILL.md`，再记成一条候选技能经验。
    /// 同名目录已经有了就在名字后面加 `-2`、`-3`…，不覆盖。草稿不会自己生效。
    pub fn stage_mentor_skill(
        &self,
        staging: &Path,
        pair: &MentorPair,
        draft: &SkillDraft,
    ) -> Result<StagedSkill> {
        let base = clean_skill_name(&draft.name)
            .ok_or_else(|| EngineError::Invalid("技能草稿没有能用的名字".into()))?;
        let source_trace = pair.mentor.source_trace();
        let io = |e: std::io::Error| EngineError::Invalid(format!("技能草稿没写成：{e}"));
        std::fs::create_dir_all(staging).map_err(io)?;
        let (name, dir) = (1..100)
            .map(|n| match n {
                1 => base.clone(),
                n => {
                    let suffix = format!("-{n}");
                    let keep = MAX_SKILL_NAME_CHARS - suffix.chars().count();
                    format!("{}{suffix}", base.chars().take(keep).collect::<String>())
                }
            })
            .map(|name| (name.clone(), staging.join(&name)))
            .find(|(_, dir)| std::fs::create_dir(dir).is_ok())
            .ok_or_else(|| EngineError::Invalid(format!("「{base}」重名的草稿太多了")))?;
        let text = match skill_markdown(draft, &name, &source_trace) {
            Ok(text) => text,
            Err(error) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(error);
            }
        };
        let path = dir.join("SKILL.md");
        let saved = std::fs::write(&path, &text).map_err(io).and_then(|()| {
            self.save_experience(SaveExperienceRequest {
                kind: ExperienceKind::Skill,
                body: text.clone(),
                origin: Some(ExperienceOrigin::Distilled),
                state: None,
                code: None,
                detail_hash: None,
                source_task: None,
                evidence: Some(vec![
                    trace_evidence(&pair.mentor),
                    trace_evidence(&pair.stumble),
                ]),
            })
        });
        let experience = match saved {
            Ok(experience) => experience,
            Err(error) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(error);
            }
        };
        self.audit(
            Audit::system(
                "experience.distill_skill",
                format!(
                    "从 {} 做成的那一轮提炼出技能草稿「{name}」，等你确认",
                    pair.mentor.harness
                ),
            )
            .room(&RoomId::from(pair.mentor.room.clone())),
        );
        Ok(StagedSkill {
            name,
            path,
            experience,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{room_trace_path, TraceRecorder};
    use sa_protocol::{ExperienceState, MessageId};
    use serde_json::json;

    const T0: i64 = 1_800_000_000_000;
    const MIN: i64 = 60_000;

    struct Turn<'a> {
        room: &'a str,
        message: &'a str,
        harness: &'a str,
        start: i64,
        outcome: &'a str,
        said: &'a str,
        calls: &'a [(&'a str, &'a str, &'a str, &'a str)],
    }

    fn write(dir: &Path, t: Turn) {
        let trace = TraceRecorder::new(json!({
            "room": t.room,
            "message": t.message,
            "harness": t.harness,
            "workdir": "/home/alice/work/shop",
            "started_at": t.start,
        }));
        trace.input(t.said, false);
        for (i, (tool, title, args, state)) in t.calls.iter().enumerate() {
            let id = format!("c{i}");
            trace.tool_started_titled(&id, tool, title, args);
            trace.tool_finished(&id, state, "输出");
        }
        trace.annotate(json!({ "outcome": t.outcome, "error": null }));
        trace.push("footer", json!({ "ended_at": t.start + MIN, "steered": 0 }));
        trace
            .write(&room_trace_path(
                dir,
                &RoomId::from(t.room.to_string()),
                &MessageId::from(t.message.to_string()),
            ))
            .unwrap();
    }

    const CODEX_CALLS: &[(&str, &str, &str, &str)] = &[
        ("harness", "开工", "", "ok"),
        (
            "read",
            "读 /home/alice/work/shop/migrations/0007.sql",
            "",
            "ok",
        ),
        (
            "shell",
            "",
            r#"{"command":"cargo test -p shop --lib migrate"}"#,
            "error",
        ),
        ("edit", "改 /home/alice/work/shop/src/migrate.rs", "", "ok"),
        (
            "shell",
            "运行 cargo test -p shop OPENAI_API_KEY=sk-abcdefghijklmnopqrstuvwxyz123456",
            "",
            "ok",
        ),
    ];

    fn builtin_fail(dir: &Path, room: &str, message: &str, start: i64) {
        write(
            dir,
            Turn {
                room,
                message,
                harness: "builtin",
                start,
                outcome: "failed",
                said: "把迁移修好",
                calls: &[("shell", "", r#"{"command":"cargo test"}"#, "error")],
            },
        );
    }

    fn codex_ok(dir: &Path, room: &str, message: &str, start: i64) {
        write(
            dir,
            Turn {
                room,
                message,
                harness: "codex",
                start,
                outcome: "complete",
                said: "换 codex 再试",
                calls: CODEX_CALLS,
            },
        );
    }

    #[test]
    fn distill_pairs_builtin_failure_with_following_external_success() {
        let dir = tempfile::tempdir().unwrap();
        builtin_fail(dir.path(), "r_a", "m_1", T0);
        codex_ok(dir.path(), "r_a", "m_2", T0 + 5 * MIN);
        // 别的房间的外部轮次不算。
        codex_ok(dir.path(), "r_b", "m_3", T0 + 3 * MIN);
        let now = T0 + 60 * MIN;
        let pairs = find_mentor_pairs(dir.path(), now);
        assert_eq!(pairs.len(), 1, "{pairs:?}");
        assert_eq!(pairs[0].stumble.message, "m_1");
        assert_eq!(pairs[0].mentor.message, "m_2");
        assert_eq!(pairs[0].mentor.source_trace(), "rooms/r_a/m_2");
        // 再找一次结果一样。
        let again = find_mentor_pairs(dir.path(), now);
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].mentor.message, "m_2");
    }

    #[test]
    fn distill_ignores_late_successful_or_failed_followups() {
        let dir = tempfile::tempdir().unwrap();
        // 超过 15 分钟。
        builtin_fail(dir.path(), "r_late", "m_1", T0);
        codex_ok(dir.path(), "r_late", "m_2", T0 + MIN + MENTOR_WINDOW_MS + 1);
        // 内置那一轮做成了，你也没说不对。
        write(
            dir.path(),
            Turn {
                room: "r_ok",
                message: "m_1",
                harness: "builtin",
                start: T0,
                outcome: "complete",
                said: "看看",
                calls: &[("read", "读说明", "", "ok")],
            },
        );
        codex_ok(dir.path(), "r_ok", "m_2", T0 + 2 * MIN);
        // 外部那一轮也没做成。
        builtin_fail(dir.path(), "r_both", "m_1", T0);
        write(
            dir.path(),
            Turn {
                room: "r_both",
                message: "m_2",
                harness: "codex",
                start: T0 + 2 * MIN,
                outcome: "failed",
                said: "再试",
                calls: CODEX_CALLS,
            },
        );
        // 超过 24 小时。
        builtin_fail(dir.path(), "r_old", "m_1", T0);
        codex_ok(dir.path(), "r_old", "m_2", T0 + 2 * MIN);
        let now = T0 + DISTILL_SCAN_MS + 10 * MIN;
        let pairs = find_mentor_pairs(dir.path(), now);
        assert!(pairs.is_empty(), "{pairs:?}");
        let pairs = find_mentor_pairs(dir.path(), T0 + 60 * MIN);
        assert!(pairs.iter().all(|p| p.mentor.room == "r_old"), "{pairs:?}");
    }

    #[test]
    fn distill_counts_user_denial_as_stumble() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            Turn {
                room: "r_a",
                message: "m_1",
                harness: "builtin",
                start: T0,
                outcome: "complete",
                said: "修一下迁移",
                calls: &[("edit", "改 a.rs", "", "ok")],
            },
        );
        write(
            dir.path(),
            Turn {
                room: "r_a",
                message: "m_2",
                harness: "claude_code",
                start: T0 + 3 * MIN,
                outcome: "complete",
                said: "不对，还是报错，你来",
                calls: CODEX_CALLS,
            },
        );
        let pairs = find_mentor_pairs(dir.path(), T0 + 60 * MIN);
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].mentor.harness, "claude_code");
    }

    #[test]
    fn distill_steps_drop_bookkeeping_paths_and_secrets() {
        let dir = tempfile::tempdir().unwrap();
        builtin_fail(dir.path(), "r_a", "m_1", T0);
        codex_ok(dir.path(), "r_a", "m_2", T0 + 5 * MIN);
        let pair = find_mentor_pairs(dir.path(), T0 + 60 * MIN).remove(0);
        let steps = mentor_steps(&pair.mentor);
        assert_eq!(steps.len(), 4, "{steps:?}");
        assert_eq!(steps[0], "read（ok）：读 ./migrations/0007.sql");
        assert_eq!(steps[1], "shell（error）：cargo test -p shop --lib migrate");
        assert_eq!(steps[2], "edit（ok）：改 ./src/migrate.rs");
        let material = mentor_material(&pair);
        assert!(!material.contains("alice"), "{material}");
        assert!(
            !material.contains("sk-abcdefghijklmnopqrstuvwxyz"),
            "{material}"
        );
        assert!(material.contains("换成 codex 后做成的那一轮"), "{material}");
    }

    #[test]
    fn distill_scrub_replaces_a_nested_worktree_before_its_parent() {
        let out = scrub(
            "cat /data/desk/worktrees/w1/src/lib.rs",
            &["/data/desk", "/data/desk/worktrees/w1/"],
        );
        assert_eq!(out, "cat ./src/lib.rs");
    }

    #[test]
    fn distill_material_hides_both_workdirs_and_plan_only_turns_do_not_count() {
        let dir = tempfile::tempdir().unwrap();
        builtin_fail(dir.path(), "r_a", "m_1", T0);
        let mentor = |message: &str, start: i64, tool: &str| {
            let trace = TraceRecorder::new(json!({
                "room": "r_a",
                "message": message,
                "harness": "codex",
                "workdir": "D:\\desks\\d1",
                "started_at": start,
            }));
            trace.input("在 D:\\desks\\d1\\src 里再试", false);
            trace.tool_started_titled("c1", tool, "读 D:\\desks\\d1\\src\\lib.rs", "");
            trace.tool_finished("c1", "ok", "");
            trace.annotate(json!({ "outcome": "complete" }));
            trace.push("footer", json!({ "ended_at": start + MIN }));
            trace
                .write(&room_trace_path(
                    dir.path(),
                    &RoomId::from("r_a".to_string()),
                    &MessageId::from(message.to_string()),
                ))
                .unwrap();
        };
        // 只更新了计划，没真干活。
        mentor("m_2", T0 + 2 * MIN, "todo");
        assert!(find_mentor_pairs(dir.path(), T0 + 60 * MIN).is_empty());
        std::fs::remove_file(room_trace_path(
            dir.path(),
            &RoomId::from("r_a".to_string()),
            &MessageId::from("m_2".to_string()),
        ))
        .unwrap();
        mentor("m_3", T0 + 2 * MIN, "read");
        let pair = find_mentor_pairs(dir.path(), T0 + 60 * MIN).remove(0);
        let material = mentor_material(&pair);
        assert!(!material.contains("desks"), "{material}");
        assert!(material.contains("读 .\\src\\lib.rs"), "{material}");
    }

    #[test]
    fn distill_stages_parseable_candidate_skill_once() {
        let dir = tempfile::tempdir().unwrap();
        let traces = dir.path().join("traces");
        builtin_fail(&traces, "r_a", "m_1", T0);
        codex_ok(&traces, "r_a", "m_2", T0 + 5 * MIN);
        let engine = Engine::new(sa_store::Store::open_in_memory().unwrap()).unwrap();
        engine.use_traces(traces);
        let now = T0 + 60 * MIN;
        let pair = engine.mentor_pairs(now).unwrap().remove(0);
        let reply = "好的：\n```json\n{\"name\": \"修 数据库/迁移\", \"description\": \"迁移测试挂了时\\n先读迁移脚本再改\", \"body\": \"1. 先读迁移脚本\\n2. 跑单个迁移测试\\n3. 改完再跑全量\"}\n```";
        let draft = parse_skill_draft(reply).unwrap();
        let staging = dir.path().join("plugins-staging");
        let staged = engine.stage_mentor_skill(&staging, &pair, &draft).unwrap();
        assert_eq!(staged.name, "修-数据库迁移");
        assert_eq!(staged.path, staging.join("修-数据库迁移").join("SKILL.md"));
        let text = std::fs::read_to_string(&staged.path).unwrap();
        assert!(text.starts_with("---\nname: 修-数据库迁移\ndescription: 迁移测试挂了时 先读迁移脚本再改\norigin: \"distill\"\nsource_trace: rooms/r_a/m_2\n---\n1. 先读迁移脚本"), "{text}");
        assert_eq!(staged.experience.kind, ExperienceKind::Skill);
        assert_eq!(staged.experience.state, ExperienceState::Candidate);
        assert!(staged
            .experience
            .evidence
            .contains(&"trace:rooms/r_a/m_2".to_string()));

        let skills = sa_tools::SkillSet::load(&staging);
        assert!(skills.problems.is_empty(), "{:?}", skills.problems);
        let skill = skills
            .skills
            .iter()
            .find(|s| s.name == "修-数据库迁移")
            .expect("SkillSet 认得出草稿");
        assert_eq!(skill.description, "迁移测试挂了时 先读迁移脚本再改");

        // 蒸馏过的不再出现；同名的第二份不覆盖第一份。
        assert!(engine.mentor_pairs(now).unwrap().is_empty());
        let second = engine.stage_mentor_skill(
            &staging,
            &pair,
            &SkillDraft {
                body: "另一份".into(),
                ..draft
            },
        );
        assert_eq!(second.unwrap().name, "修-数据库迁移-2");
        assert!(std::fs::read_to_string(&staged.path)
            .unwrap()
            .contains("先读迁移脚本"));
    }

    #[test]
    fn distill_rejects_unusable_drafts() {
        assert!(parse_skill_draft("没有 JSON").is_none());
        let draft = SkillDraft {
            name: "ok".into(),
            description: "  ".into(),
            body: "x".into(),
        };
        assert!(skill_markdown(&draft, "ok", "rooms/r/m").is_err());
        assert_eq!(clean_skill_name(" / ..\\ "), None);
        assert_eq!(clean_skill_name("a b:c"), Some("a-bc".into()));
        assert_eq!(
            clean_skill_name(&"长".repeat(60)).unwrap().chars().count(),
            40
        );
    }
}
