//! 节点登记与失败签名领域规则（01 主控与执行 第 1.2、4.1 节）：
//! - 每个任务运行、跨房间派活、房间轮次统一在 `nodes` 表登记为节点；
//! - 节点一旦结束，结论与失败签名不可篡改（只能再流转为 `reported` 表示主控已读到）；
//! - 失败签名先对细节做归一化（去掉临时目录、时间戳、行号偏移），再算哈希存入 `failure_signatures`。

use crate::{now_ms, to_json, Engine, EngineError, Result};
use sa_protocol::{
    BotId, EventKind, FailureCode, FailureSignature, FailureSignatureRecord, ModelTier, Node,
    NodeId, NodeSourceKind, NodeState, NodeVerdict, RoomId, TaskId,
};
use sa_store::{events, nodes, tasks};
use sha2::{Digest, Sha256};

const MAX_SIGNATURE_DETAIL_CHARS: usize = 240;

#[derive(Debug, Clone)]
pub struct NewNode {
    pub source_kind: NodeSourceKind,
    pub source_id: String,
    pub room_id: RoomId,
    pub task_id: Option<TaskId>,
    pub step_id: Option<String>,
    pub bot_id: BotId,
    pub version_id: String,
    pub model_tier: Option<ModelTier>,
    pub retry_of: Option<NodeId>,
    pub state: NodeState,
}

#[derive(Debug, Clone)]
pub struct NodeFinish {
    pub state: NodeState,
    pub verdict: NodeVerdict,
    pub verdict_note: String,
    pub signatures: Vec<FailureSignature>,
    pub cost: f64,
    pub trajectory_path: String,
}

impl Engine {
    /// 登记一个新节点并广播 `node.updated` 事件。
    pub fn create_node(&self, new: NewNode) -> Result<Node> {
        if new.state.is_finished() {
            return Err(EngineError::Invalid(
                "新节点不能直接以结束态创建，结束时请通过 finish_node 写入结论".into(),
            ));
        }
        let mut node = Node {
            id: NodeId::new(),
            source_kind: new.source_kind,
            source_id: new.source_id,
            room_id: new.room_id,
            task_id: new.task_id,
            step_id: new.step_id,
            bot_id: new.bot_id,
            version_id: new.version_id,
            model_tier: new.model_tier,
            state: new.state,
            verdict: None,
            verdict_note: String::new(),
            signatures: vec![],
            retry_of: new.retry_of,
            cost: 0.0,
            started_at: 0,
            ended_at: None,
            trajectory_path: String::new(),
        };
        let (node, seq) = self.store.write(|tx| {
            // 在写锁里取开始时间，和切换版本的时间先后一致，节点才会配到对的规则快照。
            node.started_at = now_ms();
            if node.version_id.is_empty() {
                crate::versions::record_in_tx(tx, "auto", "开始节点前发现配置变了")?;
                node.version_id = sa_store::versions::head(tx)?.unwrap_or_default();
            }
            nodes::insert(tx, &node)?;
            let seq = events::append(
                tx,
                Some(&node.room_id),
                EventKind::NodeUpdated,
                &to_json(&node),
                node.started_at,
            )?;
            Ok((node, seq))
        })?;
        self.publish(seq);
        Ok(node)
    }

    /// 推进未结束节点的状态（如 `running` ⇄ `waiting_approval`）。已结束的节点不允许改回进行中。
    pub fn set_node_state(&self, id: &NodeId, state: NodeState) -> Result<Node> {
        if state.is_finished() && state != NodeState::Reported {
            return Err(EngineError::Invalid(
                "结束节点必须通过 finish_node 写入结论，不能直接改状态".into(),
            ));
        }
        let now = now_ms();
        let (node, seq) = self.store.write(|tx| {
            let Some(mut node) = nodes::get(tx, id)? else {
                return Ok(Err(EngineError::NotFound("没有这个节点".into())));
            };
            if node.state.is_finished() && state != NodeState::Reported {
                return Ok(Err(EngineError::Invalid("节点已结束，不能修改状态".into())));
            }
            if state == NodeState::Reported && !node.state.is_finished() {
                return Ok(Err(EngineError::Invalid(
                    "未结束的节点不能标为已回报".into(),
                )));
            }
            node.state = state;
            nodes::update(tx, &node)?;
            let seq = events::append(
                tx,
                Some(&node.room_id),
                EventKind::NodeUpdated,
                &to_json(&node),
                now,
            )?;
            Ok(Ok((node, seq)))
        })??;
        self.publish(seq);
        Ok(node)
    }

