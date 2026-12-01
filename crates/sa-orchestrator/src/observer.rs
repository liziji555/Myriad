//! 节点观察器与 14 种失败签名分类（01 主控与执行 第 4、4.1 节）：
//! 每个节点结束时按顺序运行：
//! 1. 客观检查（步骤 `check` 命令、退出码、测试结果、构建结果、运行状态）
//! 2. 范围检查（实际改动文件是否超出计划步骤的 `touches`，超出记 `F-SCOPE`）
//! 3. 行为检查（同一工具同参数连续 ≥3 次 `F-LOOP`、20 步内无新产出 `F-NO-PROGRESS`、引用不存在路径 `F-BAD-PATH`）
//! 4. 观察器插件（P2-9 接入点，只能补充意见，不能推翻第 1 步客观失败）

use sa_engine::make_failure_signature;
use sa_protocol::{
    FailureCode, FailureSignature, NodeVerdict, ReportStatus, RunState, StepState, ToolStep,
};
use std::collections::HashSet;

/// 连续相同工具调用达到该次数即判定为转圈（`F-LOOP`）。
pub const LOOP_THRESHOLD: usize = 3;
/// 连续这么多步没有任何实质产出即判定为无进展（`F-NO-PROGRESS`）。
pub const NO_PROGRESS_THRESHOLD: usize = 20;

/// 步骤显式验收命令（`check`）的客观执行结果。
#[derive(Debug, Clone, Default)]
pub struct CheckOutcome {
    pub command: String,
    pub exit_code: Option<i32>,
    pub output: String,
    pub timed_out: bool,
}

/// 节点运行中记录的一次工具调用（供行为检查使用）。
#[derive(Debug, Clone)]
pub struct ObservedToolCall {
    pub tool: String,
    /// 规范化后的调用入参（用于判断「同一工具同样参数」）。
    pub input_key: String,
    pub state: StepState,
    pub output: String,
    /// 这一步是否产生了新进展（写入文件、更新计划、产生新交付物等）。
    pub made_progress: bool,
}

impl ObservedToolCall {
    /// 从已落盘的消息 `ToolStep` 构造行为观察记录。
    pub fn from_tool_step(step: &ToolStep) -> Self {
        let made_progress = step.state == StepState::Ok
            && matches!(
                step.tool.as_str(),
                "write" | "edit" | "multi_edit" | "plan_update" | "git_push" | "open_pr" | "report"
            );
        Self {
            tool: step.tool.clone(),
            input_key: step.title.trim().to_string(),
            state: step.state,
            output: step.output.clone().unwrap_or_default(),
            made_progress,
        }
    }
}

/// 观察器插件（P2-9 接入）返回的补充评审结果。
#[derive(Debug, Clone)]
pub struct ObserverPluginJudgement {
    pub verdict: NodeVerdict,
    pub signatures: Vec<FailureSignature>,
    pub notes: String,
}

/// 喂给观察器的全部客观事实。
#[derive(Debug, Clone, Default)]
pub struct ObservationInput {
    pub run_state: Option<RunState>,
    pub report_status: Option<ReportStatus>,
    pub error: Option<String>,
    pub halt_reason: Option<String>,
    pub user_reject_note: Option<String>,
    pub check: Option<CheckOutcome>,
    pub touches: Vec<String>,
    pub changed_files: Vec<String>,
    pub tool_calls: Vec<ObservedToolCall>,
    pub plugin_judgements: Vec<ObserverPluginJudgement>,
}

/// 观察器输出：不可变结论、去重后的失败签名列表与一句话说明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservationResult {
    pub verdict: NodeVerdict,
    pub signatures: Vec<FailureSignature>,
    pub note: String,
}

