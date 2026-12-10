//! 反射规则：把一条靠自觉记不住的做法做成自动提醒或拦截（03 第 6 节失败免疫）。
//!
//! 传感器在四个时刻（收到的话、Bot 的回复、工具执行前、工具执行后）用正则听事件，亮起时提醒一句；
//! 组合把几条传感器按「全都亮 / 任一亮 / 按顺序依次亮」拼起来，抑制项亮着时算不满足；
//! 拦截在工具执行前把关：输入不满足就拦下，并说明还差什么。

use crate::{now_ms, Audit, Engine, EngineError, Result};
use regex::{Regex, RegexBuilder};
use sa_protocol::{
    BotId, Millis, Reflex, ReflexEvent, ReflexId, ReflexKind, ReflexLifespan, ReflexMode, ReflexOp,
    RoomId, SaveReflexRequest,
};
use sa_store::reflexes::{self as store, ReflexState, PERMANENT_SCOPE};
use sa_store::{bots, rooms, Connection, Transaction};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

/// Bot 管规则用的工具。它永远不被拦：坏掉的拦截规则也拦不住修它的那次调用。
pub const REFLEX_TOOL: &str = "reflex";

const MAX_NAME_CHARS: usize = 60;
const MAX_MESSAGE_CHARS: usize = 2_000;
const MAX_PATTERN_CHARS: usize = 1_000;
/// 只拿前面这么多字去匹配，太长的工具结果不整段跑正则。
const MAX_MATCH_CHARS: usize = 20_000;
const REGEX_SIZE_LIMIT: usize = 1 << 20;
const MAX_DEPTH: usize = 16;
const MAX_PROPAGATE_ROUNDS: usize = 32;
const REGEX_CACHE_LIMIT: usize = 256;
/// 观察期里本来会拦这么多次、一次都没被标成误拦，就自动改成真拦。
pub const PROMOTE_AFTER: u32 = 3;

/// 正则已经命中、还要问判断模型才能亮的传感器（E3）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suspect {
    pub id: ReflexId,
    pub name: String,
    /// 问判断模型的是非题。
    pub question: String,
}

/// 一次事件发生在哪：哪个房间、哪个 Bot、哪个会话。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflexScope {
    pub room_id: RoomId,
    pub bot_id: BotId,
    /// 会话 ID。保持到会话结束的规则在这里亮着。
    pub session: String,
    /// 这个节点开始的时间。之后切换了配置版本，这个节点仍按切换前的规则判断；`None` 时总按当前规则。
    pub started_at: Option<Millis>,
}

/// 工具执行前的判断：拦不拦，以及这次调用触发的提醒。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuardVerdict {
    pub blocked: Option<String>,
    pub notes: Vec<String>,
}

/// 试跑时重放的一件事，按发生的先后排。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReflexReplay {
    User(String),
    Model(String),
    /// 一次工具调用。`output` 是执行完的结果；没执行完（被拦、没批准、点了停止）时为空，
    /// 和平时一样，执行后的规则听不到它。
    ToolCall {
        tool: String,
        input: String,
        output: Option<String>,
    },
    /// 一轮结束：只保持一轮的规则灭掉。
    TurnEnd,
}

/// 拿过去的事重放一遍，这条规则会怎么做。只算这条规则自己的提醒、拦下和放行。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrialReport {
    /// 重放了几件事。
    pub events: usize,
    /// 每次提醒是被哪件事触发的（截短的原文）。
    pub fired: Vec<String>,
    /// 每次拦下的是哪次工具调用。
    pub blocked: Vec<String>,
    pub passed: usize,
    /// 这条规则管不到这个范围（别的 Bot、别的房间），重放不会有结果。
    pub out_of_scope: bool,
}

const TRIAL_EXCERPT_CHARS: usize = 80;

impl Engine {
    pub fn list_reflexes(&self) -> Result<Vec<Reflex>> {
        Ok(self.store.read(store::list)?)
    }

    pub fn get_reflex(&self, id: &ReflexId) -> Result<Option<Reflex>> {
        Ok(self.store.read(|c| store::get(c, id))?)
    }

    pub fn create_reflex(&self, request: SaveReflexRequest) -> Result<Reflex> {
        self.create_reflex_by(None, request)
    }

    /// `by` 是动手的 Bot 的名字；空着就是人做的。
    pub fn create_reflex_by(&self, by: Option<&str>, request: SaveReflexRequest) -> Result<Reflex> {
        let now = now_ms();
        let reflex = build(ReflexId::new(), request, now, now)?;
        self.store.write(|tx| {
            split((|| {
                validate(tx, &reflex)?;
                store::insert(tx, &reflex)?;
                crate::versions::record_in_tx(
                    tx,
                    by.unwrap_or("you"),
                    &format!("新建了规则「{}」", reflex.name),
                )?;
                Ok(())
            })())
        })??;
        self.audit(actor(
            by,
            "reflex.created",
            format!("新建了规则「{}」", reflex.name),
        ));
        Ok(reflex)
    }

    /// 整条改写。改写后这条规则在各个会话里的状态从头算。
    pub fn update_reflex(&self, id: &ReflexId, request: SaveReflexRequest) -> Result<Reflex> {
        self.update_reflex_by(None, id, request)
    }

    pub fn update_reflex_by(
        &self,
        by: Option<&str>,
        id: &ReflexId,
        request: SaveReflexRequest,
    ) -> Result<Reflex> {
        let reflex = self.store.write(|tx| {
            split((|| {
                let Some(old) = store::get(tx, id)? else {
                    return Ok(None);
                };
                let mut request = request;
                if request.mode.is_none() && request.kind == old.kind {
                    request.mode = Some(old.mode);
                }
                let reflex = build(id.clone(), request, old.created_at, now_ms())?;
                validate(tx, &reflex)?;
                if reflex.kind == ReflexKind::Guard {
                    let all = store::list(tx)?;
                    if let Some(user) = all.iter().find(|r| references(r, id)) {
                        return Err(EngineError::Invalid(format!(
                            "规则「{}」把它当输入用，不能改成拦截",
                            user.name
                        )));
                    }
                }
                store::update(tx, &reflex)?;
                store::reset_state(tx, id)?;
                crate::versions::record_in_tx(
                    tx,
                    by.unwrap_or("you"),
                    &format!("改了规则「{}」", reflex.name),
                )?;
                Ok(Some(reflex))
            })())
        })??;
        let reflex = reflex.ok_or_else(|| EngineError::NotFound("没有这条规则".into()))?;
        self.audit(actor(
            by,
            "reflex.updated",
            format!("改了规则「{}」", reflex.name),
        ));
        Ok(reflex)
    }

    /// 删除一条，别的规则里引用它的地方一起去掉。返回是否真的有这条。
    pub fn delete_reflex(&self, id: &ReflexId) -> Result<bool> {
        self.delete_reflex_by(None, id)
    }

    pub fn delete_reflex_by(&self, by: Option<&str>, id: &ReflexId) -> Result<bool> {
        let gone = self.store.write(|tx| {
            split((|| {
                let Some(reflex) = store::get(tx, id)? else {
                    return Ok(None);
                };
                for mut other in store::list(tx)? {
                    if other.id != *id && references(&other, id) {
                        other.inputs.retain(|x| x != id);
                        other.inhibitors.retain(|x| x != id);
                        store::update(tx, &other)?;
                        store::reset_state(tx, &other.id)?;
                    }
                }
                sa_store::antigens::close_draft(tx, id, now_ms())?;
                store::delete(tx, id)?;
                crate::versions::record_in_tx(
                    tx,
                    by.unwrap_or("you"),
                    &format!("删除了规则「{}」", reflex.name),
                )?;
                Ok(Some(reflex))
            })())
        })??;
        let Some(reflex) = gone else {
            return Ok(false);
        };
        self.audit(actor(
            by,
            "reflex.removed",
            format!("删除了规则「{}」", reflex.name),
        ));
        Ok(true)
    }