    /// 结束节点并写入观察器结论与失败签名（不可变：再次调用直接拒绝）。
    pub fn finish_node(&self, id: &NodeId, finish: NodeFinish) -> Result<Node> {
        let now = now_ms();
        let (node, seq) = self
            .store
            .write(|tx| finish_node_in_tx(tx, id, &finish, now, self.learning()))??;
        self.publish(seq);
        Ok(node)
    }

    /// 确认主控已读到该结束节点的结论。
    pub fn mark_node_reported(&self, id: &NodeId) -> Result<Node> {
        self.set_node_state(id, NodeState::Reported)
    }

    /// 记录一条独立失败签名（例如用户退回交付时的 `F-USER-REJECT`）。
    pub fn record_failure_signature(
        &self,
        sig: &FailureSignature,
    ) -> Result<FailureSignatureRecord> {
        let now = now_ms();
        // 回放时不累计：否则下一次真失败一出现就够了起草的次数。
        if !self.learning() {
            return Ok(FailureSignatureRecord {
                code: sig.code,
                detail_hash: sig.detail_hash.clone(),
                detail: sig.detail.clone(),
                first_seen: now,
                last_seen: now,
                count: 0,
            });
        }
        Ok(self.store.write(|tx| {
            let record = nodes::record_signature(tx, sig, now)?;
            crate::antigens::after_failure(tx, sig, now);
            Ok(record)
        })?)
    }

    pub fn get_node(&self, id: &NodeId) -> Result<Node> {
        self.store
            .read(|conn| nodes::get(conn, id))?
            .ok_or_else(|| EngineError::NotFound("没有这个节点".into()))
    }

    pub fn node_by_source(&self, kind: NodeSourceKind, source_id: &str) -> Result<Option<Node>> {
        Ok(self
            .store
            .read(|conn| nodes::by_source(conn, kind, source_id))?)
    }

    pub fn list_task_nodes(&self, task_id: &TaskId) -> Result<Vec<Node>> {
        self.store.read(|conn| {
            if tasks::get(conn, task_id)?.is_none() {
                return Ok(Err(EngineError::NotFound("没有这个任务".into())));
            }
            Ok(Ok(nodes::list_for_task(conn, task_id)?))
        })?
    }

    pub fn list_failure_signatures(
        &self,
        code: Option<FailureCode>,
        limit: u32,
    ) -> Result<Vec<FailureSignatureRecord>> {
        Ok(self
            .store
            .read(|conn| nodes::list_signatures(conn, code, limit))?)
    }

    /// 读取任务各计划步骤持久化的客观验收命令状态：`step_id -> (status, command)`。
    pub fn list_step_checks(
        &self,
        task_id: &TaskId,
    ) -> Result<std::collections::HashMap<String, (String, String)>> {
        Ok(self
            .store
            .read(|conn| nodes::list_step_checks(conn, task_id))?)
    }
}