/// 按 01 第 4 节顺序执行观察：客观检查 → 范围检查 → 行为检查 → 观察器插件。
pub fn observe(input: &ObservationInput) -> ObservationResult {
    let mut signatures: Vec<FailureSignature> = vec![];
    let mut seen: HashSet<(FailureCode, String)> = HashSet::new();
    fn push_sig(
        signatures: &mut Vec<FailureSignature>,
        seen: &mut HashSet<(FailureCode, String)>,
        sig: FailureSignature,
    ) {
        if seen.insert((sig.code, sig.detail_hash.clone())) {
            signatures.push(sig);
        }
    }

    // 1. 客观检查（最高权威：一旦失败，后续插件不能推翻为 Success）
    let mut objective_failed = false;

    if let Some(note) = input
        .user_reject_note
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        objective_failed = true;
        push_sig(
            &mut signatures,
            &mut seen,
            make_failure_signature(FailureCode::UserReject, note),
        );
    }

    if let Some(check) = &input.check {
        if check.timed_out {
            objective_failed = true;
            push_sig(
                &mut signatures,
                &mut seen,
                make_failure_signature(
                    FailureCode::Timeout,
                    &format!("验收命令超时：{}", check.command),
                ),
            );
        } else if let Some(code) = check.exit_code {
            if code != 0 {
                objective_failed = true;
                let detail = format!(
                    "{} (exit {}): {}",
                    check.command,
                    code,
                    first_meaningful_line(&check.output)
                );
                let kind = classify_command_failure(&check.command, &check.output);
                push_sig(
                    &mut signatures,
                    &mut seen,
                    make_failure_signature(kind, &detail),
                );
            }
        }
    }

    if let Some(halt) = input
        .halt_reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        objective_failed = true;
        let kind = classify_text_failure(halt);
        push_sig(
            &mut signatures,
            &mut seen,
            make_failure_signature(kind, halt),
        );
    }

    if let Some(err) = input
        .error
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        objective_failed = true;
        let kind = classify_text_failure(err);
        push_sig(
            &mut signatures,
            &mut seen,
            make_failure_signature(kind, err),
        );
    }

    match input.run_state {
        Some(RunState::Failed) => {
            objective_failed = true;
        }
        Some(RunState::Cancelled) if input.halt_reason.is_some() => {
            objective_failed = true;
        }
        _ => {}
    }

    if matches!(input.report_status, Some(ReportStatus::Blocked)) {
        objective_failed = true;
    }

    // 扫描执行过程中失败的工具调用（含审批被拒、路径不存在、测试/构建失败、通用工具错）
    for call in &input.tool_calls {
        if matches!(call.state, StepState::Error | StepState::Denied) {
            if let Some(sig) = classify_tool_call_failure(call) {
                // 失败的测试/构建命令若没有被后续同类成功修正，仍记入签名
                push_sig(&mut signatures, &mut seen, sig);
            }
        }
    }

    // 2. 范围检查（touches vs changed_files）
    if !input.touches.is_empty() && !input.changed_files.is_empty() {
        let out_of_scope: Vec<&str> = input
            .changed_files
            .iter()
            .map(String::as_str)
            .filter(|file| !file_within_touches(file, &input.touches))
            .collect();
        if !out_of_scope.is_empty() {
            push_sig(
                &mut signatures,
                &mut seen,
                make_failure_signature(
                    FailureCode::Scope,
                    &format!("改动超出计划范围：{}", out_of_scope.join(", ")),
                ),
            );
        }
    }

    // 3. 行为检查（F-LOOP / F-NO-PROGRESS / F-BAD-PATH）
    if let Some(loop_detail) = detect_loop(&input.tool_calls) {
        push_sig(
            &mut signatures,
            &mut seen,
            make_failure_signature(FailureCode::Loop, &loop_detail),
        );
    }
    if let Some(stall_detail) = detect_no_progress(&input.tool_calls) {
        push_sig(
            &mut signatures,
            &mut seen,
            make_failure_signature(FailureCode::NoProgress, &stall_detail),
        );
    }
    for call in &input.tool_calls {
        if is_bad_path_text(&call.output) {
            push_sig(
                &mut signatures,
                &mut seen,
                make_failure_signature(
                    FailureCode::BadPath,
                    &format!(
                        "{} 引用不存在的路径或符号：{}",
                        call.tool,
                        first_meaningful_line(&call.output)
                    ),
                ),
            );
        }
    }

    // 若客观判定失败但前面没有命中任何具体签名，兜底记 F-OTHER。
    if objective_failed && signatures.is_empty() {
        let detail = input
            .error
            .as_deref()
            .or(input.halt_reason.as_deref())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("节点未按预期完成");
        push_sig(
            &mut signatures,
            &mut seen,
            make_failure_signature(FailureCode::Other, detail),
        );
    }

    let mut verdict = if objective_failed {
        NodeVerdict::Failure
    } else if matches!(input.report_status, Some(ReportStatus::NeedsInput))
        || matches!(
            input.run_state,
            Some(RunState::Cancelled | RunState::Interrupted)
        )
        || !signatures.is_empty()
    {
        NodeVerdict::Partial
    } else {
        NodeVerdict::Success
    };

    // 4. 观察器插件（只能补充意见和签名，不能推翻第 1 步的客观失败）
    let mut plugin_notes: Vec<String> = vec![];
    for judge in &input.plugin_judgements {
        for sig in &judge.signatures {
            push_sig(&mut signatures, &mut seen, sig.clone());
        }
        if !judge.notes.trim().is_empty() {
            plugin_notes.push(judge.notes.trim().to_string());
        }
        match (objective_failed, verdict, judge.verdict) {
            // 客观已失败：禁止任何插件推翻为 Success。
            (true, _, _) => verdict = NodeVerdict::Failure,
            (false, NodeVerdict::Success, NodeVerdict::Partial) => verdict = NodeVerdict::Partial,
            (false, NodeVerdict::Success | NodeVerdict::Partial, NodeVerdict::Failure) => {
                verdict = NodeVerdict::Failure
            }
            _ => {}
        }
    }

    let note = build_verdict_note(verdict, &signatures, &plugin_notes);
    ObservationResult {
        verdict,
        signatures,
        note,
    }
}

