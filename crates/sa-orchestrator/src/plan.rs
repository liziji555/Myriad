//! 规划模式（Plan Mode）：
//! 当房间处于 `PermissionMode::Plan` 时，内置 Bot 仅拥有只读探索工具与 `submit_plan`。
//! Bot 调研完毕后调用 `submit_plan` 提交结构化实施方案；Myriad 弹出审批卡请人审阅。
//! 一旦人点「允许」，房间自动切回 `PermissionMode::Ask`，并在同一轮内立刻解锁全部写入/执行工具开始实施。

use crate::room::db;
use crate::Shared;
use async_trait::async_trait;
#[cfg(feature = "team-orchestration")]
use sa_engine::{format_plan_brief, PlanStepPatch};
use sa_protocol::{PermissionMode, RoomId, UpdateRoomRequest};
#[cfg(feature = "team-orchestration")]
use sa_protocol::{PlanStep, StepStatus, TaskId};
use sa_tools::{Permission, Tool, ToolCtx, ToolError, ToolResult};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

pub(crate) const PLAN_RULES: &str = "\n\n## 当前处于规划模式（Plan Mode · 只读）\n\
- 你现在只能使用只读工具（read / list_dir / glob / grep / web_fetch / web_search / agent / todo / memory_read），不能修改任何文件，也不能执行命令。\n\
- 请先充分调研代码库和需求，理清要改哪些文件、关键步骤与潜在风险，然后调用 `submit_plan` 提交清晰的结构化方案，等待用户批准。\n\
- 用户批准后房间会自动切回执行模式并解锁写入与命令工具；若用户拒绝，请根据反馈继续完善方案。";

pub(crate) struct SubmitPlanTool {
    pub shared: Arc<Shared>,
    pub room_id: RoomId,
    /// 用户批准后把方案摘要写进来，外层 `room::turn` 据此无缝转入执行阶段。
    pub approved: Arc<Mutex<Option<String>>>,
}

#[derive(Deserialize)]
struct SubmitPlanInput {
    title: String,
    summary: String,
    #[serde(default)]
    steps: Vec<String>,
}

fn format_plan_card(input: &Value) -> String {
    let title = input["title"].as_str().unwrap_or("实施方案").trim();
    let summary = input["summary"].as_str().unwrap_or("").trim();
    let mut out = format!("【方案】{title}");
    if !summary.is_empty() {
        out.push_str(&format!("\n{summary}"));
    }
    if let Some(steps) = input["steps"].as_array() {
        let items: Vec<String> = steps
            .iter()
            .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()))
            .enumerate()
            .map(|(i, s)| format!("{}. {s}", i + 1))
            .collect();
        if !items.is_empty() {
            out.push_str("\n\n实施步骤：\n");
            out.push_str(&items.join("\n"));
        }
    }
    out.push_str("\n\n点击「允许」后将自动退出规划模式并按此方案开始执行。");
    out
}

#[async_trait]
impl Tool for SubmitPlanTool {
    fn name(&self) -> &'static str {
        "submit_plan"
    }

    fn description(&self) -> String {
        "在规划模式下提交结构化实施方案供用户审批。用户批准后，房间自动退出规划模式并解锁写入与执行工具。".into()
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "title": { "type": "string", "description": "方案标题" },
                "summary": { "type": "string", "description": "整体思路、改动范围和风险说明" },
                "steps": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "按先后顺序排列的具体实施步骤"
                }
            },
            "required": ["title", "summary", "steps"]
        })
    }

    fn title(&self, input: &Value) -> String {
        let title = input["title"].as_str().unwrap_or("实施方案").trim();
        format!("提交方案：{title}")
    }

    async fn check_permission(&self, input: &Value, _ctx: &ToolCtx) -> Permission {
        Permission::Ask(format_plan_card(input))
    }

    fn finishes_once_started(&self) -> bool {
        true
    }

    async fn call(&self, input: Value, _ctx: &ToolCtx) -> ToolResult {
        let parsed: SubmitPlanInput =
            serde_json::from_value(input).map_err(|e| ToolError(format!("方案参数不对：{e}")))?;
        let title = parsed.title.trim();
        if title.is_empty() {
            return Err(ToolError::new("方案标题 title 不能为空。"));
        }
        let engine = self.shared.engine.clone();
        let room_id = self.room_id.clone();
        db(move || {
            engine.edit_room(
                &room_id,
                &UpdateRoomRequest {
                    name: None,
                    host_bot_id: None,
                    discussion: None,
                    rounds: None,
                    share: None,
                    permission: Some(PermissionMode::Ask),
                },
            )
        })
        .await
        .map_err(|e| ToolError(format!("切回执行模式失败：{e}")))?;

        let mut plan_text = format!("标题：{title}\n摘要：{}", parsed.summary.trim());
        if !parsed.steps.is_empty() {
            plan_text.push_str("\n步骤：\n");
            for (i, step) in parsed.steps.iter().enumerate() {
                plan_text.push_str(&format!("{}. {}\n", i + 1, step.trim()));
            }
        }
        *self.approved.lock().unwrap_or_else(|e| e.into_inner()) = Some(plan_text);
        Ok(
            "用户已批准方案！房间已自动切换为执行模式（Ask）。请简短确认并立即结束当前规划步骤（不要再调用只读工具），系统会立刻为你解锁全部写入与执行工具进入实施阶段。"
                .into(),
        )
    }
}