/// 在现有写事务内原子完成节点收尾、写入失败签名并追加 `node.updated` 事件。
/// `learn` 为假时（回放）不累计失败签名、不起草免疫规则、不给规则记「拦了还失败」、不算进画像。
pub(crate) fn finish_node_in_tx(
    tx: &sa_store::Transaction<'_>,
    id: &NodeId,
    finish: &NodeFinish,
    now: i64,
    learn: bool,
) -> sa_store::Result<Result<(Node, i64)>> {
    if !finish.state.is_finished() || finish.state == NodeState::Reported {
        return Ok(Err(EngineError::Invalid(
            "结束节点时必须传入结束态（succeeded / failed / cancelled / timed_out / interrupted）"
                .into(),
        )));
    }
    let Some(mut node) = nodes::get(tx, id)? else {
        return Ok(Err(EngineError::NotFound("没有这个节点".into())));
    };
    if node.state.is_finished() {
        return Ok(Err(EngineError::Invalid(
            "节点已结束，结论不可修改；要重做请开新节点并使用 retry_of 指向旧节点".into(),
        )));
    }
    node.state = finish.state;
    node.verdict = Some(finish.verdict);
    node.verdict_note = finish.verdict_note.trim().to_string();
    node.signatures = finish.signatures.clone();
    node.cost = if finish.cost.is_finite() && finish.cost >= 0.0 {
        finish.cost
    } else {
        0.0
    };
    node.ended_at = Some(now);
    if !finish.trajectory_path.is_empty() {
        node.trajectory_path = finish.trajectory_path.clone();
    }
    nodes::update(tx, &node)?;
    if learn {
        for sig in &node.signatures {
            nodes::record_signature(tx, sig, now)?;
            crate::antigens::after_failure(tx, sig, now);
        }
        crate::retire::after_node_failed(tx, &node, now)?;
        crate::profile::after_node_finished(tx, &node, now)?;
    }
    let seq = events::append(
        tx,
        Some(&node.room_id),
        EventKind::NodeUpdated,
        &to_json(&node),
        now,
    )?;
    Ok(Ok((node, seq)))
}

/// 构造一条带归一化细节哈希的失败签名（01 第 4.1 节）：
/// 去掉路径中的临时目录、时间戳、行号/列号偏移，保证「同一个错」在不同目录/时间下得到相同 `detail_hash`。
pub fn make_failure_signature(code: FailureCode, raw_detail: &str) -> FailureSignature {
    let detail: String = raw_detail
        .trim()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_SIGNATURE_DETAIL_CHARS)
        .collect();
    let normalized = normalize_signature_detail(&detail);
    let mut hasher = Sha256::new();
    hasher.update(code.as_str().as_bytes());
    hasher.update(b":");
    hasher.update(normalized.as_bytes());
    let digest = hasher.finalize();
    let mut detail_hash = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut detail_hash, "{byte:02x}");
    }
    FailureSignature {
        code,
        detail_hash,
        detail,
    }
}

/// 从计划步骤的 `check` 字段提取可执行的 shell 验收命令（01 第 2.1 / 4 节）。
/// 只有识别为可执行命令的条款才触发客观命令检查与交付门禁；纯自然语言描述返回 `None`。
pub fn extract_executable_check(check: &str) -> Option<String> {
    let trimmed = check.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(start) = trimmed.find('`') {
        if let Some(rel_end) = trimmed[start + 1..].find('`') {
            let inner = trimmed[start + 1..start + 1 + rel_end].trim();
            if looks_like_shell_command(inner) {
                return Some(inner.to_string());
            }
        }
    }
    let mut candidate = trimmed;
    for suffix in [" 通过", " 成功", " passes", " pass", " succeeds"] {
        if let Some(stripped) = candidate.strip_suffix(suffix) {
            candidate = stripped.trim_end();
            break;
        }
    }
    if looks_like_shell_command(candidate) && !contains_cjk(candidate) {
        return Some(candidate.to_string());
    }
    None
}

fn looks_like_shell_command(s: &str) -> bool {
    let s = s.trim();
    if s.is_empty() || s.contains('\n') {
        return false;
    }
    let first = s.split_whitespace().next().unwrap_or("");
    let bin = first.rsplit(['/', '\\']).next().unwrap_or(first);
    let bin_lower = bin.to_ascii_lowercase();
    matches!(
        bin_lower.as_str(),
        "cargo"
            | "npm"
            | "pnpm"
            | "yarn"
            | "npx"
            | "bun"
            | "pytest"
            | "python"
            | "python3"
            | "go"
            | "make"
            | "just"
            | "sh"
            | "bash"
            | "cmd"
            | "pwsh"
            | "powershell"
            | "ctest"
            | "mvn"
            | "gradle"
            | "dotnet"
            | "tsc"
            | "eslint"
            | "vitest"
            | "jest"
            | "rustc"
            | "git"
            | "true"
            | "false"
            | "test"
            | "echo"
            | "exit"
    ) || first.starts_with("./")
        || first.starts_with(".\\")
}

fn contains_cjk(s: &str) -> bool {
    s.chars()
        .any(|c| matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3000..=0x303F))
}