fn build_verdict_note(
    verdict: NodeVerdict,
    signatures: &[FailureSignature],
    plugin_notes: &[String],
) -> String {
    let mut parts: Vec<String> = vec![];
    match verdict {
        NodeVerdict::Success => parts.push("检查通过".into()),
        NodeVerdict::Partial => {
            if signatures.is_empty() {
                parts.push("部分完成".into());
            } else {
                let codes: Vec<&str> = signatures.iter().map(|s| s.code.as_str()).collect();
                parts.push(format!("部分完成（{}）", codes.join("、")));
            }
        }
        NodeVerdict::Failure => {
            let codes: Vec<&str> = signatures.iter().map(|s| s.code.as_str()).collect();
            if codes.is_empty() {
                parts.push("执行失败".into());
            } else {
                parts.push(format!("执行失败（{}）", codes.join("、")));
            }
        }
    }
    if !plugin_notes.is_empty() {
        parts.push(plugin_notes.join("；"));
    }
    parts.join("：")
}

/// 检查实际改动文件路径是否落在计划的 `touches` 任一前缀内（带路径边界校验）。
pub fn file_within_touches(file: &str, touches: &[String]) -> bool {
    let file = normalize_rel_path(file);
    touches.iter().any(|allowed| {
        let allowed = normalize_rel_path(allowed);
        if allowed.is_empty() || allowed == "." || allowed == "*" {
            return true;
        }
        if let Some(prefix) = allowed.strip_suffix("/*") {
            return file == prefix || file.starts_with(&format!("{prefix}/"));
        }
        if let Some(prefix) = allowed.strip_suffix("/**") {
            return file == prefix || file.starts_with(&format!("{prefix}/"));
        }
        file == allowed || file.starts_with(&format!("{allowed}/"))
    })
}

fn normalize_rel_path(p: &str) -> String {
    p.trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_end_matches('/')
        .to_string()
}

fn detect_loop(calls: &[ObservedToolCall]) -> Option<String> {
    let mut run_len = 0usize;
    let mut prev: Option<(&str, &str)> = None;
    for call in calls {
        let key = (call.tool.as_str(), call.input_key.as_str());
        if prev == Some(key) {
            run_len += 1;
            if run_len >= LOOP_THRESHOLD {
                return Some(format!(
                    "工具 {} 携带相同参数连续调用 {} 次：{}",
                    call.tool, run_len, call.input_key
                ));
            }
        } else {
            prev = Some(key);
            run_len = 1;
        }
    }
    None
}

fn detect_no_progress(calls: &[ObservedToolCall]) -> Option<String> {
    let mut stale = 0usize;
    for call in calls {
        if call.made_progress {
            stale = 0;
        } else {
            stale += 1;
            if stale >= NO_PROGRESS_THRESHOLD {
                return Some(format!("连续 {stale} 步工具调用没有产生新产出"));
            }
        }
    }
    None
}

