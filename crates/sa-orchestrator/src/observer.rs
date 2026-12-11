//! 节点观察器与 14 种失败签名分类（01 主控与执行 第 4、4.1 节）：
//! 每个节点结束时按顺序运行：
//! 1. 客观检查（步骤 `check` 命令、退出码、测试结果、构建结果、运行状态）
//! 2. 范围检查（实际改动文件是否超出计划步骤的 `touches`，超出记 `F-SCOPE`）
//! 3. 行为检查（同一工具同参数连续 ≥3 次 `F-LOOP`、20 步内无新产出 `F-NO-PROGRESS`、引用不存在路径 `F-BAD-PATH`）
//! 4. 观察器插件（P2-9 接入点，只能补充意见，不能推翻第 1 步客观失败）

use sa_engine::make_failure_signature;
use sa_protocol::plugin::{
    ObjectiveSummary, ObserverJudgeParams, ObserverJudgeResult, ObserverVerdict,
};
use sa_protocol::{
    FailureCode, FailureSignature, NodeVerdict, ReportStatus, RunState, StepState, ToolStep,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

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

/// 内存中记录的一次工具调用元信息（不落盘原始参数，仅保存规范化指纹与简短命令标识）。
#[derive(Debug, Clone)]
pub struct ObservedCallMeta {
    pub call_id: String,
    pub tool: String,
    pub input_key: String,
    pub command: String,
}

/// 节点运行中记录的一次工具调用（供行为检查使用）。
#[derive(Debug, Clone)]
pub struct ObservedToolCall {
    pub tool: String,
    /// 规范化后的调用入参指纹（用于判断「同一工具同样参数」及重跑通过比对）。
    pub input_key: String,
    /// 命令或调用身份（例如 shell 的命令名），用于区分失败签名来源。
    pub command: String,
    pub state: StepState,
    pub output: String,
    /// 这一步是否产生了新进展（写入文件、更新计划、产生新交付物等）。
    pub made_progress: bool,
}

impl ObservedToolCall {
    /// 从已落盘的消息 `ToolStep` 构造行为观察记录（附带可选的内存调用指纹）。
    pub fn from_tool_step(step: &ToolStep) -> Self {
        Self::from_tool_step_with_meta(step, None)
    }

    pub fn from_tool_step_with_meta(step: &ToolStep, meta: Option<&ObservedCallMeta>) -> Self {
        let made_progress = step.state == StepState::Ok
            && matches!(
                step.tool.as_str(),
                "write" | "edit" | "multi_edit" | "plan_update" | "git_push" | "open_pr" | "report"
            );
        let input_key = meta
            .map(|m| m.input_key.clone())
            .unwrap_or_else(|| canonical_arg_fingerprint(step.title.trim()));
        let command = meta
            .map(|m| m.command.clone())
            .unwrap_or_else(|| step.title.trim().to_string());
        Self {
            tool: step.tool.clone(),
            input_key,
            command,
            state: step.state,
            output: step.output.clone().unwrap_or_default(),
            made_progress,
        }
    }
}

/// 为工具原始入参生成规范化指纹（递归排序 JSON 键后取 SHA-256 前 16 位十六进制），
/// 既避免展示标题丢失目录等参数导致误报 `F-LOOP`，又不在指纹里保留原始入参文本。
pub fn canonical_arg_fingerprint(arguments: &str) -> String {
    let canonical = match serde_json::from_str::<serde_json::Value>(arguments) {
        Ok(value) => canonicalize_json(&value),
        Err(_) => arguments.trim().to_string(),
    };
    let mut hasher = Sha256::new();
    hasher.update(canonical.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(19);
    hex.push_str("fp:");
    for byte in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

fn canonicalize_json(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(map) => {
            let sorted: BTreeMap<&String, String> =
                map.iter().map(|(k, v)| (k, canonicalize_json(v))).collect();
            let mut out = String::from("{");
            for (i, (k, v)) in sorted.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let _ = serde_json::to_string(k).map(|ks| out.push_str(&ks));
                out.push(':');
                out.push_str(v);
            }
            out.push('}');
            out
        }
        serde_json::Value::Array(items) => {
            let mut out = String::from("[");
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&canonicalize_json(item));
            }
            out.push(']');
            out
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// 提取供失败签名使用的简短命令/调用标识（不带原始大段参数）。
pub fn extract_call_identity(tool: &str, title: &str, arguments: &str) -> String {
    if matches!(tool, "shell" | "bg_shell_start") {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(arguments) {
            if let Some(cmd) = val.get("command").and_then(serde_json::Value::as_str) {
                let first_line = cmd
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("");
                if !first_line.is_empty() {
                    return first_line.chars().take(120).collect();
                }
            }
        }
    }
    title.trim().chars().take(120).collect()
}

/// 从计划步骤的 `check` 字段提取可执行命令；纯文字验收标准返回 `None`（单一实现位于 `sa_engine`）。
pub use sa_engine::extract_executable_check;

/// 观察器插件（P2-9 接入）返回的补充评审结果。
#[derive(Debug, Clone)]
pub struct ObserverPluginJudgement {
    pub verdict: NodeVerdict,
    pub signatures: Vec<FailureSignature>,
    pub notes: String,
}

/// 喂给观察器的全部客观事实。
/// 终端错误（`ObservationInput::error`）的来源：用于隔离模型/Harness 鉴权故障与 Stop 钩子等应用验证反馈。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerminalErrorSource {
    /// 未标明来源的终端错误（按通用文本归类，不走模型凭证优先判定）。
    #[default]
    Unknown,
    /// 来自内置模型服务或外部执行 harness（Codex / ClaudeCode 等）的终端错误。
    ModelOrHarness,
    /// 来自 Stop 钩子验证失败等应用层测试/校验反馈。
    VerificationHook,
}

#[derive(Debug, Clone, Default)]
pub struct ObservationInput {
    pub run_state: Option<RunState>,
    pub report_status: Option<ReportStatus>,
    pub error: Option<String>,
    pub error_source: TerminalErrorSource,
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
                    first_diagnostic_line(&check.output)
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
        let kind = match input.error_source {
            TerminalErrorSource::ModelOrHarness if is_model_credential_error(err) => {
                FailureCode::Model
            }
            TerminalErrorSource::VerificationHook => classify_command_failure("stop hook", err),
            _ => classify_text_failure(err),
        };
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

    // 记录每个 `(tool, input_key)` 最后一次成功的位置：同类检查在后续重跑通过后，不再把先前的失败记成未解决签名。
    let mut last_ok_index: HashMap<(&str, &str), usize> = HashMap::new();
    for (idx, call) in input.tool_calls.iter().enumerate() {
        if call.state == StepState::Ok {
            last_ok_index.insert((call.tool.as_str(), call.input_key.as_str()), idx);
        }
    }

    // 扫描执行过程中失败的工具调用（含审批被拒、路径不存在、测试/构建失败、通用工具错）
    for (idx, call) in input.tool_calls.iter().enumerate() {
        if matches!(call.state, StepState::Error | StepState::Denied) {
            if let Some(sig) = classify_tool_call_failure(call) {
                let resolved_later = matches!(
                    sig.code,
                    FailureCode::Test
                        | FailureCode::Build
                        | FailureCode::Timeout
                        | FailureCode::Tool
                        | FailureCode::BadPath
                ) && last_ok_index
                    .get(&(call.tool.as_str(), call.input_key.as_str()))
                    .is_some_and(|&ok_idx| ok_idx > idx);
                if !resolved_later {
                    push_sig(&mut signatures, &mut seen, sig);
                }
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
    for (idx, call) in input.tool_calls.iter().enumerate() {
        if is_bad_path_text(&call.output) {
            let resolved_later = last_ok_index
                .get(&(call.tool.as_str(), call.input_key.as_str()))
                .is_some_and(|&ok_idx| ok_idx > idx);
            if !resolved_later {
                push_sig(
                    &mut signatures,
                    &mut seen,
                    make_failure_signature(
                        FailureCode::BadPath,
                        &format!(
                            "{} 引用不存在的路径或符号：{}",
                            call.tool,
                            first_diagnostic_line(&call.output)
                        ),
                    ),
                );
            }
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

/// 观察器插件的请求：客观结论取前三步算出的结论。
pub fn judge_params(
    node: &str,
    goal: String,
    input: &ObservationInput,
    objective: &ObservationResult,
) -> ObserverJudgeParams {
    ObserverJudgeParams {
        node: node.to_string(),
        goal,
        check: input.check.as_ref().map(|c| c.command.clone()),
        objective: ObjectiveSummary {
            verdict: match objective.verdict {
                NodeVerdict::Success => ObserverVerdict::Success,
                NodeVerdict::Failure => ObserverVerdict::Failure,
                NodeVerdict::Partial => ObserverVerdict::Partial,
            },
            exit_code: input.check.as_ref().and_then(|c| c.exit_code),
            tests: None,
        },
        diff: None,
        trace: None,
    }
}

/// 插件给的签名代码不是 14 种之一时记成 `F-OTHER`，细节里留下插件名和原代码。
pub fn judgement_from_plugin(plugin: &str, result: ObserverJudgeResult) -> ObserverPluginJudgement {
    let verdict = match result.verdict {
        ObserverVerdict::Failure => NodeVerdict::Failure,
        ObserverVerdict::Partial => NodeVerdict::Partial,
        // 看不懂的结论不影响节点结论。
        ObserverVerdict::Success | ObserverVerdict::Other => NodeVerdict::Success,
    };
    let signatures = result
        .signatures
        .iter()
        .map(|sig| match FailureCode::parse(sig.code.trim()) {
            // 用户退回、预算、模型服务错误决定主控是否重试，只认核心自己观察到的。
            Some(code)
                if !matches!(
                    code,
                    FailureCode::UserReject | FailureCode::Budget | FailureCode::Model
                ) =>
            {
                make_failure_signature(code, &sig.detail)
            }
            _ => make_failure_signature(
                FailureCode::Other,
                &format!("{plugin}：{} {}", sig.code, sig.detail),
            ),
        })
        .collect();
    let notes = result
        .notes
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        // 结论里出现钩子否决标记会被交付当成真否决，插件意见里去掉它。
        .map(|n| n.replace(sa_engine::NODE_END_VETO_PREFIX, ""))
        .map(|n| match result.score {
            Some(score) => format!("[评审 {plugin} {score:.2}] {n}"),
            None => format!("[评审 {plugin}] {n}"),
        })
        .unwrap_or_default();
    ObserverPluginJudgement {
        verdict,
        signatures,
        notes,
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
                    "工具 {} 携带相同参数连续调用 {} 次（{}）",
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

/// 一次失败（出错或没获批准）的工具调用的失败签名；成功的是空。
pub fn classify_tool_call_failure(call: &ObservedToolCall) -> Option<FailureSignature> {
    let out = call.output.trim();
    let cmd_identity = if call.command.trim().is_empty() {
        call.tool.as_str()
    } else {
        call.command.trim()
    };
    if call.state == StepState::Denied {
        let diag = first_diagnostic_line(out);
        let detail = if diag.is_empty() {
            format!("{} 操作未获批准（{}）", call.tool, cmd_identity)
        } else {
            format!("{} 操作未获批准（{}）：{}", call.tool, cmd_identity, diag)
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
    } else if is_build_text(cmd_identity, out) {
        FailureCode::Build
    } else if is_test_text(cmd_identity, out) {
        FailureCode::Test
    } else {
        FailureCode::Tool
    };
    let diag = first_diagnostic_line(out);
    let detail = if diag.is_empty() {
        format!("工具 {} 执行失败（{}）", call.tool, cmd_identity)
    } else {
        format!("{} ({})：{}", call.tool, cmd_identity, diag)
    };
    Some(make_failure_signature(code, &detail))
}

/// 判断一段来自模型服务或执行 harness 的终端错误是否属于模型凭证/密钥配置失败。
/// 仅应用于 `ObservationInput::error`（以及已归类为 `FailureCode::Model` 的签名），
/// 不应用于验收命令或工具输出，避免应用级 `401 Unauthorized` 误触发模型鉴权放弃。
pub fn is_model_credential_error(text: &str) -> bool {
    let low = text.to_lowercase();
    low.contains("模型服务拒绝了访问凭证")
        || low.contains("密钥不对")
        || low.contains("invalid api key")
        || low.contains("invalid_api_key")
        || low.contains("authentication failed")
        || low.contains("http 401")
        || low.contains("401 unauthorized")
        || low.contains("没有配置强档模型")
        || low.contains("没有配置均衡档模型")
        || low.contains("没有配置轻量档模型")
        || low.contains("没有配置模型")
        || (low.contains("模型") && low.contains("密钥") && low.contains("没有配置"))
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

/// 从工具或命令输出中挑选代表性的诊断行，跳过 `ShellTool` 合成的「退出码 N」等头行，
/// 避免同退出码、不同根因的失败被合并成同一个签名。
fn first_diagnostic_line(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let meaningful: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| !is_synthetic_status_line(line))
        .collect();
    let picked = meaningful
        .iter()
        .copied()
        .find(|line| looks_like_diagnostic_line(line))
        .or_else(|| meaningful.first().copied())
        .or_else(|| lines.first().copied())
        .unwrap_or("");
    picked.chars().take(160).collect()
}

fn is_synthetic_status_line(line: &str) -> bool {
    let low = line.to_ascii_lowercase();
    line.starts_with("退出码 ")
        || line.starts_with("被信号终止")
        || low.starts_with("exit code")
        || low.starts_with("exit status")
        || low.starts_with("compiling ")
        || low.starts_with("checking ")
        || low.starts_with("finished ")
        || low.starts_with("blocking waiting for file lock")
        || (low.starts_with("running ") && low.contains("test"))
        || line.chars().all(|c| matches!(c, '-' | '=' | '_' | '*'))
}

fn looks_like_diagnostic_line(line: &str) -> bool {
    let low = line.to_ascii_lowercase();
    low.contains("error[")
        || low.contains("error:")
        || low.contains("error ts")
        || low.contains("panicked")
        || low.contains("assertion")
        || low.contains("failed")
        || low.contains("traceback")
        || low.contains("cannot find")
        || low.contains("no such file")
        || low.contains("permission denied")
        || low.contains("syntaxerror")
        || low.contains("unresolved import")
        || low.contains("not found")
        || line.contains("失败")
        || line.contains("报错")
        || line.contains("错误")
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
                input_key: canonical_arg_fingerprint(r#"{"pattern":"foo","path":"src"}"#),
                command: "grep foo".into(),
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
    fn different_directories_for_same_grep_pattern_do_not_trigger_f_loop() {
        let calls = ["src", "tests", "docs"]
            .into_iter()
            .map(|dir| ObservedToolCall {
                tool: "grep".into(),
                input_key: canonical_arg_fingerprint(&format!(
                    r#"{{"pattern":"Config","path":"{dir}"}}"#
                )),
                command: "搜索 Config".into(),
                state: StepState::Ok,
                output: "no matches".into(),
                made_progress: false,
            })
            .collect();
        let res = observe(&ObservationInput {
            tool_calls: calls,
            ..Default::default()
        });
        assert_eq!(res.verdict, NodeVerdict::Success);
        assert!(!has_code(&res, FailureCode::Loop));
    }

    #[test]
    fn unrelated_shell_failures_with_same_exit_code_have_distinct_signatures() {
        let first = observe(&ObservationInput {
            tool_calls: vec![ObservedToolCall {
                tool: "shell".into(),
                input_key: canonical_arg_fingerprint(r#"{"command":"cargo test -p sa-engine"}"#),
                command: "cargo test -p sa-engine".into(),
                state: StepState::Error,
                output: "退出码 101\nrunning 2 tests\nassertion `left == right` failed: expected 1 got 2\ntest result: FAILED.".into(),
                made_progress: false,
            }],
            ..Default::default()
        });
        let second = observe(&ObservationInput {
            tool_calls: vec![ObservedToolCall {
                tool: "shell".into(),
                input_key: canonical_arg_fingerprint(r#"{"command":"cargo test -p sa-engine"}"#),
                command: "cargo test -p sa-engine".into(),
                state: StepState::Error,
                output: "退出码 101\nrunning 2 tests\npanicked at crates/sa-engine/src/plans.rs:12: cycle detected\ntest result: FAILED.".into(),
                made_progress: false,
            }],
            ..Default::default()
        });
        assert_eq!(first.signatures.len(), 1);
        assert_eq!(second.signatures.len(), 1);
        assert_eq!(first.signatures[0].code, FailureCode::Test);
        assert_eq!(second.signatures[0].code, FailureCode::Test);
        assert_ne!(
            first.signatures[0].detail_hash,
            second.signatures[0].detail_hash
        );
    }

    #[test]
    fn passing_rerun_of_same_test_does_not_leave_partial_verdict() {
        let key = canonical_arg_fingerprint(r#"{"command":"cargo test -p sa-engine"}"#);
        let res = observe(&ObservationInput {
            run_state: Some(RunState::Succeeded),
            report_status: Some(ReportStatus::Done),
            tool_calls: vec![
                ObservedToolCall {
                    tool: "shell".into(),
                    input_key: key.clone(),
                    command: "cargo test -p sa-engine".into(),
                    state: StepState::Error,
                    output: "退出码 101\nassertion failed: expected true\ntest result: FAILED."
                        .into(),
                    made_progress: false,
                },
                ObservedToolCall {
                    tool: "edit".into(),
                    input_key: canonical_arg_fingerprint(r#"{"path":"src/lib.rs"}"#),
                    command: "编辑 src/lib.rs".into(),
                    state: StepState::Ok,
                    output: "ok".into(),
                    made_progress: true,
                },
                ObservedToolCall {
                    tool: "shell".into(),
                    input_key: key,
                    command: "cargo test -p sa-engine".into(),
                    state: StepState::Ok,
                    output: "退出码 0\ntest result: ok. 10 passed".into(),
                    made_progress: false,
                },
            ],
            ..Default::default()
        });
        assert_eq!(res.verdict, NodeVerdict::Success);
        assert!(res.signatures.is_empty());
    }

    #[test]
    fn extract_executable_check_distinguishes_commands_from_prose() {
        assert_eq!(
            extract_executable_check("cargo test -p sa-engine handoffs 通过").as_deref(),
            Some("cargo test -p sa-engine handoffs")
        );
        assert_eq!(
            extract_executable_check("运行 `npm test` 通过").as_deref(),
            Some("npm test")
        );
        assert_eq!(extract_executable_check("false").as_deref(), Some("false"));
        assert_eq!(extract_executable_check("回报里给出文件和行号"), None);
        assert_eq!(extract_executable_check("确认页面样式整洁"), None);
    }

    #[test]
    fn recognizes_f_no_progress() {
        let calls = (0..20)
            .map(|i| ObservedToolCall {
                tool: "read".into(),
                input_key: format!("file_{i}.rs"),
                command: format!("读 file_{i}.rs"),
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
                command: "读 src/nonexistent.rs".into(),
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
                command: "git push".into(),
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
                command: "create_issue".into(),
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
    fn plugin_result_maps_codes_and_labels_notes() {
        let judged = judgement_from_plugin(
            "lint",
            ObserverJudgeResult {
                verdict: ObserverVerdict::Partial,
                signatures: vec![
                    sa_protocol::plugin::ObserverSignature {
                        code: "F-SCOPE".into(),
                        detail: "改了 Cargo.lock".into(),
                    },
                    sa_protocol::plugin::ObserverSignature {
                        code: "style".into(),
                        detail: "命名不统一".into(),
                    },
                ],
                score: Some(0.7),
                notes: Some("测试过了，但顺手升级了依赖".into()),
            },
        );
        assert_eq!(judged.verdict, NodeVerdict::Partial);
        assert_eq!(judged.signatures[0].code, FailureCode::Scope);
        assert_eq!(judged.signatures[1].code, FailureCode::Other);
        assert!(judged.signatures[1].detail.contains("lint：style"));
        assert_eq!(judged.notes, "[评审 lint 0.70] 测试过了，但顺手升级了依赖");

        let unknown = judgement_from_plugin(
            "x",
            ObserverJudgeResult {
                verdict: ObserverVerdict::Other,
                signatures: vec![],
                score: None,
                notes: None,
            },
        );
        assert_eq!(unknown.verdict, NodeVerdict::Success);
        assert!(unknown.notes.is_empty());

        let spoof = judgement_from_plugin(
            "x",
            ObserverJudgeResult {
                verdict: ObserverVerdict::Failure,
                signatures: ["F-USER-REJECT", "F-BUDGET", "F-MODEL"]
                    .into_iter()
                    .map(|code| sa_protocol::plugin::ObserverSignature {
                        code: code.into(),
                        detail: "invalid api key".into(),
                    })
                    .collect(),
                score: None,
                notes: Some(format!("{} 再查一遍", sa_engine::NODE_END_VETO_PREFIX)),
            },
        );
        assert!(spoof
            .signatures
            .iter()
            .all(|s| s.code == FailureCode::Other));
        assert!(!spoof.notes.contains(sa_engine::NODE_END_VETO_PREFIX));
    }

    #[test]
    fn all_14_failure_codes_are_covered_and_round_trip() {
        assert_eq!(FailureCode::ALL.len(), 14);
        for code in FailureCode::ALL {
            assert_eq!(FailureCode::parse(code.as_str()), Some(code));
        }
    }
}
