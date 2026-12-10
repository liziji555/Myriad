//! 把反射规则接到 Bot 的一轮上：工具执行前后、回复写完时听事件，拦截走工具执行前的钩子。
//! 规则库读写出错时只记日志、照常放行，不让规则拖垮这一轮。

use crate::reflex_judge::vetoes;
use crate::room::db;
use crate::Shared;
use async_trait::async_trait;
use sa_engine::{Engine, EngineError, ReflexReplay, ReflexScope, TrialReport, REFLEX_TOOL};
type SharedEngine = Arc<Engine>;
use sa_kernel::{tool_reach, Entry, EntryBody, ToolReach, Transcript, UserInput};
use sa_protocol::{
    Bot, Reflex, ReflexEvent, ReflexId, ReflexKind, ReflexLifespan, ReflexMode, ReflexOp,
    SaveReflexRequest,
};
use sa_tools::{
    HookBackend, HookInvocationContext, HookOutcome, HookRunner, Permission, Tool, ToolCtx,
    ToolError, ToolResult,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

/// 这一轮的钩子：先过反射规则，再交给插件的钩子（有的话）。
pub(crate) fn hooks(
    shared: Arc<Shared>,
    scope: ReflexScope,
    plugins: Option<HookRunner>,
    workdir: PathBuf,
    context: HookInvocationContext,
) -> Arc<HookRunner> {
    let backend = ReflexHooks {
        shared,
        scope,
        plugins,
        early: Mutex::new(vec![]),
    };
    Arc::new(HookRunner::from_backend(Arc::new(backend), workdir).with_context(context))
}

/// 取这一轮新来的输入时：先听一遍人说的话，再把攒着的提醒和刚触发的提醒附在后面。
/// `cancel` 是这一轮的停止：按了停止，复核不再等模型。
pub(crate) async fn remind(
    shared: &Arc<Shared>,
    scope: &ReflexScope,
    inputs: &mut Vec<UserInput>,
    cancel: &CancellationToken,
) {
    let (engine, s) = (shared.engine.clone(), scope.clone());
    let mut notes = db(move || engine.reflex_take_pending(&s))
        .await
        .unwrap_or_else(|error| {
            tracing::warn!("反射规则出错，攒着的提醒这次不给：{error}");
            vec![]
        });
    let (engine, bot) = (shared.engine.clone(), scope.bot_id.clone());
    match db(move || engine.antigen_notes(&bot)).await {
        Ok(more) => notes.extend(more),
        Err(error) => tracing::warn!("失败免疫出错，草稿提醒这次不给：{error}"),
    }
    for input in inputs.iter() {
        let text = spoken(&input.content).to_string();
        let vetoed = vetoes(shared, scope, ReflexEvent::UserMessage, None, &text, cancel).await;
        let (engine, s) = (shared.engine.clone(), scope.clone());
        match db(move || {
            engine.reflex_sense_judged(&s, ReflexEvent::UserMessage, None, &text, &vetoed)
        })
        .await
        {
            Ok(more) => notes.extend(more),
            Err(error) => tracing::warn!("反射规则出错，这次不提醒：{error}"),
        }
    }
    if !notes.is_empty() {
        inputs.push(UserInput {
            content: format!("[Myriad 规则提醒]\n{}", notes.join("\n")),
            message_id: None,
            message_seq: None,
        });
    }
}

/// 房间里的话前面带着「【用户】」这样的说话人标注，规则听的是后面的原话。
fn spoken(content: &str) -> &str {
    content
        .strip_prefix('【')
        .and_then(|rest| rest.split_once('】'))
        .map_or(content, |(_, said)| said)
}

/// 工具被拦下时不会有工具结果，这次触发的提醒附在拦截原因后面。
fn with_notes(reason: String, notes: &[String]) -> String {
    if notes.is_empty() {
        reason
    } else {
        format!("{reason}\n{}", notes.join("\n"))
    }
}

/// 一轮结束：只保持一轮的规则灭掉。
pub(crate) async fn end_turn(engine: &SharedEngine, scope: &ReflexScope) {
    let (engine, scope) = (engine.clone(), scope.clone());
    if let Err(error) = db(move || engine.reflex_end_turn(&scope)).await {
        tracing::warn!("反射规则收不了这一轮：{error}");
    }
}

struct ReflexHooks {
    shared: Arc<Shared>,
    scope: ReflexScope,
    plugins: Option<HookRunner>,
    /// 工具执行前触发的提醒，跟着这次工具结果一起给 Bot。
    early: Mutex<Vec<String>>,
}

impl ReflexHooks {
    fn plugins(&self, workdir: &Path, ctx: &HookInvocationContext) -> Option<HookRunner> {
        self.plugins.as_ref().map(|p| {
            p.with_workdir(workdir.to_path_buf())
                .with_context(ctx.clone())
        })
    }
}

/// 拿来匹配的工具参数：只有一个字符串时用原文，不然用整段 JSON。
fn input_text(input: &Value) -> String {
    match input {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[async_trait]
impl HookBackend for ReflexHooks {
    async fn run_pre_tool(
        &self,
        tool: &str,
        input: &Value,
        workdir: &Path,
        ctx: &HookInvocationContext,
        cancel: &CancellationToken,
    ) -> HookOutcome {
        let (name, text) = (tool.to_string(), input_text(input));
        let vetoed = vetoes(
            &self.shared,
            &self.scope,
            ReflexEvent::ToolCall,
            Some(tool),
            &text,
            cancel,
        )
        .await;
        let (engine, scope) = (self.shared.engine.clone(), self.scope.clone());
        let mut notes = vec![];
        match db(move || engine.reflex_guard_judged(&scope, &name, &text, &vetoed)).await {
            Ok(verdict) => {
                if let Some(reason) = verdict.blocked {
                    return HookOutcome::Block(with_notes(reason, &verdict.notes));
                }
                notes = verdict.notes;
            }
            Err(error) => tracing::warn!(tool, "反射规则出错，这次照常放行：{error}"),
        }
        let outcome = match self.plugins(workdir, ctx) {
            Some(p) => p.run_pre_tool(tool, input, cancel).await,
            None => HookOutcome::Allow { feedback: None },
        };
        match outcome {
            HookOutcome::Block(reason) => HookOutcome::Block(with_notes(reason, &notes)),
            other => {
                self.early.lock().unwrap().extend(notes);
                other
            }
        }
    }

    async fn run_post_tool(
        &self,
        tool: &str,
        input: &Value,
        ok: bool,
        output: &str,
        workdir: &Path,
        ctx: &HookInvocationContext,
        cancel: &CancellationToken,
    ) -> Option<String> {
        let mut notes = std::mem::take(&mut *self.early.lock().unwrap());
        let event = ReflexEvent::ToolResult;
        let vetoed = vetoes(&self.shared, &self.scope, event, Some(tool), output, cancel).await;
        let (engine, scope) = (self.shared.engine.clone(), self.scope.clone());
        let (name, text) = (tool.to_string(), output.to_string());
        match db(move || engine.reflex_sense_judged(&scope, event, Some(&name), &text, &vetoed))
            .await
        {
            Ok(more) => notes.extend(more),
            Err(error) => tracing::warn!(tool, "反射规则出错，这次不提醒：{error}"),
        }
        if let Some(p) = self.plugins(workdir, ctx) {
            notes.extend(p.run_post_tool(tool, input, ok, output, cancel).await);
        }
        (!notes.is_empty()).then(|| notes.join("\n"))
    }

    async fn run_stop(
        &self,
        reply_text: &str,
        workdir: &Path,
        ctx: &HookInvocationContext,
        cancel: &CancellationToken,
    ) -> HookOutcome {
        let event = ReflexEvent::ModelMessage;
        let vetoed = vetoes(&self.shared, &self.scope, event, None, reply_text, cancel).await;
        let (engine, scope) = (self.shared.engine.clone(), self.scope.clone());
        let text = reply_text.to_string();
        let sensed = db(move || {
            let notes = engine.reflex_sense_judged(&scope, event, None, &text, &vetoed)?;
            engine.reflex_defer(&scope, &notes)
        })
        .await;
        if let Err(error) = sensed {
            tracing::warn!("反射规则出错，这次不提醒：{error}");
        }
        match self.plugins(workdir, ctx) {
            Some(p) => p.run_stop(reply_text, cancel).await,
            None => HookOutcome::Allow { feedback: None },
        }
    }
}

/// 试跑只看会话里最近这么多条记录。
const TRIAL_ENTRIES: usize = 400;
/// 试跑报告里每种结果最多举几个例子。
const TRIAL_EXAMPLES: usize = 5;

/// Bot 自己管规则：看、试跑、新建、改、删（03 第 6 节失败免疫，E2）。
/// 新建和改写前先拿这个 Bot 在这里最近的对话和工具记录试跑一遍；会拦下以前的调用时先说清楚，确认了才存。
pub(crate) struct ReflexTool {
    pub engine: SharedEngine,
    pub bot: Bot,
    pub scope: ReflexScope,
    /// 这个 Bot 这次会话的记录，试跑从这里取最近的事。
    pub transcript: PathBuf,
}

#[derive(Deserialize, Default, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Action {
    #[default]
    List,
    Trial,
    Create,
    Update,
    Delete,
    Misfire,
}

#[derive(Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum AppliesTo {
    Me,
    Room,
    Team,
}

#[derive(Deserialize, Default)]
struct ReflexInput {
    #[serde(default)]
    action: Action,
    id: Option<String>,
    name: Option<String>,
    kind: Option<ReflexKind>,
    event: Option<ReflexEvent>,
    tool: Option<String>,
    pattern: Option<String>,
    judge: Option<String>,
    op: Option<ReflexOp>,
    inputs: Option<Vec<String>>,
    inhibitors: Option<Vec<String>>,
    message: Option<String>,
    lifespan: Option<ReflexLifespan>,
    enabled: Option<bool>,
    mode: Option<ReflexMode>,
    applies_to: Option<AppliesTo>,
    #[serde(default)]
    confirm: bool,
}

#[async_trait]
impl Tool for ReflexTool {
    fn name(&self) -> &str {
        REFLEX_TOOL
    }

    fn description(&self) -> String {
        "管你自己的反射规则：把一条靠自觉记不住的做法变成自动提醒或拦截。同一个错犯了第二次，就该建一条。\n\
         - sensor（传感器）：在某个时刻（user_message 收到的话 / model_message 你的回复 / tool_call 工具执行前的参数 / \
         tool_result 工具结果）用正则 pattern 听，亮起时提醒你 message。听工具的可以用 tool 限定工具名，末尾 * 匹配前缀。\
         正则只能粗筛时再给 judge：命中后问便宜模型这道是非题，答否就不算亮；模型出错时按正则算。\n\
         - logic（组合）：把几条规则按 op（and 全都亮 / or 任一亮 / chain 按顺序依次亮）拼起来，满足时提醒。\n\
         - guard（拦截）：tool 指定的工具（pattern 可再限定参数）执行前，inputs 不满足就拦下，message 说明还差什么。\
         新建的拦截先观察（mode=observe）：本来会拦时只提醒你、不真拦；连着 3 次都没被标成误拦，自动改成真拦（enforce）。\
         观察期提醒里那次其实不该拦，就用 misfire 带上 id 记一次误拦，它就不会自动转正，改准后重新观察。\n\
         inputs、inhibitors（亮着时让这条不算数）填规则的 id 或名字；lifespan 是亮多久（turn / session / permanent）。\n\
         action：list 看现有规则；trial 只试跑不存；create 新建；update 改（只填要改的字段）；delete 删；misfire 记误拦。\
         新建和改写前会拿你在这里最近的对话和工具记录试跑；要直接真拦（mode=enforce）的规则会拦下以前的调用时先不存，\
         看过报告、确认那些都该拦，再带 confirm=true 重来。applies_to 默认 me（只管你自己）；\
         room（这个房间所有 Bot）和 team（所有 Bot）只有主 Bot 能用。"
            .into()
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": { "type": "string", "enum": ["list", "trial", "create", "update", "delete", "misfire"] },
                "id": { "type": "string", "description": "update / delete 时要改的规则 id" },
                "name": { "type": "string", "description": "规则名，最多 60 字" },
                "kind": { "type": "string", "enum": ["sensor", "logic", "guard"] },
                "event": { "type": "string", "enum": ["user_message", "model_message", "tool_call", "tool_result"] },
                "tool": { "type": "string", "description": "工具名，末尾 * 匹配前缀" },
                "pattern": { "type": "string", "description": "正则（Rust regex 语法），(?i) 不分大小写" },
                "judge": { "type": "string", "description": "只用于 sensor：正则命中后问便宜模型的是非题，比如「这段话是在要求部署到生产环境吗」" },
                "op": { "type": "string", "enum": ["and", "or", "chain"] },
                "inputs": { "type": "array", "items": { "type": "string" } },
                "inhibitors": { "type": "array", "items": { "type": "string" } },
                "message": { "type": "string", "description": "提醒你的话，或拦下时说明还差什么" },
                "lifespan": { "type": "string", "enum": ["turn", "session", "permanent"] },
                "enabled": { "type": "boolean" },
                "mode": { "type": "string", "enum": ["observe", "enforce"], "description": "只用于 guard：observe 先观察（新建默认），enforce 直接真拦" },
                "applies_to": { "type": "string", "enum": ["me", "room", "team"] },
                "confirm": { "type": "boolean", "description": "看过试跑报告，确认会拦下的都该拦" }
            },
            "required": ["action"]
        })
    }

    fn title(&self, input: &Value) -> String {
        let name = input["name"].as_str().unwrap_or("").trim();
        match input["action"].as_str().unwrap_or("list") {
            "trial" => format!("试跑规则「{name}」"),
            "create" => format!("新建规则「{name}」"),
            "update" => "改规则".into(),
            "delete" => "删规则".into(),
            "misfire" => "记一次误拦".into(),
            _ => "看反射规则".into(),
        }
    }

    fn is_read_only(&self, input: &Value) -> bool {
        matches!(input["action"].as_str(), None | Some("list" | "trial"))
    }

    async fn check_permission(&self, _input: &Value, _ctx: &ToolCtx) -> Permission {
        // 规则只改 Bot 自己的做法，每次改动都记审计，人在规则接口里随时能改回去。
        Permission::Allow
    }

    async fn call(&self, input: Value, _ctx: &ToolCtx) -> ToolResult {
        let input: ReflexInput =
            serde_json::from_value(input).map_err(|e| ToolError(format!("参数不对：{e}")))?;
        let engine = self.engine.clone();
        let all = db(move || engine.list_reflexes()).await.map_err(fail)?;
        match input.action {
            Action::List => Ok(self.list(&all)),
            Action::Delete => {
                let rule = self.own(&all, input.id.as_deref())?;
                let (engine, id, by) =
                    (self.engine.clone(), rule.id.clone(), self.bot.name.clone());
                db(move || engine.delete_reflex_by(Some(&by), &id))
                    .await
                    .map_err(fail)?;
                Ok(format!("删掉了规则「{}」。", rule.name))
            }
            Action::Misfire => {
                let rule = self.heard(&all, input.id.as_deref())?;
                let (engine, scope, id, by) = (
                    self.engine.clone(),
                    self.scope.clone(),
                    rule.id.clone(),
                    self.bot.name.clone(),
                );
                let rule = db(move || engine.reflex_misfire(Some(&by), &scope, &id))
                    .await
                    .map_err(fail)?;
                Ok(match rule.mode {
                    ReflexMode::Observe => format!(
                        "记下了：规则「{}」这次拦错了，它不会自动改成真拦。把 pattern 或 inputs 改准后会重新观察。",
                        rule.name
                    ),
                    ReflexMode::Enforce => format!(
                        "记下了：规则「{}」这次拦错了。它已经在真拦，改准它，或改回 mode=observe。",
                        rule.name
                    ),
                })
            }
            Action::Trial | Action::Create | Action::Update => {
                let existing = match input.action {
                    Action::Update => Some(self.own(&all, input.id.as_deref())?.clone()),
                    _ => None,
                };
                let request = self.request(&all, existing.as_ref(), &input)?;
                let rule_enabled = request.enabled.unwrap_or(true);
                let history = self.history().await;
                let (engine, scope, req) =
                    (self.engine.clone(), self.scope.clone(), request.clone());
                let replacing = existing.as_ref().map(|r| r.id.clone());
                let (rule, report) =
                    db(move || engine.trial_reflex(&scope, replacing.as_ref(), req, &history))
                        .await
                        .map_err(fail)?;
                let summary = describe_trial(&rule, &report);
                if input.action == Action::Trial {
                    return Ok(format!("只试跑，没有存。\n{summary}"));
                }
                let enforcing = rule.mode == ReflexMode::Enforce;
                if rule_enabled && enforcing && !report.blocked.is_empty() && !input.confirm {
                    return Err(ToolError(format!(
                        "先没存：{summary}\n确认这些调用都该拦，再带 confirm=true 重来；有误拦就先把 pattern 或 inputs 改准。"
                    )));
                }
                let (engine, by) = (self.engine.clone(), self.bot.name.clone());
                let saved = match existing {
                    Some(old) => {
                        db(move || engine.update_reflex_by(Some(&by), &old.id, request)).await
                    }
                    None => db(move || engine.create_reflex_by(Some(&by), request)).await,
                }
                .map_err(fail)?;
                let verb = if input.action == Action::Update {
                    "改好了"
                } else {
                    "建好了"
                };
                Ok(format!(
                    "{verb}规则「{}」（id: {}）。\n{summary}",
                    saved.name, saved.id
                ))
            }
        }
    }
}