fn classify_command_failure(command: &str, output: &str) -> FailureCode {
    let cmd = command.to_lowercase();
    let out = output.to_lowercase();
    if is_timeout_text(&out) {
        return FailureCode::Timeout;
    }
    if is_perm_text(&out) {
        return FailureCode::Perm;
    }
    if is_bad_path_text(&out) {
        return FailureCode::BadPath;
    }
    if is_build_text(&cmd, &out) {
        return FailureCode::Build;
    }
    if is_test_text(&cmd, &out) {
        return FailureCode::Test;
    }
    FailureCode::Tool
}

fn classify_tool_call_failure(call: &ObservedToolCall) -> Option<FailureSignature> {
    let out = call.output.trim();
    if call.state == StepState::Denied {
        let detail = if out.is_empty() {
            format!("{} 操作未获批准（{}）", call.tool, call.input_key)
        } else {
            format!("{} 操作未获批准：{}", call.tool, first_meaningful_line(out))
        };
        return Some(make_failure_signature(FailureCode::Perm, &detail));
    }
    if call.state != StepState::Error {
        return None;
    }
    let code = if is_timeout_text(out) {
        FailureCode::Timeout
    } else if is_perm_text(out) {
        FailureCode::Perm
    } else if is_bad_path_text(out) {
        FailureCode::BadPath
    } else if is_build_text(&call.input_key, out) {
        FailureCode::Build
    } else if is_test_text(&call.input_key, out) {
        FailureCode::Test
    } else {
        FailureCode::Tool
    };
    let detail = if out.is_empty() {
        format!("工具 {} 执行失败（{}）", call.tool, call.input_key)
    } else {
        format!("工具 {} 失败：{}", call.tool, first_meaningful_line(out))
    };
    Some(make_failure_signature(code, &detail))
}

/// 从错误或看门狗停机文本中归类失败代码（覆盖 14 种签名）。
pub fn classify_text_failure(text: &str) -> FailureCode {
    let low = text.to_lowercase();
    if low.contains("打回") || low.contains("user reject") || low.contains("退回") {
        return FailureCode::UserReject;
    }
    if low.contains("预算")
        || low.contains("额度")
        || low.contains("花费")
        || low.contains("budget")
    {
        return FailureCode::Budget;
    }
    if low.contains("上下文")
        || low.contains("context window")
        || low.contains("context_length")
        || low.contains("token limit")
    {
        return FailureCode::Context;
    }
    if low.contains("转圈") || low.contains("重复") || low.contains("loop") {
        return FailureCode::Loop;
    }
    if low.contains("没有动静")
        || low.contains("无进展")
        || low.contains("no progress")
        || low.contains("连续调用了")
    {
        return FailureCode::NoProgress;
    }
    if is_timeout_text(&low) {
        return FailureCode::Timeout;
    }
    if is_perm_text(&low) {
        return FailureCode::Perm;
    }
    if is_bad_path_text(&low) {
        return FailureCode::BadPath;
    }
    if is_build_text("", &low) {
        return FailureCode::Build;
    }
    if is_test_text("", &low) {
        return FailureCode::Test;
    }
    if low.contains("模型")
        || low.contains("provider")
        || low.contains("rate limit")
        || low.contains("http 4")
        || low.contains("http 5")
        || low.contains("json")
        || low.contains("截断")
        || low.contains("api key")
        || low.contains("密钥")
    {
        return FailureCode::Model;
    }
    if low.contains("工具") || low.contains("插件") || low.contains("mcp") {
        return FailureCode::Tool;
    }
    FailureCode::Other
}

fn is_timeout_text(s: &str) -> bool {
    let low = s.to_lowercase();
    low.contains("超时")
        || low.contains("timed out")
        || low.contains("timeout")
        || low.contains("deadline exceeded")
}

fn is_perm_text(s: &str) -> bool {
    let low = s.to_lowercase();
    low.contains("没有批准")
        || low.contains("拒绝")
        || low.contains("权限")
        || low.contains("permission denied")
        || low.contains("access denied")
        || low.contains("forbidden")
        || low.contains("围栏")
}