    /// 先不存，拿这些过去的事在内存里重放一遍，看这条规则（新建的，或者 `replacing` 改写后的）会怎么做。
    /// 别的规则照常参与（组合要用到它们），但都从灭着开始；什么都不写进库里。
    pub fn trial_reflex(
        &self,
        scope: &ReflexScope,
        replacing: Option<&ReflexId>,
        request: SaveReflexRequest,
        history: &[ReflexReplay],
    ) -> Result<(Reflex, TrialReport)> {
        let id = replacing.cloned().unwrap_or_else(ReflexId::new);
        let now = now_ms();
        let mut candidate = build(id.clone(), request, now, now)?;
        let mut reflexes = self.store.read(|c| {
            split((|| {
                validate(c, &candidate)?;
                Ok(store::list(c)?)
            })())
        })??;
        candidate.enabled = true;
        reflexes.retain(|r| r.id != id);
        reflexes.push(candidate.clone());
        let mut report = TrialReport {
            out_of_scope: !in_scope(&candidate, scope),
            ..TrialReport::default()
        };
        let mut eval = Eval::new(scope, reflexes, HashMap::new(), 1);
        for event in history {
            report.events += 1;
            let start = eval.hits.len();
            let excerpt = match event {
                ReflexReplay::User(text) => {
                    eval.sense(ReflexEvent::UserMessage, None, text);
                    short(text)
                }
                ReflexReplay::Model(text) => {
                    eval.sense(ReflexEvent::ModelMessage, None, text);
                    short(text)
                }
                ReflexReplay::ToolCall {
                    tool,
                    input,
                    output,
                } => {
                    eval.sense(ReflexEvent::ToolCall, Some(tool), input);
                    let blocked = tool != REFLEX_TOOL && eval.guard(tool, input).is_some();
                    match output {
                        Some(output) if !blocked => {
                            eval.sense(ReflexEvent::ToolResult, Some(tool), output);
                        }
                        _ => {}
                    }
                    format!("{tool} {}", short(input))
                }
                ReflexReplay::TurnEnd => {
                    eval.end_turn();
                    continue;
                }
            };
            for (hit, outcome) in &eval.hits[start..] {
                if *hit != id {
                    continue;
                }
                match *outcome {
                    "fire" => report.fired.push(excerpt.clone()),
                    "block" | "shadow" => report.blocked.push(excerpt.clone()),
                    _ => report.passed += 1,
                }
            }
        }
        Ok((candidate, report))
    }

    /// 这件事让哪些带复核问题的传感器正则命中了，等着问判断模型。不改任何状态。
    pub fn reflex_suspects(
        &self,
        scope: &ReflexScope,
        event: ReflexEvent,
        tool: Option<&str>,
        text: &str,
    ) -> Result<Vec<Suspect>> {
        if !self.store.read(|c| may_fire(c, scope))? {
            return Ok(vec![]);
        }
        let eval = self.store.read(|c| {
            let reflexes = rules_for(c, scope)?;
            let states = store::states(c, &[scope.session.as_str(), PERMANENT_SCOPE])?;
            Ok::<_, sa_store::StoreError>(Eval::new(scope, reflexes, states, 0))
        })?;
        Ok(eval.suspects(event, tool, text))
    }

    /// 一件事发生了：亮起该亮的传感器和组合，返回要给 Bot 的提醒。
    pub fn reflex_sense(
        &self,
        scope: &ReflexScope,
        event: ReflexEvent,
        tool: Option<&str>,
        text: &str,
    ) -> Result<Vec<String>> {
        self.reflex_sense_judged(scope, event, tool, text, &HashSet::new())
    }

    /// 同 [`Self::reflex_sense`]，`vetoed` 里的传感器被判断模型否了，这次不亮。
    pub fn reflex_sense_judged(
        &self,
        scope: &ReflexScope,
        event: ReflexEvent,
        tool: Option<&str>,
        text: &str,
        vetoed: &HashSet<ReflexId>,
    ) -> Result<Vec<String>> {
        if !self.store.read(|c| may_fire(c, scope))? {
            return Ok(vec![]);
        }
        self.store.write(|tx| {
            split((|| {
                let Some(mut eval) = Eval::load(tx, scope)? else {
                    return Ok(vec![]);
                };
                eval.vetoed = vetoed.clone();
                eval.sense(event, tool, text);
                eval.save(tx)?;
                Ok(eval.notes)
            })())
        })?
    }

    /// 工具执行前：先当作一次「工具调用」事件听一遍，再看有没有拦截规则要拦。
    pub fn reflex_guard(
        &self,
        scope: &ReflexScope,
        tool: &str,
        input: &str,
    ) -> Result<GuardVerdict> {
        self.reflex_guard_judged(scope, tool, input, &HashSet::new())
    }

    /// 同 [`Self::reflex_guard`]，`vetoed` 里的传感器被判断模型否了，这次不亮。
    pub fn reflex_guard_judged(
        &self,
        scope: &ReflexScope,
        tool: &str,
        input: &str,
        vetoed: &HashSet<ReflexId>,
    ) -> Result<GuardVerdict> {
        if !self.store.read(|c| may_fire(c, scope))? {
            return Ok(GuardVerdict::default());
        }
        let verdict = self.store.write(|tx| {
            split((|| {
                // 上次之前就攒够了观察的，这次才转正：每次观察 Bot 都有机会先标误拦。
                // 调 reflex 工具本身不转正，不然标误拦的那次调用会先把规则转正。
                let promoted = if tool == REFLEX_TOOL {
                    vec![]
                } else {
                    promote_ready(tx, scope)?
                };
                let mut notes: Vec<String> = promoted
                    .iter()
                    .map(|r| {
                        format!(
                            "【规则「{}」观察期满】{PROMOTE_AFTER} 次本来会拦都没被标成误拦，从这次起真拦。",
                            r.name
                        )
                    })
                    .collect();
                let Some(mut eval) = Eval::load(tx, scope)? else {
                    return Ok((GuardVerdict::default(), promoted));
                };
                eval.vetoed = vetoed.clone();
                eval.sense(ReflexEvent::ToolCall, Some(tool), input);
                let blocked = if tool == REFLEX_TOOL {
                    None
                } else {
                    eval.guard(tool, input)
                };
                eval.save(tx)?;
                notes.append(&mut eval.notes);
                Ok((GuardVerdict { blocked, notes }, promoted))
            })())
        })??;
        let (verdict, promoted) = verdict;
        for reflex in promoted {
            self.audit(Audit::system(
                "reflex.promoted",
                format!("规则「{}」观察期满，改成真拦", reflex.name),
            ));
        }
        Ok(verdict)
    }

    /// Bot 或人认定拦截规则这次（本来会）拦错了。观察中的规则因此不会自动改成真拦，要先改准。
    pub fn reflex_misfire(
        &self,
        by: Option<&str>,
        scope: &ReflexScope,
        id: &ReflexId,
    ) -> Result<Reflex> {
        let reflex = self.store.write(|tx| {
            split((|| {
                let Some(reflex) = store::get(tx, id)? else {
                    return Err(EngineError::NotFound("没有这条规则".into()));
                };
                if reflex.kind != ReflexKind::Guard {
                    return Err(EngineError::Invalid("只有拦截规则能标误拦".into()));
                }
                store::record_hit(
                    tx,
                    id,
                    "misfire",
                    Some(&scope.room_id),
                    Some(&scope.bot_id),
                    now_ms(),
                )?;
                Ok(reflex)
            })())
        })??;
        self.audit(actor(
            by,
            "reflex.misfire",
            format!("把规则「{}」这次的拦截标成误拦", reflex.name),
        ));
        Ok(reflex)
    }