fn fail(error: EngineError) -> ToolError {
    ToolError(error.to_string())
}

impl ReflexTool {
    fn list(&self, all: &[Reflex]) -> String {
        let mine: Vec<&Reflex> = all
            .iter()
            .filter(|r| {
                r.bot_id.as_ref().is_none_or(|b| *b == self.bot.id)
                    && r.room_id
                        .as_ref()
                        .is_none_or(|room| *room == self.scope.room_id)
            })
            .collect();
        if mine.is_empty() {
            return "现在没有管得到你的规则。".into();
        }
        let name = |id: &ReflexId| {
            all.iter()
                .find(|r| r.id == *id)
                .map_or(id.to_string(), |r| format!("「{}」", r.name))
        };
        let mut out = String::from("管得到你的规则：\n");
        for r in mine {
            let applies = match (&r.bot_id, &r.room_id) {
                (Some(_), _) => "只管你",
                (None, Some(_)) => "这个房间",
                (None, None) => "全团队",
            };
            out.push_str(&format!(
                "- {} 「{}」 {} · {} · {}{}\n",
                r.id,
                r.name,
                r.kind.as_str(),
                applies,
                r.lifespan.as_str(),
                match (r.enabled, r.kind, r.mode) {
                    (false, _, _) => " · 停用",
                    (true, ReflexKind::Guard, ReflexMode::Observe) => " · 观察中",
                    _ => "",
                }
            ));
            let mut what = vec![];
            if let Some(event) = r.event {
                what.push(format!("听 {}", event.as_str()));
            }
            if let Some(tool) = &r.tool {
                what.push(format!("工具 {tool}"));
            }
            if let Some(pattern) = &r.pattern {
                what.push(format!("正则 {pattern}"));
            }
            if let Some(judge) = &r.judge {
                what.push(format!("复核 {judge}"));
            }
            if !r.inputs.is_empty() {
                let inputs: Vec<String> = r.inputs.iter().map(name).collect();
                what.push(format!("{} {}", r.op.as_str(), inputs.join("、")));
            }
            if !r.inhibitors.is_empty() {
                let inhibitors: Vec<String> = r.inhibitors.iter().map(name).collect();
                what.push(format!("抑制 {}", inhibitors.join("、")));
            }
            if !r.message.is_empty() {
                what.push(format!("说「{}」", r.message));
            }
            out.push_str(&format!("  {}\n", what.join("；")));
        }
        out
    }