fn is_bad_path_text(s: &str) -> bool {
    let low = s.to_lowercase();
    low.contains("no such file or directory")
        || low.contains("enoent")
        || low.contains("cannot find file")
        || low.contains("cannot find module")
        || low.contains("cannot find value")
        || low.contains("cannot find type")
        || low.contains("unresolved import")
        || low.contains("找不到文件")
        || low.contains("文件不存在")
        || low.contains("目录不存在")
        || low.contains("路径不存在")
}

fn is_build_text(cmd: &str, out: &str) -> bool {
    let cmd = cmd.to_lowercase();
    let out = out.to_lowercase();
    out.contains("error[e")
        || out.contains("could not compile")
        || out.contains("error ts")
        || out.contains("syntaxerror")
        || out.contains("build failed")
        || out.contains("编译失败")
        || out.contains("构建失败")
        || ((cmd.contains("cargo build")
            || cmd.contains("cargo check")
            || cmd.contains("npm run build")
            || cmd.contains("tsc"))
            && out.contains("error"))
}

fn is_test_text(cmd: &str, out: &str) -> bool {
    let cmd = cmd.to_lowercase();
    let out = out.to_lowercase();
    out.contains("test result: failed")
        || out.contains("assertion failed")
        || out.contains("assertion `")
        || out.contains("tests failed")
        || out.contains("测试失败")
        || cmd.contains("cargo test")
        || cmd.contains("npm test")
        || cmd.contains("vitest")
        || cmd.contains("pytest")
        || cmd.contains("jest")
}