/// 归一化细节文本：剥离临时目录前缀、任务工作区随机 ID、时间戳与行/列号。
pub fn normalize_signature_detail(input: &str) -> String {
    let lowered = input.replace('\\', "/").to_lowercase();
    let tokens: Vec<String> = lowered
        .split_whitespace()
        .map(normalize_token)
        .filter(|t| !t.is_empty())
        .collect();
    tokens.join(" ")
}

fn normalize_token(tok: &str) -> String {
    let trimmed = tok.trim_matches(|c| matches!(c, ',' | ';' | '(' | ')' | '[' | ']' | '"' | '\''));
    if looks_like_timestamp(trimmed) {
        return "<time>".into();
    }
    // 去掉 `line` / `行` 后紧跟的纯数字不单独处理，先剥离 `path:123:45` 或 `path:123` 里的行/列号。
    let mut s = strip_temp_prefixes(trimmed);
    s = strip_line_col_suffix(&s);
    if s.chars().all(|c| c.is_ascii_digit()) && s.len() >= 2 {
        return "<num>".into();
    }
    s
}

fn looks_like_timestamp(s: &str) -> bool {
    // 2026-12-01t08:10:00z / 2026-12-01 / 08:10:00.123
    let bytes = s.as_bytes();
    let is_iso_date = bytes.len() >= 10
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(u8::is_ascii_digit);
    let is_hms = bytes.len() >= 8
        && bytes[0..2].iter().all(u8::is_ascii_digit)
        && bytes[2] == b':'
        && bytes[3..5].iter().all(u8::is_ascii_digit)
        && bytes[5] == b':'
        && bytes[6..8].iter().all(u8::is_ascii_digit);
    is_iso_date || is_hms
}

fn strip_temp_prefixes(s: &str) -> String {
    for marker in [
        "/tmp/",
        "/private/tmp/",
        "/var/folders/",
        "/temp/",
        "/appdata/local/temp/",
        "/work/task_",
        "/tasks/task_",
    ] {
        if let Some(pos) = s.find(marker) {
            let after = &s[pos + marker.len()..];
            // 跳过紧跟着临时目录的一层随机目录名（例如 `.tmpAbCd12/` 或 `task_019.../`）
            if let Some(slash) = after.find('/') {
                return format!("<tmp>/{}", &after[slash + 1..]);
            }
            return "<tmp>".into();
        }
    }
    s.to_string()
}