    /// 要改、要删的那条：主 Bot 什么都能动，别的 Bot 只能动只管它自己的。
    fn own<'a>(&self, all: &'a [Reflex], id: Option<&str>) -> Result<&'a Reflex, ToolError> {
        let id = id.ok_or_else(|| ToolError("要给规则的 id 或名字".into()))?;
        let rule = find(all, id)?;
        if !self.bot.is_master && rule.bot_id.as_ref() != Some(&self.bot.id) {
            return Err(ToolError(format!(
                "规则「{}」不只管你，只有主 Bot 能改；可以告诉主 Bot 或用户。",
                rule.name
            )));
        }
        Ok(rule)
    }

    /// 要标误拦的那条：管着你的规则都能标，不用是你自己的。
    fn heard<'a>(&self, all: &'a [Reflex], id: Option<&str>) -> Result<&'a Reflex, ToolError> {
        let id = id.ok_or_else(|| ToolError("要给规则的 id 或名字".into()))?;
        let rule = find(all, id)?;
        let mine = rule.bot_id.as_ref().is_none_or(|b| b == &self.bot.id)
            && rule
                .room_id
                .as_ref()
                .is_none_or(|r| r == &self.scope.room_id);
        if !self.bot.is_master && !mine {
            return Err(ToolError(format!("规则「{}」不管你。", rule.name)));
        }
        Ok(rule)
    }

    fn request(
        &self,
        all: &[Reflex],
        existing: Option<&Reflex>,
        input: &ReflexInput,
    ) -> Result<SaveReflexRequest, ToolError> {
        let refs = |ids: &Option<Vec<String>>| -> Result<Option<Vec<ReflexId>>, ToolError> {
            ids.as_ref()
                .map(|ids| {
                    ids.iter()
                        .map(|id| find(all, id).map(|r| r.id.clone()))
                        .collect()
                })
                .transpose()
        };
        let (bot_id, room_id) = match input.applies_to {
            None => match existing {
                Some(old) => (old.bot_id.clone(), old.room_id.clone()),
                None => (Some(self.bot.id.clone()), None),
            },
            Some(AppliesTo::Me) => (Some(self.bot.id.clone()), None),
            Some(_) if !self.bot.is_master => {
                return Err(ToolError(
                    "只有主 Bot 能建管别的 Bot 的规则；applies_to 用 me。".into(),
                ))
            }
            Some(AppliesTo::Room) => (None, Some(self.scope.room_id.clone())),
            Some(AppliesTo::Team) => (None, None),
        };
        let inputs = refs(&input.inputs)?;
        let inhibitors = refs(&input.inhibitors)?;
        let pick = |new: &Option<String>, old: Option<&Option<String>>| {
            new.clone().or_else(|| old.cloned().flatten())
        };
        let request = match existing {
            None => SaveReflexRequest {
                judge: input.judge.clone(),
                name: input.name.clone().unwrap_or_default(),
                kind: input
                    .kind
                    .ok_or_else(|| ToolError("要说明是 sensor、logic 还是 guard".into()))?,
                bot_id,
                room_id,
                event: input.event,
                tool: input.tool.clone(),
                pattern: input.pattern.clone(),
                op: input.op,
                inputs,
                inhibitors,
                message: input.message.clone(),
                lifespan: input.lifespan,
                enabled: input.enabled,
                mode: input.mode,
            },
            Some(old) => {
                // 换了种类时，只接着用新种类还能有的字段，其余的要重新给。
                let kind = input.kind.unwrap_or(old.kind);
                let sensor = kind == ReflexKind::Sensor;
                let wired = |ids: Option<Vec<ReflexId>>, old: &[ReflexId]| {
                    Some(ids.unwrap_or_else(|| if sensor { vec![] } else { old.to_vec() }))
                };
                SaveReflexRequest {
                    judge: pick(&input.judge, sensor.then_some(&old.judge)),
                    name: input.name.clone().unwrap_or_else(|| old.name.clone()),
                    kind,
                    bot_id,
                    room_id,
                    event: input.event.or(old.event.filter(|_| sensor)),
                    tool: pick(
                        &input.tool,
                        (kind != ReflexKind::Logic).then_some(&old.tool),
                    ),
                    pattern: pick(&input.pattern, (kind == old.kind).then_some(&old.pattern)),
                    op: Some(input.op.unwrap_or(old.op)),
                    inputs: wired(inputs, &old.inputs),
                    inhibitors: wired(inhibitors, &old.inhibitors),
                    message: Some(input.message.clone().unwrap_or_else(|| old.message.clone())),
                    lifespan: Some(input.lifespan.unwrap_or(old.lifespan)),
                    enabled: Some(input.enabled.unwrap_or(old.enabled)),
                    mode: input.mode.or((kind == old.kind).then_some(old.mode)),
                }
            }
        };
        Ok(request)
    }

    async fn history(&self) -> Vec<ReflexReplay> {
        let path = self.transcript.clone();
        let entries = tokio::task::spawn_blocking(move || Transcript::read_entries(&path))
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r.map_err(|e| e.to_string()));
        match entries {
            Ok(entries) => {
                let start = entries.len().saturating_sub(TRIAL_ENTRIES);
                replay(&entries[start..])
            }
            Err(error) => {
                tracing::warn!("读不到会话记录，试跑没有历史可用：{error}");
                vec![]
            }
        }
    }
}