fn first_meaningful_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .chars()
        .take(160)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_code(result: &ObservationResult, code: FailureCode) -> bool {
        result.signatures.iter().any(|s| s.code == code)
    }

    #[test]
    fn recognizes_f_test() {
        let res = observe(&ObservationInput {
            check: Some(CheckOutcome {
                command: "cargo test -p sa-engine".into(),
                exit_code: Some(101),
                output: "test result: FAILED. 1 passed; 1 failed".into(),
                timed_out: false,
            }),
            ..Default::default()
        });
        assert_eq!(res.verdict, NodeVerdict::Failure);
        assert!(has_code(&res, FailureCode::Test));
    }

    #[test]
    fn recognizes_f_build() {
        let res = observe(&ObservationInput {
            check: Some(CheckOutcome {
                command: "cargo check".into(),
                exit_code: Some(101),
                output: "error[E0308]: mismatched types\nerror: could not compile `sa-engine`"
                    .into(),
                timed_out: false,
            }),
            ..Default::default()
        });
        assert_eq!(res.verdict, NodeVerdict::Failure);
        assert!(has_code(&res, FailureCode::Build));
    }

    #[test]
    fn recognizes_f_timeout() {
        let res = observe(&ObservationInput {
            check: Some(CheckOutcome {
                command: "cargo test --workspace".into(),
                exit_code: None,
                output: "command timed out after 60s".into(),
                timed_out: true,
            }),
            ..Default::default()
        });
        assert_eq!(res.verdict, NodeVerdict::Failure);
        assert!(has_code(&res, FailureCode::Timeout));
    }

    #[test]
    fn recognizes_f_loop() {
        let calls = (0..3)
            .map(|_| ObservedToolCall {
                tool: "grep".into(),
                input_key: r#"{"pattern":"foo"}"#.into(),
                state: StepState::Ok,
                output: "no matches".into(),
                made_progress: false,
            })
            .collect();
        let res = observe(&ObservationInput {
            tool_calls: calls,
            ..Default::default()
        });
        assert_eq!(res.verdict, NodeVerdict::Partial);
        assert!(has_code(&res, FailureCode::Loop));
    }

    #[test]
    fn recognizes_f_no_progress() {
        let calls = (0..20)
            .map(|i| ObservedToolCall {
                tool: "read".into(),
                input_key: format!("file_{i}.rs"),
                state: StepState::Ok,
                output: "ok".into(),
                made_progress: false,
            })
            .collect();
        let res = observe(&ObservationInput {
            tool_calls: calls,
            ..Default::default()
        });
        assert_eq!(res.verdict, NodeVerdict::Partial);
        assert!(has_code(&res, FailureCode::NoProgress));
    }

    #[test]
    fn recognizes_f_scope() {
        let res = observe(&ObservationInput {
            touches: vec!["crates/sa-engine".into()],
            changed_files: vec!["crates/sa-engine/src/plans.rs".into(), "Cargo.lock".into()],
            ..Default::default()
        });
        assert_eq!(res.verdict, NodeVerdict::Partial);
        assert!(has_code(&res, FailureCode::Scope));
        assert!(res.signatures[0].detail.contains("Cargo.lock"));
    }

    #[test]
    fn recognizes_f_bad_path() {
        let res = observe(&ObservationInput {
            tool_calls: vec![ObservedToolCall {
                tool: "read".into(),
                input_key: "src/nonexistent.rs".into(),
                state: StepState::Error,
                output: "No such file or directory: src/nonexistent.rs".into(),
                made_progress: false,
            }],
            ..Default::default()
        });
        assert!(has_code(&res, FailureCode::BadPath));
    }

    #[test]
    fn recognizes_f_perm() {
        let res = observe(&ObservationInput {
            tool_calls: vec![ObservedToolCall {
                tool: "shell".into(),
                input_key: "git push".into(),
                state: StepState::Denied,
                output: "用户没有批准该操作".into(),
                made_progress: false,
            }],
            ..Default::default()
        });
        assert!(has_code(&res, FailureCode::Perm));
    }

    #[test]
    fn recognizes_f_tool() {
        let res = observe(&ObservationInput {
            tool_calls: vec![ObservedToolCall {
                tool: "mcp__jira".into(),
                input_key: "create_issue".into(),
                state: StepState::Error,
                output: "upstream plugin crashed with broken pipe".into(),
                made_progress: false,
            }],
            ..Default::default()
        });
        assert!(has_code(&res, FailureCode::Tool));
    }

    #[test]
    fn recognizes_f_model() {
        let res = observe(&ObservationInput {
            run_state: Some(RunState::Failed),
            error: Some("模型服务返回 HTTP 502 Bad Gateway".into()),
            ..Default::default()
        });
        assert_eq!(res.verdict, NodeVerdict::Failure);
        assert!(has_code(&res, FailureCode::Model));
    }

    #[test]
    fn recognizes_f_context() {
        let res = observe(&ObservationInput {
            run_state: Some(RunState::Failed),
            error: Some("任务的对话太长，已经放不进模型的上下文窗口。".into()),
            ..Default::default()
        });
        assert_eq!(res.verdict, NodeVerdict::Failure);
        assert!(has_code(&res, FailureCode::Context));
    }

    #[test]
    fn recognizes_f_budget() {
        let res = observe(&ObservationInput {
            run_state: Some(RunState::Cancelled),
            halt_reason: Some("这个任务的花费超过预算上限，已停下".into()),
            ..Default::default()
        });
        assert_eq!(res.verdict, NodeVerdict::Failure);
        assert!(has_code(&res, FailureCode::Budget));
    }

    #[test]
    fn recognizes_f_user_reject() {
        let res = observe(&ObservationInput {
            user_reject_note: Some("测试名改错了，请改回原名".into()),
            ..Default::default()
        });
        assert_eq!(res.verdict, NodeVerdict::Failure);
        assert!(has_code(&res, FailureCode::UserReject));
    }

    #[test]
    fn recognizes_f_other() {
        let res = observe(&ObservationInput {
            run_state: Some(RunState::Failed),
            error: Some("发生了未分类的奇怪状况".into()),
            ..Default::default()
        });
        assert_eq!(res.verdict, NodeVerdict::Failure);
        assert!(has_code(&res, FailureCode::Other));
    }

    #[test]
    fn plugin_judgement_cannot_override_objective_failure() {
        let res = observe(&ObservationInput {
            check: Some(CheckOutcome {
                command: "cargo test".into(),
                exit_code: Some(101),
                output: "test result: FAILED".into(),
                timed_out: false,
            }),
            plugin_judgements: vec![ObserverPluginJudgement {
                verdict: NodeVerdict::Success,
                signatures: vec![],
                notes: "代码风格很好".into(),
            }],
            ..Default::default()
        });
        assert_eq!(res.verdict, NodeVerdict::Failure);
        assert!(has_code(&res, FailureCode::Test));
        assert!(res.note.contains("代码风格很好"));
    }

    #[test]
    fn all_14_failure_codes_are_covered_and_round_trip() {
        assert_eq!(FailureCode::ALL.len(), 14);
        for code in FailureCode::ALL {
            assert_eq!(FailureCode::parse(code.as_str()), Some(code));
        }
    }
}