    /// 先存着，等这个会话下一轮开始时再给 Bot（回复里触发的提醒这一轮已经送不到了）。
    pub fn reflex_defer(&self, scope: &ReflexScope, notes: &[String]) -> Result<()> {
        if notes.is_empty() {
            return Ok(());
        }
        let now = now_ms();
        self.store.write(|tx| {
            split((|| {
                for note in notes {
                    store::push_pending(tx, &scope.session, note, now)?;
                }
                Ok(())
            })())
        })?
    }

    pub fn reflex_take_pending(&self, scope: &ReflexScope) -> Result<Vec<String>> {
        if !self.store.read(|c| store::has_pending(c, &scope.session))? {
            return Ok(vec![]);
        }
        Ok(self
            .store
            .write(|tx| store::take_pending(tx, &scope.session))?)
    }

    /// 一轮结束：只保持一轮的规则都灭掉。
    pub fn reflex_end_turn(&self, scope: &ReflexScope) -> Result<()> {
        Ok(self.store.write(|tx| store::end_turn(tx, &scope.session))?)
    }
}

/// 管着这次调用的观察中拦截：从上次改写起本来会拦够了次数、没被标过误拦，就改成真拦。
/// 只转管着这个 Bot 的，转正提示才能落到该听的 Bot 身上。
fn promote_ready(tx: &Transaction<'_>, scope: &ReflexScope) -> Result<Vec<Reflex>> {
    let mut promoted = vec![];
    for mut reflex in store::list(tx)? {
        if reflex.kind != ReflexKind::Guard
            || reflex.mode != ReflexMode::Observe
            || !in_scope(&reflex, scope)
        {
            continue;
        }
        let hits = store::hits_since(tx, &reflex.id, reflex.updated_at)?;
        let count = |outcome: &str| hits.get(outcome).copied().unwrap_or(0);
        // 用户说拦错了（override）和 Bot 标误拦一样，观察期里有过就不转正。
        if count("shadow") < PROMOTE_AFTER || count("misfire") > 0 || count("override") > 0 {
            continue;
        }
        reflex.mode = ReflexMode::Enforce;
        reflex.updated_at = now_ms();
        store::update(tx, &reflex)?;
        promoted.push(reflex);
    }
    Ok(promoted)
}

/// 把业务错误从事务里带出来：存储出错就回滚，规则写错了照常返回（出错前什么都还没写）。
fn split<T>(result: Result<T>) -> sa_store::Result<Result<T>> {
    match result {
        Err(EngineError::Store(e)) => Err(e),
        other => Ok(other),
    }
}

fn actor(by: Option<&str>, action: &str, summary: String) -> Audit {
    match by {
        Some(name) => Audit::bot(name, action, summary),
        None => Audit::user(action, summary),
    }
}