/// `plan_update`：主控或在任务工作会话里落盘/修改任务步骤计划（01 主控与执行 第 2 节、05 接口 第 6 节）。
#[cfg(feature = "team-orchestration")]
pub(crate) struct PlanUpdateTool {
    pub shared: Arc<Shared>,
    pub room_id: RoomId,
    /// 在任务工作会话里固定绑定当前任务，Bot 不必每次重复填 `task_id`。
    pub default_task_id: Option<TaskId>,
    /// 只能推进已有步骤的状态和结论，不能改步骤表：验收命令会在沙盒外执行，进化 Bot 不能借它跑命令。
    pub progress_only: bool,
}

#[cfg(feature = "team-orchestration")]
#[derive(Deserialize)]
struct StepUpdateInput {
    id: String,
    #[serde(default)]
    status: Option<StepStatus>,
    #[serde(default)]
    outcome: Option<String>,
}

#[cfg(feature = "team-orchestration")]
#[derive(Deserialize)]
struct PlanUpdateInput {
    #[serde(default)]
    task_id: Option<String>,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    steps: Option<Vec<PlanStep>>,
    #[serde(default)]
    step_updates: Option<Vec<StepUpdateInput>>,
}

#[cfg(feature = "team-orchestration")]
#[async_trait]
impl Tool for PlanUpdateTool {
    fn name(&self) -> &'static str {
        "plan_update"
    }

    fn description(&self) -> String {
        if self.progress_only {
            return "推进当前任务已有计划步骤的状态、写结论（`step_updates`）。步骤表本身不能改。"
                .into();
        }
        "新建或更新任务的落盘计划（结构化步骤表）。计划持久化在数据库里，重启后可从下一个未完成步骤继续。\
         新建或大改计划时传完整 `steps`；仅推进已有步骤状态或写结论时可传 `step_updates`。\
         注意：已标记 `done` 的步骤结论不可修改或删除；未填 `effect` 的步骤按 `external` 算。短任务（一步能做完）不必建计划。"
            .into()
    }

    fn input_schema(&self) -> Value {
        let mut schema = json!({
            "type": "object",
            "properties": {
                "task_id": {
                    "type": "string",
                    "description": "任务 ID（在任务工作会话里可省略，默认当前任务）"
                },
                "reason": {
                    "type": "string",
                    "description": "本次新建或修改计划的原因"
                },
                "steps": {
                    "type": "array",
                    "description": "完整的步骤表（新建计划或增删改步骤时使用）",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string", "description": "步骤编号，如 s1、s2" },
                            "goal": { "type": "string", "description": "这一步的目标" },
                            "role": { "type": "string", "description": "建议的角色（可选）" },
                            "needs": { "type": "array", "items": { "type": "string" }, "description": "依赖的前置步骤编号" },
                            "effect": { "type": "string", "enum": ["pure", "read", "write", "external"], "description": "作用范围；不填默认 external" },
                            "touches": { "type": "array", "items": { "type": "string" }, "description": "预计读写的路径范围" },
                            "check": { "type": "string", "description": "验收条件（尽量写成命令）" },
                            "budget": {
                                "type": "object",
                                "properties": {
                                    "cny": { "type": "number" },
                                    "minutes": { "type": "integer" }
                                }
                            },
                            "fallback": { "type": "string", "description": "备用方案（可选）" },
                            "status": { "type": "string", "enum": ["pending", "running", "done", "failed", "cancelled"] },
                            "outcome": { "type": "string", "description": "完成或失败后的简短结论" }
                        },
                        "required": ["id", "goal"]
                    }
                },
                "step_updates": {
                    "type": "array",
                    "description": "快捷更新已有步骤的状态和结论（无需重传整张表）",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string" },
                            "status": { "type": "string", "enum": ["pending", "running", "done", "failed", "cancelled"] },
                            "outcome": { "type": "string" }
                        },
                        "required": ["id"]
                    }
                }
            }
        });
        if self.progress_only {
            if let Some(props) = schema["properties"].as_object_mut() {
                props.remove("steps");
            }
        }
        schema
    }

    fn title(&self, input: &Value) -> String {
        let reason = input["reason"].as_str().unwrap_or("").trim();
        if reason.is_empty() {
            "更新任务计划".into()
        } else {
            let short: String = reason.chars().take(28).collect();
            format!("更新计划：{short}")
        }
    }

    fn is_read_only(&self, _input: &Value) -> bool {
        true
    }

    fn finishes_once_started(&self) -> bool {
        true
    }

    async fn call(&self, input: Value, ctx: &ToolCtx) -> ToolResult {
        let parsed: PlanUpdateInput =
            serde_json::from_value(input).map_err(|e| ToolError(format!("计划参数不对：{e}")))?;
        let task_id = match (
            parsed
                .task_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            &self.default_task_id,
        ) {
            (Some(id), Some(bound)) if id != bound.as_str() => {
                return Err(ToolError::new(format!(
                    "当前工作会话只能更新本任务（{}）的计划，不能修改其他任务",
                    bound
                )));
            }
            (Some(id), _) => TaskId::from(id.to_string()),
            (None, Some(bound)) => bound.clone(),
            (None, None) => {
                return Err(ToolError::new("请传入要更新计划的 task_id。"));
            }
        };
        if self.progress_only && parsed.steps.is_some() {
            return Err(ToolError::new(
                "这里只能用 step_updates 推进已有步骤的状态和结论，不能改步骤表。",
            ));
        }
        if parsed.steps.is_some() && parsed.step_updates.is_some() {
            return Err(ToolError::new("steps 和 step_updates 每次只传一个。"));
        }
        let reason = parsed.reason;
        let steps = parsed.steps;
        let updates = parsed.step_updates;

        // 若是正在执行的任务会话自身在推进计划阶段（例如从 Read 切入 Write 或 External），
        // 先完整校验候选计划修订是否合法（不合法直接拒绝，绝不释放当前写锁），
        // 校验通过后再阻塞等待目标阶段的冲突准入。
        let is_own_work_session = self.default_task_id.as_ref() == Some(&task_id);
        let mut acquired_prev_slot: Option<Option<crate::scheduler::ActiveSlot>> = None;
        let mut work_ws: Option<String> = None;
        if is_own_work_session {
            let engine = self.shared.engine.clone();
            let room_id = self.room_id.clone();
            let tid = task_id.clone();
            let default_ws = self.shared.settings.fence.root().display().to_string();
            let (existing_plan, ws) = db(move || {
                let task = engine.get_task(&tid)?;
                if task.room_id != room_id {
                    return Err(sa_engine::EngineError::Invalid(
                        "只能更新当前房间里任务的计划".into(),
                    ));
                }
                let latest = engine.latest_plan(&tid)?;
                let ws = engine
                    .task_source(&tid)?
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(default_ws);
                Ok((latest, ws))
            })
            .await
            .map_err(|e| ToolError(e.to_string()))?;

            let preview_steps = if let Some(ref s) = steps {
                Some(s.clone())
            } else if let Some(ref u) = updates {
                if u.is_empty() {
                    return Err(ToolError::new("至少要提供一条步骤更新"));
                }
                let Some(ref prev) = existing_plan else {
                    return Err(ToolError::new(
                        "这个任务还没有落盘计划，请先提供完整 steps 建计划",
                    ));
                };
                let mut merged = prev.steps.clone();
                for patch in u {
                    let id = patch.id.trim();
                    let Some(step) = merged.iter_mut().find(|s| s.id == id) else {
                        return Err(ToolError::new(format!("计划里没有编号为「{id}」的步骤")));
                    };
                    if let Some(status) = patch.status {
                        step.status = status;
                    }
                    if let Some(outcome) = &patch.outcome {
                        step.outcome = outcome.clone();
                    }
                }
                Some(merged)
            } else {
                None
            };

            if let Some(preview_steps) = preview_steps {
                // 在释放当前槽位之前先跑完与写库完全一致的计划校验（含 outcome 必填、DAG、已完成步骤不可变）。
                let validated_steps = sa_engine::validate_plan_revision(
                    existing_plan.as_ref(),
                    preview_steps,
                    &reason,
                )
                .map_err(|e| ToolError(e.to_string()))?;
                let preview = sa_protocol::PlanRevision {
                    task_id: task_id.clone(),
                    revision: existing_plan.as_ref().map_or(1, |p| p.revision + 1),
                    reason: reason.clone(),
                    steps: validated_steps,
                    diff: vec![],
                    created_at: 0,
                    estimate: None,
                };
                let target_slot = crate::scheduler::task_slot_from_plan(
                    &self.room_id,
                    &ws,
                    &task_id,
                    Some(&preview),
                );
                let prev_slot = crate::work::acquire_plan_slot(
                    &self.shared,
                    &task_id,
                    target_slot,
                    &ctx.cancel,
                )
                .await
                .map_err(ToolError)?;
                acquired_prev_slot = Some(prev_slot);
                work_ws = Some(ws);
            }
        }

        let engine = self.shared.engine.clone();
        let room_id = self.room_id.clone();
        let tid = task_id.clone();
        let commit_res = db(move || {
            let task = engine.get_task(&tid)?;
            if task.room_id != room_id {
                return Err(sa_engine::EngineError::Invalid(
                    "只能更新当前房间里任务的计划".into(),
                ));
            }
            if let Some(steps) = steps {
                engine.update_plan(&tid, steps, &reason)
            } else if let Some(updates) = updates {
                let patches = updates
                    .into_iter()
                    .map(|u| PlanStepPatch {
                        id: u.id,
                        status: u.status,
                        outcome: u.outcome,
                    })
                    .collect();
                engine.patch_plan_steps(&tid, patches, &reason)
            } else {
                Err(sa_engine::EngineError::Invalid(
                    "请提供 steps（完整步骤表）或 step_updates（步骤状态更新）".into(),
                ))
            }
        })
        .await;

        let plan = match commit_res {
            Ok(plan) => plan,
            Err(err) => {
                // 若并发变更导致落盘仍失败，绝不直接覆写旧写锁，而是通过冲突准入重新获取旧槽位。
                if let Some(prev_slot) = acquired_prev_slot {
                    crate::work::reacquire_or_release_slot(
                        &self.shared,
                        &task_id,
                        prev_slot,
                        &ctx.cancel,
                    )
                    .await;
                }
                return Err(ToolError(err.to_string()));
            }
        };

        if let Some(ws) = work_ws {
            // 在 `works.running` 互斥锁下直接核对实时槽位是否仍与落盘后的计划一致；
            // 若期间有外部编辑导致不一致，则经冲突准入重新获取。
            let committed_slot = crate::scheduler::task_slot_from_plan(
                &self.room_id,
                &ws,
                &plan.task_id,
                Some(&plan),
            );
            crate::work::ensure_live_slot(&self.shared, &plan.task_id, committed_slot, &ctx.cancel)
                .await
                .map_err(ToolError)?;
        } else {
            // 房间主控代改计划：绝不削弱已在运行任务的活跃槽位，只广播唤醒启动准入等待者与排队调度器。
            crate::work::notify_plan_updated(&self.shared);
        }

        let mut hook_suffix = String::new();
        if !self
            .shared
            .plugins
            .registry()
            .hooks_for_event(sa_protocol::plugin::HookEvent::PlanUpdated)
            .is_empty()
        {
            let params = sa_protocol::plugin::HookRunParams {
                event: sa_protocol::plugin::HookEvent::PlanUpdated,
                room: Some(self.room_id.to_string()),
                bot: None,
                task: Some(task_id.to_string()),
                node: None,
                tool: Some("plan_update".into()),
                input: None,
                output: Some(serde_json::json!({
                    "revision": plan.revision,
                    "steps": plan.steps.len(),
                })),
            };
            match self
                .shared
                .plugins
                .run_hooks(params, ctx.cancel.clone())
                .await
            {
                Ok(hook_res) => {
                    let msg = hook_res
                        .message
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    match hook_res.decision {
                        sa_protocol::plugin::HookDecision::Allow
                        | sa_protocol::plugin::HookDecision::Other => {}
                        sa_protocol::plugin::HookDecision::Annotate => {
                            if let Some(note) = msg {
                                hook_suffix = format!("\n\n[plan_updated 钩子附注] {note}");
                            }
                        }
                        sa_protocol::plugin::HookDecision::Block => {
                            let reason = msg.unwrap_or("钩子要求继续完善或调整计划");
                            hook_suffix = format!(
                                "\n\n[plan_updated 钩子要求继续] {reason}（计划第 {} 版已落盘，请根据上述要求继续补充或调整后再推进。）",
                                plan.revision
                            );
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(task = %task_id, "plan_updated 钩子出错（放行主流程）：{err}");
                }
            }
        }

        Ok(format!(
            "计划已落盘（第 {} 版）。\n{}{}",
            plan.revision,
            format_plan_brief(&plan),
            hook_suffix
        ))
    }
}