fn find<'a>(all: &'a [Reflex], key: &str) -> Result<&'a Reflex, ToolError> {
    let key = key.trim();
    if let Some(rule) = all.iter().find(|r| r.id.as_str() == key) {
        return Ok(rule);
    }
    let named: Vec<&Reflex> = all.iter().filter(|r| r.name == key).collect();
    match named.as_slice() {
        [rule] => Ok(rule),
        [] => Err(ToolError(format!("没有规则「{key}」，先用 list 看看"))),
        _ => Err(ToolError(format!("叫「{key}」的规则不止一条，用 id"))),
    }
}

/// 会话记录换成按先后发生的事，和规则平时听到的一样：人说的原话、最后的回复、工具参数和结果。
/// 工具调用和它的结果合成一件事，按执行完的先后排；没执行的不带结果，钩子都没跑到的不算。
/// Bot 给了不带工具调用的回复或被人停下后，人再说话才算上一轮结束；轮中追加的话不结束这一轮。
fn replay(entries: &[Entry]) -> Vec<ReflexReplay> {
    let mut calls: HashMap<&str, (&str, String)> = HashMap::new();
    let mut out = vec![];
    let mut answered = false;
    for entry in entries {
        match &entry.body {
            EntryBody::User { content, .. } => {
                if answered {
                    out.push(ReflexReplay::TurnEnd);
                    answered = false;
                }
                out.push(ReflexReplay::User(spoken(content).to_string()));
            }
            EntryBody::Assistant {
                content,
                tool_calls,
                ..
            } => {
                answered = tool_calls.is_empty();
                if answered && !content.trim().is_empty() {
                    out.push(ReflexReplay::Model(content.clone()));
                }
                for call in tool_calls {
                    let input = serde_json::from_str::<Value>(&call.arguments)
                        .map_or_else(|_| call.arguments.clone(), |v| input_text(&v));
                    calls.insert(&call.id, (&call.name, input));
                }
            }
            EntryBody::ToolResult {
                tool_call_id,
                content,
                is_error,
            } => {
                let Some((tool, input)) = calls.remove(tool_call_id.as_str()) else {
                    continue;
                };
                let output = match tool_reach(content, *is_error) {
                    ToolReach::Never => continue,
                    ToolReach::Checked => None,
                    ToolReach::Stopped => {
                        answered = true;
                        None
                    }
                    ToolReach::Ran => Some(content.clone()),
                };
                out.push(ReflexReplay::ToolCall {
                    tool: tool.to_string(),
                    input,
                    output,
                });
            }
            EntryBody::Summary { .. } => {}
        }
    }
    out
}