fn strip_line_col_suffix(s: &str) -> String {
    // 把 `src/foo.rs:123:45` 或 `src/foo.rs:123` 归一化成 `src/foo.rs:<line>`
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() >= 2
        && parts
            .last()
            .is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    {
        let mut cut = parts.len() - 1;
        while cut > 0 && !parts[cut].is_empty() && parts[cut].chars().all(|c| c.is_ascii_digit()) {
            cut -= 1;
        }
        let head = parts[..=cut].join(":");
        if !head.is_empty() {
            return format!("{head}:<line>");
        }
    }
    s.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NewTask;
    use sa_protocol::{ModelTier, Sender};
    use sa_store::Store;

    #[test]
    fn signature_normalization_ignores_temp_dir_timestamps_and_line_numbers() {
        let a = make_failure_signature(
            FailureCode::Test,
            "2026-12-01T08:10:01Z /tmp/.tmpAbc123/src/lib.rs:42:9 assertion failed",
        );
        let b = make_failure_signature(
            FailureCode::Test,
            "2026-12-02T19:44:55Z /tmp/.tmpXyz999/src/lib.rs:88:17 assertion failed",
        );
        assert_eq!(a.detail_hash, b.detail_hash);
        assert_eq!(a.code, FailureCode::Test);
    }

    #[test]
    fn finished_node_verdict_is_immutable_and_can_only_become_reported() {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        let bot = engine.create_bot("主控", ModelTier::Mid, "").unwrap();
        let room = engine.create_room("开发").unwrap();
        engine.add_room_member(&room.id, &bot.id).unwrap();
        let task = engine
            .create_task(NewTask {
                room_id: room.id.clone(),
                title: "节点不可变测试".into(),
                scope: "验证结束节点不可篡改".into(),
                acceptance: String::new(),
                owner_bot_id: Some(bot.id.clone()),
                created_by: Sender::User,
                workspace: String::new(),
            })
            .unwrap();

        let node = engine
            .create_node(NewNode {
                source_kind: NodeSourceKind::TaskRun,
                source_id: "run_1".into(),
                room_id: room.id,
                task_id: Some(task.id.clone()),
                step_id: Some("s1".into()),
                bot_id: bot.id,
                version_id: String::new(),
                model_tier: None,
                retry_of: None,
                state: NodeState::Running,
            })
            .unwrap();

        let sig = make_failure_signature(FailureCode::Build, "error[E0308]: mismatched types");
        let finished = engine
            .finish_node(
                &node.id,
                NodeFinish {
                    state: NodeState::Failed,
                    verdict: NodeVerdict::Failure,
                    verdict_note: "编译失败".into(),
                    signatures: vec![sig.clone()],
                    cost: 0.12,
                    trajectory_path: String::new(),
                },
            )
            .unwrap();
        assert_eq!(finished.verdict, Some(NodeVerdict::Failure));
        assert_eq!(finished.signatures, vec![sig]);

        // 再次修改结论：被拒。
        assert!(engine
            .finish_node(
                &node.id,
                NodeFinish {
                    state: NodeState::Succeeded,
                    verdict: NodeVerdict::Success,
                    verdict_note: "强行改成功".into(),
                    signatures: vec![],
                    cost: 0.0,
                    trajectory_path: String::new(),
                },
            )
            .is_err());

        // 改回 Running：被拒。
        assert!(engine.set_node_state(&node.id, NodeState::Running).is_err());

        // 标为已回报：允许，且结论保留。
        let reported = engine.mark_node_reported(&node.id).unwrap();
        assert_eq!(reported.state, NodeState::Reported);
        assert_eq!(reported.verdict, Some(NodeVerdict::Failure));

        // 失败签名已计入 failure_signatures 表。
        let sigs = engine
            .list_failure_signatures(Some(FailureCode::Build), 10)
            .unwrap();
        assert_eq!(sigs.len(), 1);
        assert_eq!(sigs[0].count, 1);
    }

    #[test]
    fn recover_runs_reconciles_stranded_active_node_for_terminal_run() {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        let bot = engine.create_bot("主控", ModelTier::Mid, "").unwrap();
        let room = engine.create_room("开发").unwrap();
        engine.add_room_member(&room.id, &bot.id).unwrap();
        engine.add_room_member(&room.id, &bot.id).unwrap();
        let task = engine
            .create_task(NewTask {
                room_id: room.id.clone(),
                title: "孤儿节点恢复测试".into(),
                scope: "验证运行已结束但节点遗留 running 时重启能修复".into(),
                acceptance: String::new(),
                owner_bot_id: Some(bot.id.clone()),
                created_by: Sender::User,
                workspace: String::new(),
            })
            .unwrap();
        let (run, _, _) = engine.start_run(&task.id, &bot.id).unwrap();
        let node = engine
            .create_node(NewNode {
                source_kind: NodeSourceKind::TaskRun,
                source_id: run.id.to_string(),
                room_id: room.id,
                task_id: Some(task.id.clone()),
                step_id: Some("s1".into()),
                bot_id: bot.id,
                version_id: String::new(),
                model_tier: None,
                retry_of: None,
                state: NodeState::Running,
            })
            .unwrap();
        // 模拟 finish_run 已提交但节点未写完就进程退出
        engine
            .finish_run(
                &run.id,
                crate::RunOutcome {
                    state: sa_protocol::RunState::Succeeded,
                    report: None,
                    error: None,
                    task_state: Some(sa_protocol::TaskState::Review),
                    note: "done".into(),
                    artifacts: None,
                },
            )
            .unwrap();
        assert!(!engine.get_node(&node.id).unwrap().state.is_finished());

        engine.recover_runs().unwrap();

        let reconciled = engine.get_node(&node.id).unwrap();
        assert!(reconciled.state.is_finished());
        assert_eq!(reconciled.state, NodeState::Succeeded);
        assert_eq!(reconciled.verdict, Some(NodeVerdict::Partial));
        assert!(reconciled.ended_at.is_some());
    }
}