fn short(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = flat.chars();
    let mut out: String = chars.by_ref().take(TRIAL_EXCERPT_CHARS).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

/// 这个范围该用的规则：节点开始后切换过版本，用第一次切换前的那份；否则用当前的。
fn rules_for(conn: &Connection, scope: &ReflexScope) -> sa_store::Result<Vec<Reflex>> {
    if let Some(since) = scope.started_at {
        if let Some(rules) = store::snapshot_after(conn, since)? {
            return Ok(rules);
        }
    }
    store::list(conn)
}

fn may_fire(conn: &Connection, scope: &ReflexScope) -> sa_store::Result<bool> {
    Ok(store::any_enabled(conn)?
        || match scope.started_at {
            Some(since) => store::has_snapshot_after(conn, since)?,
            None => false,
        })
}

fn in_scope(reflex: &Reflex, scope: &ReflexScope) -> bool {
    reflex.bot_id.as_ref().is_none_or(|b| *b == scope.bot_id)
        && reflex
            .room_id
            .as_ref()
            .is_none_or(|room| *room == scope.room_id)
}

/// 把一条已有的规则原样写回成保存请求，改一两项后拿去 `update_reflex` 或 `trial_reflex`。
pub(crate) fn request_of(reflex: &Reflex) -> SaveReflexRequest {
    SaveReflexRequest {
        name: reflex.name.clone(),
        kind: reflex.kind,
        bot_id: reflex.bot_id.clone(),
        room_id: reflex.room_id.clone(),
        event: reflex.event,
        tool: reflex.tool.clone(),
        pattern: reflex.pattern.clone(),
        judge: reflex.judge.clone(),
        op: Some(reflex.op),
        inputs: Some(reflex.inputs.clone()),
        inhibitors: Some(reflex.inhibitors.clone()),
        message: Some(reflex.message.clone()),
        lifespan: Some(reflex.lifespan),
        enabled: Some(reflex.enabled),
        mode: None,
    }
}

pub(crate) fn build(
    id: ReflexId,
    request: SaveReflexRequest,
    created_at: i64,
    updated_at: i64,
) -> Result<Reflex> {
    let trimmed = |s: Option<String>| s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let name = request.name.trim().to_string();
    if name.is_empty() {
        return Err(EngineError::Invalid("规则名不能为空".into()));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(EngineError::Invalid(format!(
            "规则名不能超过 {MAX_NAME_CHARS} 个字"
        )));
    }
    let message = request.message.unwrap_or_default().trim().to_string();
    if message.chars().count() > MAX_MESSAGE_CHARS {
        return Err(EngineError::Invalid(format!(
            "提醒的话不能超过 {MAX_MESSAGE_CHARS} 个字"
        )));
    }
    let pattern = request.pattern.filter(|p| !p.trim().is_empty());
    if let Some(pattern) = &pattern {
        if pattern.chars().count() > MAX_PATTERN_CHARS {
            return Err(EngineError::Invalid(format!(
                "正则不能超过 {MAX_PATTERN_CHARS} 个字"
            )));
        }
        compile(pattern).map_err(|e| EngineError::Invalid(format!("正则写错了：{e}")))?;
    }
    let judge = trimmed(request.judge);
    if judge
        .as_ref()
        .is_some_and(|j| j.chars().count() > MAX_MESSAGE_CHARS)
    {
        return Err(EngineError::Invalid(format!(
            "复核问题不能超过 {MAX_MESSAGE_CHARS} 个字"
        )));
    }
    let reflex = Reflex {
        judge,
        id,
        name,
        kind: request.kind,
        bot_id: request.bot_id,
        room_id: request.room_id,
        event: request.event,
        tool: trimmed(request.tool),
        pattern,
        op: request.op.unwrap_or_default(),
        inputs: request.inputs.unwrap_or_default(),
        inhibitors: request.inhibitors.unwrap_or_default(),
        message,
        lifespan: request.lifespan.unwrap_or_default(),
        enabled: request.enabled.unwrap_or(true),
        mode: match request.kind {
            ReflexKind::Guard => request.mode.unwrap_or(ReflexMode::Observe),
            _ => ReflexMode::Enforce,
        },
        created_at,
        updated_at,
    };
    let invalid = |m: &str| Err(EngineError::Invalid(m.into()));
    if reflex.judge.is_some() && reflex.kind != ReflexKind::Sensor {
        return invalid("只有传感器能加判断模型复核");
    }
    if request.mode == Some(ReflexMode::Observe) && reflex.kind != ReflexKind::Guard {
        return invalid("只有拦截有观察期");
    }
    match reflex.kind {
        ReflexKind::Sensor => {
            let Some(event) = reflex.event else {
                return invalid("传感器要说明听哪个时刻");
            };
            if reflex.pattern.is_none() {
                return invalid("传感器要给一个正则");
            }
            if reflex.tool.is_some()
                && !matches!(event, ReflexEvent::ToolCall | ReflexEvent::ToolResult)
            {
                return invalid("只有听工具调用或工具结果的传感器才能限定工具");
            }
            if !reflex.inputs.is_empty() || !reflex.inhibitors.is_empty() {
                return invalid("传感器没有输入和抑制项");
            }
        }
        ReflexKind::Logic => {
            if reflex.event.is_some() || reflex.tool.is_some() || reflex.pattern.is_some() {
                return invalid("组合不直接听事件，只看输入");
            }
            if reflex.inputs.is_empty() {
                return invalid("组合至少要有一个输入");
            }
        }
        ReflexKind::Guard => {
            if reflex.event.is_some() {
                return invalid("拦截只在工具执行前起作用，不用选时刻");
            }
            if reflex.tool.is_none() {
                return invalid("拦截要说明拦哪个工具");
            }
            if reflex.op == ReflexOp::Chain {
                return invalid("拦截不能按顺序组合输入，先做一条按顺序的组合再当输入");
            }
        }
    }
    Ok(reflex)
}

fn validate(tx: &Connection, reflex: &Reflex) -> Result<()> {
    if let Some(bot) = &reflex.bot_id {
        if bots::get(tx, bot)?.is_none() {
            return Err(EngineError::Invalid("没有这个 Bot".into()));
        }
    }
    if let Some(room) = &reflex.room_id {
        if rooms::get(tx, room)?.is_none() {
            return Err(EngineError::Invalid("没有这个房间".into()));
        }
    }
    let all: HashMap<ReflexId, Reflex> = store::list(tx)?
        .into_iter()
        .map(|r| (r.id.clone(), r))
        .collect();
    check_links(all, reflex)
}

/// 查 `reflex` 的输入和抑制项都在 `all` 里、不是拦截、不成环。
pub(crate) fn check_links(mut all: HashMap<ReflexId, Reflex>, reflex: &Reflex) -> Result<()> {
    for id in reflex.inputs.iter().chain(&reflex.inhibitors) {
        if *id == reflex.id {
            return Err(EngineError::Invalid("规则不能引用自己".into()));
        }
        match all.get(id) {
            None => return Err(EngineError::Invalid(format!("没有规则 {id}"))),
            Some(r) if r.kind == ReflexKind::Guard => {
                return Err(EngineError::Invalid(format!(
                    "「{}」是拦截，不能当输入或抑制项",
                    r.name
                )))
            }
            Some(_) => {}
        }
    }
    all.insert(reflex.id.clone(), reflex.clone());
    if has_cycle(&all, &reflex.id) {
        return Err(EngineError::Invalid("规则之间不能互相引用成环".into()));
    }
    Ok(())
}

pub(crate) fn references(reflex: &Reflex, id: &ReflexId) -> bool {
    reflex.inputs.contains(id) || reflex.inhibitors.contains(id)
}

pub(crate) fn has_cycle(all: &HashMap<ReflexId, Reflex>, start: &ReflexId) -> bool {
    fn visit(
        all: &HashMap<ReflexId, Reflex>,
        id: &ReflexId,
        start: &ReflexId,
        seen: &mut HashSet<ReflexId>,
    ) -> bool {
        let Some(reflex) = all.get(id) else {
            return false;
        };
        for next in reflex.inputs.iter().chain(&reflex.inhibitors) {
            if next == start {
                return true;
            }
            if seen.insert(next.clone()) && visit(all, next, start, seen) {
                return true;
            }
        }
        false
    }
    visit(all, start, start, &mut HashSet::new())
}

fn compile(pattern: &str) -> std::result::Result<Regex, regex::Error> {
    static CACHE: OnceLock<Mutex<HashMap<String, Regex>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(re) = cache.lock().unwrap().get(pattern) {
        return Ok(re.clone());
    }
    let re = RegexBuilder::new(pattern)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()?;
    let mut cache = cache.lock().unwrap();
    if cache.len() >= REGEX_CACHE_LIMIT {
        cache.clear();
    }
    cache.insert(pattern.to_string(), re.clone());
    Ok(re)
}

fn pattern_matches(pattern: &str, text: &str) -> bool {
    let text = match text.char_indices().nth(MAX_MATCH_CHARS) {
        Some((end, _)) => &text[..end],
        None => text,
    };
    compile(pattern)
        .map(|re| re.is_match(text))
        .unwrap_or(false)
}

fn tool_matches(pattern: &str, tool: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    match pattern.strip_suffix('*') {
        Some(prefix) => tool.starts_with(prefix),
        None => tool == pattern,
    }
}

/// 一次判断要用的东西：这个范围里生效的规则、它们的状态、这次产生的提醒和命中。
struct Eval {
    scope: ReflexScope,
    reflexes: Vec<Reflex>,
    index: HashMap<ReflexId, usize>,
    states: HashMap<(String, ReflexId), ReflexState>,
    dirty: HashSet<(String, ReflexId)>,
    next_seq: i64,
    notes: Vec<String>,
    hits: Vec<(ReflexId, &'static str)>,
    /// 判断模型这次否了的传感器。
    vetoed: HashSet<ReflexId>,
    /// 用的是切换前的旧规则、和现在库里那条已经不一样的规则：只给这个节点判断，
    /// 不写状态，也不记命中，免得算到新规则头上。
    stale: HashSet<ReflexId>,
}

impl Eval {
    /// 这个范围里一条生效的规则都没有时返回 `None`。
    fn load(tx: &Transaction<'_>, scope: &ReflexScope) -> Result<Option<Self>> {
        let reflexes = rules_for(tx, scope)?;
        if !reflexes.iter().any(|r| r.enabled && in_scope(r, scope)) {
            return Ok(None);
        }
        let current: HashMap<ReflexId, Reflex> = store::list(tx)?
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        let stale = reflexes
            .iter()
            .filter(|r| current.get(&r.id) != Some(*r))
            .map(|r| r.id.clone())
            .collect();
        let states = store::states(tx, &[scope.session.as_str(), PERMANENT_SCOPE])?;
        let mut eval = Self::new(scope, reflexes, states, store::next_seq(tx)?);
        eval.stale = stale;
        Ok(Some(eval))
    }

    fn new(
        scope: &ReflexScope,
        reflexes: Vec<Reflex>,
        states: HashMap<(String, ReflexId), ReflexState>,
        next_seq: i64,
    ) -> Self {
        let reflexes: Vec<Reflex> = reflexes
            .into_iter()
            .filter(|r| r.enabled && in_scope(r, scope))
            .collect();
        let index = reflexes
            .iter()
            .enumerate()
            .map(|(i, r)| (r.id.clone(), i))
            .collect();
        Self {
            scope: scope.clone(),
            reflexes,
            index,
            states,
            dirty: HashSet::new(),
            next_seq,
            notes: vec![],
            hits: vec![],
            vetoed: HashSet::new(),
            stale: HashSet::new(),
        }
    }

    /// 和库里的一轮结束一样：只保持一轮的规则灭掉。
    fn end_turn(&mut self) {
        let turn: HashSet<&ReflexId> = self
            .reflexes
            .iter()
            .filter(|r| r.lifespan == ReflexLifespan::Turn)
            .map(|r| &r.id)
            .collect();
        self.states.retain(|(_, id), _| !turn.contains(id));
    }

    fn key(&self, reflex: &Reflex) -> (String, ReflexId) {
        let scope = match reflex.lifespan {
            ReflexLifespan::Permanent => PERMANENT_SCOPE.to_string(),
            _ => self.scope.session.clone(),
        };
        (scope, reflex.id.clone())
    }

    fn state(&self, reflex: &Reflex) -> ReflexState {
        self.states
            .get(&self.key(reflex))
            .copied()
            .unwrap_or_default()
    }

    fn set_state(&mut self, i: usize, state: ReflexState) {
        let key = self.key(&self.reflexes[i]);
        self.states.insert(key.clone(), state);
        self.dirty.insert(key);
    }

    fn seq(&mut self) -> i64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        seq
    }

    fn fire(&mut self, i: usize) {
        let reflex = &self.reflexes[i];
        if !reflex.message.is_empty() {
            self.notes
                .push(format!("【提醒 · {}】{}", reflex.name, reflex.message));
        }
        self.hits.push((reflex.id.clone(), "fire"));
    }

    /// 现在亮不亮。不在这个范围里生效的规则算不亮。
    fn is_active(&self, id: &ReflexId, depth: usize) -> bool {
        if depth > MAX_DEPTH {
            return false;
        }
        let Some(&i) = self.index.get(id) else {
            return false;
        };
        let reflex = &self.reflexes[i];
        let on = match reflex.kind {
            ReflexKind::Sensor => self.state(reflex).active,
            ReflexKind::Logic | ReflexKind::Guard => self.powered(reflex, depth),
        };
        on && !reflex
            .inhibitors
            .iter()
            .any(|x| self.is_active(x, depth + 1))
    }

    fn powered(&self, reflex: &Reflex, depth: usize) -> bool {
        if reflex.inputs.is_empty() {
            return false;
        }
        match reflex.op {
            ReflexOp::And => reflex.inputs.iter().all(|x| self.is_active(x, depth + 1)),
            ReflexOp::Or => reflex.inputs.iter().any(|x| self.is_active(x, depth + 1)),
            ReflexOp::Chain => self.state(reflex).chain_pos as usize >= reflex.inputs.len(),
        }
    }

    /// 这条传感器的正则听到了这件事（还没亮的才算）。
    fn hears(&self, reflex: &Reflex, event: ReflexEvent, tool: Option<&str>, text: &str) -> bool {
        if reflex.kind != ReflexKind::Sensor || reflex.event != Some(event) {
            return false;
        }
        if let Some(want) = &reflex.tool {
            if !tool.is_some_and(|t| tool_matches(want, t)) {
                return false;
            }
        }
        reflex
            .pattern
            .as_deref()
            .is_some_and(|p| pattern_matches(p, text))
            && !self.state(reflex).active
    }

    fn suspects(&self, event: ReflexEvent, tool: Option<&str>, text: &str) -> Vec<Suspect> {
        self.reflexes
            .iter()
            .filter(|r| self.hears(r, event, tool, text))
            .filter_map(|r| {
                r.judge.as_ref().map(|question| Suspect {
                    id: r.id.clone(),
                    name: r.name.clone(),
                    question: question.clone(),
                })
            })
            .collect()
    }

    fn sense(&mut self, event: ReflexEvent, tool: Option<&str>, text: &str) {
        for i in 0..self.reflexes.len() {
            let reflex = &self.reflexes[i];
            if !self.hears(reflex, event, tool, text) || self.vetoed.contains(&reflex.id) {
                continue;
            }
            let seq = self.seq();
            let state = ReflexState {
                active: true,
                seq,
                ..self.state(&self.reflexes[i])
            };
            self.set_state(i, state);
            self.fire(i);
        }
        self.propagate();
    }

    /// 组合按输入重新算，直到不再变化。刚亮起的提醒一次。
    fn propagate(&mut self) {
        for _ in 0..MAX_PROPAGATE_ROUNDS {
            let mut changed = false;
            for i in 0..self.reflexes.len() {
                if self.reflexes[i].kind != ReflexKind::Logic {
                    continue;
                }
                if self.reflexes[i].op == ReflexOp::Chain && self.advance_chain(i) {
                    changed = true;
                }
                let reflex = &self.reflexes[i];
                let now = self.is_active(&reflex.id, 0);
                let mut state = self.state(reflex);
                if now && !state.active {
                    state.active = true;
                    state.seq = self.seq();
                    self.set_state(i, state);
                    self.fire(i);
                    changed = true;
                } else if !now && state.active && reflex.op != ReflexOp::Chain {
                    // 输入灭了，下次再满足时还要再提醒一次。
                    state.active = false;
                    self.set_state(i, state);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    /// 按顺序组合：下一个输入在上一步之后亮起，才往前走一步。
    fn advance_chain(&mut self, i: usize) -> bool {
        let reflex = &self.reflexes[i];
        let mut state = self.state(reflex);
        let mut moved = false;
        while (state.chain_pos as usize) < reflex.inputs.len() {
            let member = &reflex.inputs[state.chain_pos as usize];
            let Some(&m) = self.index.get(member) else {
                break;
            };
            let member_state = self.state(&self.reflexes[m]);
            if !self.is_active(member, 1) || member_state.seq <= state.chain_seq {
                break;
            }
            state.chain_pos += 1;
            state.chain_seq = member_state.seq;
            moved = true;
        }
        if moved {
            self.set_state(i, state);
        }
        moved
    }

    /// 拦不拦：匹配上的拦截规则里只要有一条输入不满足就拦，原因合在一起说。
    fn guard(&mut self, tool: &str, input: &str) -> Option<String> {
        let mut reasons = vec![];
        for i in 0..self.reflexes.len() {
            let reflex = &self.reflexes[i];
            if reflex.kind != ReflexKind::Guard {
                continue;
            }
            if !reflex
                .tool
                .as_deref()
                .is_some_and(|t| tool_matches(t, tool))
            {
                continue;
            }
            if let Some(pattern) = &reflex.pattern {
                if !pattern_matches(pattern, input) {
                    continue;
                }
            }
            if self.is_active(&reflex.id, 0) {
                self.hits.push((reflex.id.clone(), "pass"));
                continue;
            }
            let reason = if reflex.message.is_empty() {
                "条件还没满足".to_string()
            } else {
                reflex.message.clone()
            };
            if reflex.mode == ReflexMode::Observe {
                // 旧版本的规则已经换了内容，误拦记到它头上会算给现在这条。
                let misfire = if self.stale.contains(&reflex.id) {
                    String::new()
                } else {
                    format!(
                        "不该拦的话用 reflex 工具 action=misfire、id={} 记一次误拦。",
                        reflex.id
                    )
                };
                self.notes.push(format!(
                    "【规则「{}」观察中，这次没拦】本来会拦下：{reason}。{misfire}",
                    reflex.name
                ));
                self.hits.push((reflex.id.clone(), "shadow"));
                continue;
            }
            reasons.push(format!("【规则「{}」拦下了这次操作】{reason}", reflex.name));
            self.hits.push((reflex.id.clone(), "block"));
        }
        (!reasons.is_empty()).then(|| reasons.join("\n"))
    }

    fn save(&self, tx: &Transaction<'_>) -> Result<()> {
        for key in &self.dirty {
            // 旧规则的状态不落库：会话状态会被同会话的下一个节点拿去配新规则，删掉的规则还会撞外键。
            if self.stale.contains(&key.1) {
                continue;
            }
            let state = self.states[key];
            if state == ReflexState::default() {
                store::clear_state(tx, &key.0, &key.1)?;
            } else {
                store::put_state(tx, &key.0, &key.1, state)?;
            }
        }
        let now = now_ms();
        for (id, outcome) in self.hits.iter().filter(|(id, _)| !self.stale.contains(id)) {
            store::record_hit(
                tx,
                id,
                outcome,
                Some(&self.scope.room_id),
                Some(&self.scope.bot_id),
                now,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_store::Store;

    fn setup() -> (Engine, ReflexScope) {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        engine.ensure_defaults().unwrap();
        let room_id = engine.list_rooms().unwrap().remove(0).id;
        let bot_id = engine.list_bots().unwrap().remove(0).id;
        let scope = ReflexScope {
            room_id,
            bot_id,
            session: "s1".into(),
            started_at: None,
        };
        (engine, scope)
    }

    fn request(name: &str, kind: ReflexKind) -> SaveReflexRequest {
        SaveReflexRequest {
            mode: Some(ReflexMode::Enforce),
            judge: None,
            name: name.into(),
            kind,
            bot_id: None,
            room_id: None,
            event: None,
            tool: None,
            pattern: None,
            op: None,
            inputs: None,
            inhibitors: None,
            message: None,
            lifespan: None,
            enabled: None,
        }
    }

    fn sensor(engine: &Engine, name: &str, event: ReflexEvent, pattern: &str) -> Reflex {
        engine
            .create_reflex(SaveReflexRequest {
                judge: None,
                event: Some(event),
                pattern: Some(pattern.into()),
                message: Some(format!("{name} 亮了")),
                ..request(name, ReflexKind::Sensor)
            })
            .unwrap()
    }

    fn logic(engine: &Engine, name: &str, op: ReflexOp, inputs: &[&Reflex]) -> Reflex {
        engine
            .create_reflex(SaveReflexRequest {
                judge: None,
                op: Some(op),
                inputs: Some(inputs.iter().map(|r| r.id.clone()).collect()),
                message: Some(format!("{name} 满足")),
                ..request(name, ReflexKind::Logic)
            })
            .unwrap()
    }

    fn user(engine: &Engine, scope: &ReflexScope, text: &str) -> Vec<String> {
        engine
            .reflex_sense(scope, ReflexEvent::UserMessage, None, text)
            .unwrap()
    }

    #[test]
    fn sensor_reminds_once_until_its_lifespan_ends() {
        let (engine, scope) = setup();
        engine
            .create_reflex(SaveReflexRequest {
                judge: None,
                event: Some(ReflexEvent::UserMessage),
                pattern: Some("(?i)deploy".into()),
                message: Some("先跑测试".into()),
                lifespan: Some(ReflexLifespan::Turn),
                ..request("上线前", ReflexKind::Sensor)
            })
            .unwrap();

        assert!(user(&engine, &scope, "你好").is_empty());
        assert_eq!(
            user(&engine, &scope, "please Deploy"),
            vec!["【提醒 · 上线前】先跑测试".to_string()]
        );
        assert!(user(&engine, &scope, "deploy again").is_empty());
        engine.reflex_end_turn(&scope).unwrap();
        assert_eq!(user(&engine, &scope, "deploy").len(), 1);
    }

    #[test]
    fn session_and_permanent_lifespans_are_kept_apart() {
        let (engine, scope) = setup();
        sensor(&engine, "会话", ReflexEvent::UserMessage, "x");
        engine
            .create_reflex(SaveReflexRequest {
                judge: None,
                event: Some(ReflexEvent::UserMessage),
                pattern: Some("x".into()),
                message: Some("永久".into()),
                lifespan: Some(ReflexLifespan::Permanent),
                ..request("永久", ReflexKind::Sensor)
            })
            .unwrap();
        assert_eq!(user(&engine, &scope, "x").len(), 2);
        engine.reflex_end_turn(&scope).unwrap();
        assert!(user(&engine, &scope, "x").is_empty());

        let other = ReflexScope {
            session: "s2".into(),
            started_at: None,
            ..scope.clone()
        };
        assert_eq!(
            user(&engine, &other, "x"),
            vec!["【提醒 · 会话】会话 亮了".to_string()]
        );
    }

    #[test]
    fn sensors_only_hear_their_event_tool_and_scope() {
        let (engine, scope) = setup();
        engine
            .create_reflex(SaveReflexRequest {
                judge: None,
                event: Some(ReflexEvent::ToolResult),
                tool: Some("git_*".into()),
                pattern: Some("conflict".into()),
                message: Some("先解决冲突".into()),
                ..request("冲突", ReflexKind::Sensor)
            })
            .unwrap();
        let other_room = engine.create_room("别处").unwrap().id;
        engine
            .create_reflex(SaveReflexRequest {
                judge: None,
                event: Some(ReflexEvent::UserMessage),
                pattern: Some("conflict".into()),
                room_id: Some(other_room),
                message: Some("别处".into()),
                ..request("别处", ReflexKind::Sensor)
            })
            .unwrap();

        assert!(user(&engine, &scope, "conflict").is_empty());
        let sense = |tool| {
            engine
                .reflex_sense(
                    &scope,
                    ReflexEvent::ToolResult,
                    Some(tool),
                    "merge conflict",
                )
                .unwrap()
        };
        assert!(sense("shell").is_empty());
        assert_eq!(sense("git_merge").len(), 1);
    }

    #[test]
    fn and_or_logic_follow_their_inputs_and_inhibitors() {
        let (engine, scope) = setup();
        let a = sensor(&engine, "A", ReflexEvent::UserMessage, "alpha");
        let b = sensor(&engine, "B", ReflexEvent::ModelMessage, "beta");
        let both = logic(&engine, "AB", ReflexOp::And, &[&a, &b]);
        let either = logic(&engine, "A或B", ReflexOp::Or, &[&a, &b]);
        let stop = sensor(&engine, "停", ReflexEvent::UserMessage, "stop");
        let mut req = request("AB", ReflexKind::Logic);
        req.op = Some(ReflexOp::And);
        req.inputs = Some(vec![a.id.clone(), b.id.clone()]);
        req.inhibitors = Some(vec![stop.id.clone()]);
        req.message = Some("AB 满足".into());
        engine.update_reflex(&both.id, req).unwrap();
        let _ = either;

        let notes = user(&engine, &scope, "alpha");
        assert!(notes.iter().any(|n| n.contains("A或B")));
        assert!(!notes.iter().any(|n| n.contains("【提醒 · AB】")));
        let notes = engine
            .reflex_sense(&scope, ReflexEvent::ModelMessage, None, "beta")
            .unwrap();
        assert!(notes.iter().any(|n| n.contains("【提醒 · AB】")));

        let other = ReflexScope {
            session: "s2".into(),
            started_at: None,
            ..scope.clone()
        };
        user(&engine, &other, "stop");
        user(&engine, &other, "alpha");
        let notes = engine
            .reflex_sense(&other, ReflexEvent::ModelMessage, None, "beta")
            .unwrap();
        assert!(!notes.iter().any(|n| n.contains("【提醒 · AB】")));
    }

    #[test]
    fn chain_needs_its_inputs_in_order() {
        let (engine, scope) = setup();
        let a = sensor(&engine, "读", ReflexEvent::UserMessage, "read");
        let b = sensor(&engine, "改", ReflexEvent::UserMessage, "edit");
        logic(&engine, "先读后改", ReflexOp::Chain, &[&a, &b]);

        let notes = user(&engine, &scope, "edit");
        assert!(!notes.iter().any(|n| n.contains("先读后改")));
        user(&engine, &scope, "read");
        // 「改」已经亮着，是在「读」之前亮的，不算按顺序。
        assert!(!user(&engine, &scope, "edit")
            .iter()
            .any(|n| n.contains("先读后改")));

        let other = ReflexScope {
            session: "s2".into(),
            started_at: None,
            ..scope.clone()
        };
        user(&engine, &other, "read");
        let notes = user(&engine, &other, "edit");
        assert!(notes.iter().any(|n| n.contains("先读后改")));
    }

    #[test]
    fn guard_blocks_until_its_condition_is_met() {
        let (engine, scope) = setup();
        let approved = sensor(&engine, "同意", ReflexEvent::UserMessage, "同意发送");
        let guard = engine
            .create_reflex(SaveReflexRequest {
                judge: None,
                tool: Some("send_*".into()),
                pattern: Some("@".into()),
                inputs: Some(vec![approved.id.clone()]),
                message: Some("要先问过用户".into()),
                ..request("发信要同意", ReflexKind::Guard)
            })
            .unwrap();

        assert_eq!(
            engine.reflex_guard(&scope, "shell", "ls").unwrap(),
            GuardVerdict::default()
        );
        assert!(engine
            .reflex_guard(&scope, "send_mail", "no address")
            .unwrap()
            .blocked
            .is_none());
        let verdict = engine.reflex_guard(&scope, "send_mail", "a@b.c").unwrap();
        assert_eq!(
            verdict.blocked.as_deref(),
            Some("【规则「发信要同意」拦下了这次操作】要先问过用户")
        );
        assert!(engine
            .reflex_guard(&scope, REFLEX_TOOL, "a@b.c")
            .unwrap()
            .blocked
            .is_none());

        user(&engine, &scope, "我同意发送");
        assert!(engine
            .reflex_guard(&scope, "send_mail", "a@b.c")
            .unwrap()
            .blocked
            .is_none());

        let hits = engine.store.read(store::hit_counts).unwrap();
        assert_eq!(hits.get(&(guard.id.clone(), "block".into())), Some(&1));
        assert_eq!(hits.get(&(guard.id.clone(), "pass".into())), Some(&1));
    }

    #[test]
    fn guard_without_inputs_always_blocks_and_disabled_rules_sleep() {
        let (engine, scope) = setup();
        let guard = engine
            .create_reflex(SaveReflexRequest {
                judge: None,
                tool: Some("*".into()),
                pattern: Some("rm -rf /".into()),
                ..request("别删根目录", ReflexKind::Guard)
            })
            .unwrap();
        let verdict = engine.reflex_guard(&scope, "shell", "rm -rf /").unwrap();
        assert!(verdict.blocked.unwrap().contains("条件还没满足"));

        let mut req = request("别删根目录", ReflexKind::Guard);
        req.tool = Some("*".into());
        req.pattern = Some("rm -rf /".into());
        req.enabled = Some(false);
        engine.update_reflex(&guard.id, req).unwrap();
        assert!(engine
            .reflex_guard(&scope, "shell", "rm -rf /")
            .unwrap()
            .blocked
            .is_none());
    }

    #[test]
    fn new_guards_watch_first_and_enforce_after_clean_observations() {
        let (engine, scope) = setup();
        let guard = engine
            .create_reflex(SaveReflexRequest {
                tool: Some("shell".into()),
                pattern: Some("git push".into()),
                message: Some("先跑测试".into()),
                mode: None,
                ..request("推送前", ReflexKind::Guard)
            })
            .unwrap();
        assert_eq!(guard.mode, ReflexMode::Observe);
        for _ in 1..PROMOTE_AFTER {
            let verdict = engine.reflex_guard(&scope, "shell", "git push").unwrap();
            assert!(verdict.blocked.is_none());
            assert!(verdict.notes[0].contains("观察中，这次没拦"), "{verdict:?}");
            assert!(verdict.notes[0].contains("先跑测试"), "{verdict:?}");
        }
        let last = engine.reflex_guard(&scope, "shell", "git push").unwrap();
        assert!(last.blocked.is_none());
        assert!(last.notes[0].contains("观察中，这次没拦"), "{last:?}");
        assert_eq!(
            engine.get_reflex(&guard.id).unwrap().unwrap().mode,
            ReflexMode::Observe
        );
        let first = engine.reflex_guard(&scope, "shell", "git push").unwrap();
        assert!(first.blocked.is_some());
        assert!(
            first.notes.iter().any(|n| n.contains("观察期满")),
            "{first:?}"
        );
        assert_eq!(
            engine.get_reflex(&guard.id).unwrap().unwrap().mode,
            ReflexMode::Enforce
        );
        let hits = engine.store.read(store::hit_counts).unwrap();
        assert_eq!(
            hits.get(&(guard.id.clone(), "shadow".into())),
            Some(&PROMOTE_AFTER)
        );
        let audit = engine
            .list_audit(
                &crate::AuditFilter {
                    action: Some("reflex.promoted".into()),
                    ..Default::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(audit.entries.len(), 1);

        // 改写时没说方式就沿用；改成别的种类再改回拦截要重新观察。
        let mut keep = request("推送前", ReflexKind::Guard);
        keep.tool = Some("shell".into());
        keep.mode = None;
        let kept = engine.update_reflex(&guard.id, keep.clone()).unwrap();
        assert_eq!(kept.mode, ReflexMode::Enforce);
        assert!(matches!(
            engine.create_reflex(SaveReflexRequest {
                event: Some(ReflexEvent::UserMessage),
                pattern: Some("x".into()),
                mode: Some(ReflexMode::Observe),
                ..request("传感器不观察", ReflexKind::Sensor)
            }),
            Err(EngineError::Invalid(_))
        ));
    }

    #[test]
    fn promotion_notices_stay_with_the_bots_the_guard_applies_to() {
        let (engine, scope) = setup();
        let guard = engine
            .create_reflex(SaveReflexRequest {
                bot_id: Some(scope.bot_id.clone()),
                tool: Some("shell".into()),
                mode: None,
                ..request("只管我", ReflexKind::Guard)
            })
            .unwrap();
        sensor(&engine, "全队都听", ReflexEvent::ToolCall, "zzz");
        for _ in 0..PROMOTE_AFTER {
            engine.reflex_guard(&scope, "shell", "ls").unwrap();
        }
        let other = ReflexScope {
            bot_id: BotId::from("someone-else".to_string()),
            ..scope.clone()
        };
        let verdict = engine.reflex_guard(&other, "shell", "ls").unwrap();
        assert!(verdict.blocked.is_none(), "{verdict:?}");
        assert!(verdict.notes.is_empty(), "{verdict:?}");
        assert_eq!(
            engine.get_reflex(&guard.id).unwrap().unwrap().mode,
            ReflexMode::Observe
        );
        let verdict = engine.reflex_guard(&scope, "shell", "ls").unwrap();
        assert!(verdict.blocked.is_some(), "{verdict:?}");
        assert!(
            verdict.notes.iter().any(|n| n.contains("观察期满")),
            "{verdict:?}"
        );
    }

    #[test]
    fn a_misfire_keeps_a_watching_guard_from_enforcing() {
        let (engine, scope) = setup();
        let guard = engine
            .create_reflex(SaveReflexRequest {
                tool: Some("shell".into()),
                mode: None,
                ..request("别跑", ReflexKind::Guard)
            })
            .unwrap();
        for _ in 0..PROMOTE_AFTER {
            engine.reflex_guard(&scope, "shell", "ls").unwrap();
        }
        // 第 3 次观察之后才标误拦，也来得及挡住转正；标误拦要先过一次 reflex 工具的前置检查。
        let call = engine.reflex_guard(&scope, REFLEX_TOOL, "misfire").unwrap();
        assert!(call.notes.is_empty(), "{call:?}");
        engine
            .reflex_misfire(Some("Butler"), &scope, &guard.id)
            .unwrap();
        let next = engine.reflex_guard(&scope, "shell", "ls").unwrap();
        assert!(next.blocked.is_none(), "{next:?}");
        assert_eq!(
            engine.get_reflex(&guard.id).unwrap().unwrap().mode,
            ReflexMode::Observe
        );
        let sensor = sensor(&engine, "听", ReflexEvent::UserMessage, "x");
        assert!(matches!(
            engine.reflex_misfire(None, &scope, &sensor.id),
            Err(EngineError::Invalid(_))
        ));
    }

    #[test]
    fn a_user_override_keeps_a_watching_guard_from_enforcing() {
        let (engine, scope) = setup();
        let guard = engine
            .create_reflex(SaveReflexRequest {
                tool: Some("shell".into()),
                mode: None,
                ..request("别跑", ReflexKind::Guard)
            })
            .unwrap();
        for _ in 0..PROMOTE_AFTER {
            engine.reflex_guard(&scope, "shell", "ls").unwrap();
        }
        engine.reflex_override(&guard.id).unwrap();
        let next = engine.reflex_guard(&scope, "shell", "ls").unwrap();
        assert!(next.blocked.is_none(), "{next:?}");
        assert_eq!(
            engine.get_reflex(&guard.id).unwrap().unwrap().mode,
            ReflexMode::Observe
        );
    }

    #[test]
    fn deferred_notes_are_handed_out_once_per_session() {
        let (engine, scope) = setup();
        engine
            .reflex_defer(&scope, &["一".to_string(), "二".to_string()])
            .unwrap();
        let other = ReflexScope {
            session: "s2".into(),
            started_at: None,
            ..scope.clone()
        };
        assert!(engine.reflex_take_pending(&other).unwrap().is_empty());
        assert_eq!(
            engine.reflex_take_pending(&scope).unwrap(),
            vec!["一", "二"]
        );
        assert!(engine.reflex_take_pending(&scope).unwrap().is_empty());
    }

    #[test]
    fn malformed_rules_are_rejected() {
        let (engine, _) = setup();
        let bad = |req: SaveReflexRequest| {
            matches!(engine.create_reflex(req), Err(EngineError::Invalid(_)))
        };
        assert!(bad(request(" ", ReflexKind::Sensor)));
        assert!(bad(request("没时刻", ReflexKind::Sensor)));
        assert!(bad(SaveReflexRequest {
            judge: None,
            event: Some(ReflexEvent::UserMessage),
            pattern: Some("(".into()),
            ..request("坏正则", ReflexKind::Sensor)
        }));
        assert!(bad(SaveReflexRequest {
            judge: None,
            event: Some(ReflexEvent::UserMessage),
            pattern: Some("x".into()),
            tool: Some("shell".into()),
            ..request("消息不分工具", ReflexKind::Sensor)
        }));
        assert!(bad(request("空组合", ReflexKind::Logic)));
        assert!(bad(request("没工具", ReflexKind::Guard)));
        assert!(bad(SaveReflexRequest {
            judge: None,
            inputs: Some(vec![ReflexId::new()]),
            ..request("输入不存在", ReflexKind::Logic)
        }));

        let a = sensor(&engine, "A", ReflexEvent::UserMessage, "a");
        let guard = engine
            .create_reflex(SaveReflexRequest {
                judge: None,
                tool: Some("shell".into()),
                inputs: Some(vec![a.id.clone()]),
                ..request("拦", ReflexKind::Guard)
            })
            .unwrap();
        assert!(bad(SaveReflexRequest {
            judge: None,
            inputs: Some(vec![guard.id.clone()]),
            ..request("拿拦截当输入", ReflexKind::Logic)
        }));

        let x = logic(&engine, "X", ReflexOp::Or, &[&a]);
        let y = logic(&engine, "Y", ReflexOp::Or, &[&x]);
        let mut req = request("X", ReflexKind::Logic);
        req.inputs = Some(vec![y.id.clone()]);
        assert!(matches!(
            engine.update_reflex(&x.id, req),
            Err(EngineError::Invalid(_))
        ));
        let mut req = request("Y", ReflexKind::Guard);
        req.tool = Some("shell".into());
        req.inputs = Some(vec![x.id.clone()]);
        // Y 没被谁引用，可以改成拦截；X 被 Y 引用，不行。
        assert!(engine.update_reflex(&y.id, req).is_ok());
        let mut req = request("A", ReflexKind::Guard);
        req.tool = Some("shell".into());
        assert!(matches!(
            engine.update_reflex(&a.id, req),
            Err(EngineError::Invalid(_))
        ));
    }

    #[test]
    fn deleting_a_chain_input_restarts_the_chain() {
        let (engine, scope) = setup();
        let a = sensor(&engine, "A", ReflexEvent::UserMessage, "alpha");
        let b = sensor(&engine, "B", ReflexEvent::UserMessage, "beta");
        let c = sensor(&engine, "C", ReflexEvent::UserMessage, "gamma");
        logic(&engine, "ABC", ReflexOp::Chain, &[&a, &b, &c]);
        user(&engine, &scope, "alpha");
        engine.delete_reflex(&a.id).unwrap();
        // 剩下的是「先 B 后 C」，B 还没亮过，C 亮了也不算。
        assert!(!user(&engine, &scope, "gamma")
            .iter()
            .any(|n| n.contains("ABC")));
    }

    #[test]
    fn deleting_a_rule_drops_references_to_it() {
        let (engine, _) = setup();
        let a = sensor(&engine, "A", ReflexEvent::UserMessage, "a");
        let b = sensor(&engine, "B", ReflexEvent::UserMessage, "b");
        let both = logic(&engine, "AB", ReflexOp::And, &[&a, &b]);
        assert!(engine.delete_reflex(&a.id).unwrap());
        assert!(!engine.delete_reflex(&a.id).unwrap());
        assert_eq!(
            engine.get_reflex(&both.id).unwrap().unwrap().inputs,
            vec![b.id]
        );
    }

    fn guard_request(needs: &Reflex) -> SaveReflexRequest {
        SaveReflexRequest {
            judge: None,
            tool: Some("shell".into()),
            pattern: Some("git push".into()),
            inputs: Some(vec![needs.id.clone()]),
            message: Some("先跑测试".into()),
            ..request("推送前", ReflexKind::Guard)
        }
    }

    #[test]
    fn a_trial_replays_history_without_touching_the_store() {
        let (engine, scope) = setup();
        let tested = sensor(&engine, "测过", ReflexEvent::ToolResult, "test result: ok");
        let push = |input: &str, output: Option<&str>| ReflexReplay::ToolCall {
            tool: "shell".into(),
            input: input.into(),
            output: output.map(Into::into),
        };
        let history = vec![
            ReflexReplay::User("推上去".into()),
            push("git push origin main", Some("test result: ok")),
            push("cargo test", None),
            push("ls", Some("test result: ok. 3 passed")),
            push("git push origin main", Some("done")),
            ReflexReplay::TurnEnd,
        ];
        let (rule, report) = engine
            .trial_reflex(&scope, None, guard_request(&tested), &history)
            .unwrap();

        assert_eq!(
            report.events, 6,
            "被拦下的那次和没执行完的那次，结果都听不到"
        );
        assert_eq!(
            report.blocked,
            vec!["shell git push origin main".to_string()]
        );
        assert_eq!(report.passed, 1);
        assert!(!report.out_of_scope);
        assert!(engine.get_reflex(&rule.id).unwrap().is_none());
        assert!(engine.store.read(store::hit_counts).unwrap().is_empty());
        assert!(user(&engine, &scope, "test result: ok").is_empty());
    }

    #[test]
    fn a_trial_ends_turns_and_can_stand_in_for_an_existing_rule() {
        let (engine, scope) = setup();
        let old = sensor(&engine, "上线", ReflexEvent::UserMessage, "never-matches");
        let history = vec![
            ReflexReplay::User("deploy".into()),
            ReflexReplay::User("deploy again".into()),
            ReflexReplay::TurnEnd,
            ReflexReplay::User("deploy".into()),
        ];
        let (_, report) = engine
            .trial_reflex(
                &scope,
                Some(&old.id),
                SaveReflexRequest {
                    judge: None,
                    event: Some(ReflexEvent::UserMessage),
                    pattern: Some("deploy".into()),
                    lifespan: Some(ReflexLifespan::Turn),
                    message: Some("先跑测试".into()),
                    ..request("上线", ReflexKind::Sensor)
                },
                &history,
            )
            .unwrap();
        assert_eq!(
            report.fired,
            vec!["deploy".to_string(), "deploy".to_string()]
        );
        assert_eq!(
            engine
                .get_reflex(&old.id)
                .unwrap()
                .unwrap()
                .pattern
                .as_deref(),
            Some("never-matches")
        );
    }

    #[test]
    fn a_trial_says_when_the_rule_cannot_apply_here() {
        let (engine, scope) = setup();
        let other = engine
            .create_bot("Other", sa_protocol::ModelTier::Mid, "")
            .unwrap();
        let (_, report) = engine
            .trial_reflex(
                &scope,
                None,
                SaveReflexRequest {
                    judge: None,
                    bot_id: Some(other.id),
                    event: Some(ReflexEvent::UserMessage),
                    pattern: Some("x".into()),
                    ..request("别人的", ReflexKind::Sensor)
                },
                &[ReflexReplay::User("x".into())],
            )
            .unwrap();
        assert!(report.out_of_scope);
        assert!(report.fired.is_empty());
    }

    #[test]
    fn a_trial_rejects_what_saving_would_reject() {
        let (engine, scope) = setup();
        let error = engine
            .trial_reflex(&scope, None, request("空的", ReflexKind::Guard), &[])
            .unwrap_err();
        assert!(matches!(error, EngineError::Invalid(_)));
    }
}