fn describe_trial(rule: &Reflex, report: &TrialReport) -> String {
    if report.out_of_scope {
        return "试跑：这条规则管不到你在这里的对话，没法拿你的记录试。".into();
    }
    if report.events == 0 {
        return "试跑：你在这里还没有对话和工具记录可以重放。".into();
    }
    let examples = |items: &[String]| {
        items
            .iter()
            .take(TRIAL_EXAMPLES)
            .map(|item| format!("\n  · {item}"))
            .collect::<String>()
    };
    let mut out = format!("试跑：拿你在这里最近的 {} 件事重放了一遍。", report.events);
    if rule.judge.is_some() {
        out.push_str("试跑只看正则，没问判断模型；实际会少一些。");
    }
    match rule.kind {
        ReflexKind::Guard => {
            let verb = match rule.mode {
                ReflexMode::Observe => "观察期里不真拦；以后会拦",
                ReflexMode::Enforce => "会拦下",
            };
            out.push_str(&format!(
                "{verb} {} 次，放行 {} 次。",
                report.blocked.len(),
                report.passed
            ));
            out.push_str(&examples(&report.blocked));
        }
        _ => {
            out.push_str(&format!("会提醒 {} 次。", report.fired.len()));
            out.push_str(&examples(&report.fired));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(body: EntryBody) -> Entry {
        Entry {
            uuid: "u".into(),
            parent_uuid: None,
            ts: 0,
            body,
        }
    }

    #[tokio::test]
    async fn other_bots_only_manage_rules_about_themselves() {
        let dir = tempfile::tempdir().unwrap();
        let engine = Arc::new(
            Engine::new(sa_store::Store::open(&dir.path().join("s.db")).unwrap()).unwrap(),
        );
        engine.ensure_defaults().unwrap();
        let room = engine.list_rooms().unwrap().pop().unwrap().id;
        let mut bot = engine.list_bots().unwrap().remove(0);
        bot.is_master = false;
        let master_rule = engine
            .create_reflex(SaveReflexRequest {
                judge: None,
                name: "全队".into(),
                kind: ReflexKind::Guard,
                bot_id: None,
                room_id: None,
                event: None,
                tool: Some("shell".into()),
                pattern: None,
                op: None,
                inputs: None,
                inhibitors: None,
                message: Some("先问".into()),
                lifespan: None,
                enabled: None,
                mode: None,
            })
            .unwrap();
        let tool = ReflexTool {
            engine: engine.clone(),
            scope: ReflexScope {
                room_id: room,
                bot_id: bot.id.clone(),
                session: "s".into(),
                started_at: None,
            },
            bot,
            transcript: dir.path().join("none.jsonl"),
        };
        let ctx = ToolCtx::new(sa_tools::Fence::new(dir.path(), &[]).unwrap());
        let team =
            json!({"action":"create","name":"x","kind":"guard","tool":"read","applies_to":"team"});
        assert!(tool
            .call(team, &ctx)
            .await
            .unwrap_err()
            .0
            .contains("只有主 Bot"));
        let edit = json!({"action":"delete","id": master_rule.id.as_str()});
        assert!(tool
            .call(edit, &ctx)
            .await
            .unwrap_err()
            .0
            .contains("只有主 Bot 能改"));
        // 改不了全队的规则，但它管着自己，拦错了照样能标。
        let report = json!({"action":"misfire","id": master_rule.id.as_str()});
        assert!(tool.call(report, &ctx).await.unwrap().contains("拦错了"));
        let mine =
            json!({"action":"create","name":"我的","kind":"guard","tool":"read","message":"先想"});
        let saved = tool.call(mine, &ctx).await.unwrap();
        assert!(saved.contains("还没有对话和工具记录"), "{saved}");
        let rule = engine
            .list_reflexes()
            .unwrap()
            .into_iter()
            .find(|r| r.name == "我的")
            .unwrap();
        assert_eq!(rule.bot_id.as_ref(), Some(&tool.bot.id));
        assert_eq!(engine.list_reflexes().unwrap().len(), 2);

        let sensor = json!({"action":"create","name":"听","kind":"sensor","event":"tool_result","pattern":"x","message":"m"});
        tool.call(sensor, &ctx).await.unwrap();
        let to_guard =
            json!({"action":"update","id":"听","kind":"guard","tool":"read","confirm":true});
        tool.call(to_guard, &ctx).await.unwrap();
        let changed = engine.list_reflexes().unwrap();
        let changed = changed.iter().find(|r| r.name == "听").unwrap();
        assert_eq!(
            (changed.kind, changed.event, changed.pattern.as_deref()),
            (ReflexKind::Guard, None, None)
        );

        let read = sa_llm::ToolCall {
            id: "r1".into(),
            name: "read".into(),
            arguments: r#"{"path":"a"}"#.into(),
        };
        let lines = [
            EntryBody::Assistant {
                content: String::new(),
                reasoning: None,
                tool_calls: vec![read],
            },
            EntryBody::ToolResult {
                tool_call_id: "r1".into(),
                content: "ok".into(),
                is_error: false,
            },
        ]
        .map(|body| serde_json::to_string(&entry(body)).unwrap() + "\n");
        std::fs::write(&tool.transcript, lines.concat()).unwrap();
        let filtered = json!({"action":"update","id":"听","pattern":"secret","confirm":true});
        tool.call(filtered, &ctx).await.unwrap();
        let reworded = json!({"action":"update","id":"听","message":"换个说法"});
        tool.call(reworded, &ctx).await.unwrap();
        let kept = engine.list_reflexes().unwrap();
        let kept = kept.iter().find(|r| r.name == "听").unwrap();
        assert_eq!(kept.pattern.as_deref(), Some("secret"));
        let watching = json!({"action":"update","id":"我的","message":"再想想"});
        let watched = tool.call(watching, &ctx).await.unwrap();
        assert!(
            watched.contains("观察期里不真拦；以后会拦 1 次"),
            "{watched}"
        );
        let listed = tool.call(json!({"action":"list"}), &ctx).await.unwrap();
        assert!(
            listed.contains("「我的」 guard · 只管你 · session · 观察中"),
            "{listed}"
        );
        let misfire = json!({"action":"misfire","id":"我的"});
        let noted = tool.call(misfire, &ctx).await.unwrap();
        assert!(noted.contains("不会自动改成真拦"), "{noted}");
        let enable = json!({"action":"update","id":"我的","mode":"enforce"});
        assert!(tool
            .call(enable, &ctx)
            .await
            .unwrap_err()
            .0
            .contains("confirm=true"));
        let disable = json!({"action":"update","id":"我的","enabled":false});
        tool.call(disable, &ctx).await.unwrap();
    }

    #[test]
    fn history_replays_in_the_order_rules_would_hear_it() {
        let call = sa_llm::ToolCall {
            id: "c1".into(),
            name: "shell".into(),
            arguments: r#"{"command":"git push"}"#.into(),
        };
        let shell = |id: &str, arguments: &str| sa_llm::ToolCall {
            id: id.into(),
            name: "shell".into(),
            arguments: arguments.into(),
        };
        let result = |id: &str, content: &str| {
            entry(EntryBody::ToolResult {
                tool_call_id: id.into(),
                content: content.into(),
                is_error: true,
            })
        };
        let user = |content: &str| {
            entry(EntryBody::User {
                content: content.into(),
                message_id: None,
                message_seq: None,
            })
        };
        let entries = vec![
            user("【用户】推上去"),
            entry(EntryBody::Assistant {
                content: "我先推".into(),
                reasoning: None,
                tool_calls: vec![call, shell("c2", "{"), shell("c3", r#"{"command":"ls"}"#)],
            }),
            result("c1", "rejected"),
            result(
                "c2",
                "参数不是合法的 JSON（EOF）。请重新调用，参数要是一个完整的 JSON 对象。",
            ),
            result("c3", "[PreToolUse 钩子拦截] 先跑测试"),
            user("顺便看看测试"),
            entry(EntryBody::Assistant {
                content: "推送被拒了".into(),
                reasoning: None,
                tool_calls: vec![],
            }),
            user("再试"),
            entry(EntryBody::Assistant {
                content: String::new(),
                reasoning: None,
                tool_calls: vec![shell("c4", r#"{"command":"sleep 9"}"#)],
            }),
            result("c4", "（用户在这个工具返回之前点了停止，结果未知。）"),
            user("别等了"),
        ];
        assert_eq!(
            replay(&entries),
            vec![
                ReflexReplay::User("推上去".into()),
                ReflexReplay::ToolCall {
                    tool: "shell".into(),
                    input: r#"{"command":"git push"}"#.into(),
                    output: Some("rejected".into()),
                },
                ReflexReplay::ToolCall {
                    tool: "shell".into(),
                    input: r#"{"command":"ls"}"#.into(),
                    output: None,
                },
                ReflexReplay::User("顺便看看测试".into()),
                ReflexReplay::Model("推送被拒了".into()),
                ReflexReplay::TurnEnd,
                ReflexReplay::User("再试".into()),
                ReflexReplay::ToolCall {
                    tool: "shell".into(),
                    input: r#"{"command":"sleep 9"}"#.into(),
                    output: None,
                },
                ReflexReplay::TurnEnd,
                ReflexReplay::User("别等了".into()),
            ]
        );
    }

    #[test]
    fn rules_hear_what_was_said_not_who_said_it() {
        assert_eq!(spoken("【用户（@Butler）】deploy now"), "deploy now");
        assert_eq!(spoken("deploy now"), "deploy now");
        assert_eq!(spoken("【没有收尾"), "【没有收尾");
    }

    #[test]
    fn blocked_calls_carry_their_reminders() {
        assert_eq!(with_notes("拦下".into(), &[]), "拦下");
        assert_eq!(
            with_notes("拦下".into(), &["先跑测试".into()]),
            "拦下\n先跑测试"
        );
    }
}
