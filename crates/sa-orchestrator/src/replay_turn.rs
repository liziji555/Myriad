//! 回放用的单轮执行：不开任务、不进房间、不走任务状态机，在给定目录里让一个内置 Bot 把指令做完一遍。
//!
//! 不挂反射规则和插件钩子，不提炼经验，也拿不到房间、派活、渠道这些工具，所以回放不会教坏 Bot，也不会往外发消息。

use crate::Orchestrator;
use async_trait::async_trait;
use sa_kernel::{
    run_turn, ApprovalRequest, Inbox, Observer, StepEnd, Transcript, TurnConfig, TurnEnd, UserInput,
};
use sa_llm::{RetryPolicy, Usage};
use sa_protocol::{Bot, Harness, RoomId};
use sa_tools::{ToolCtx, ToolRegistry};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

const REPLAY_RULES: &str = "\n\n这是一次无人值守的回放：没有人会回答你的问题，也没有人会批准方案。\
直接在工作目录里把下面这件事做完并自己验证，做完用几句话说清做了什么、结果怎样。";

/// 一次回放要做的事。
pub struct IsolatedTurn {
    /// 在哪个目录里做。Bot 的文件工具和命令都限在这里。
    pub workdir: PathBuf,
    pub prompt: String,
    /// 谁来做。只支持内置 Bot。
    pub bot: Bot,
    /// 要人批准的命令是不是一律批准；`false` 时一律拒绝。
    pub auto_approve: bool,
    /// 最多做多久，到了就停下。
    pub timeout: Duration,
    /// 会话记录（执行轨迹）写到哪个文件。
    pub transcript: PathBuf,
    /// 用量记在哪个房间名下，算进每日花费。`None` 时不记。
    pub room_id: Option<RoomId>,
}

/// 回放的结果。
#[derive(Debug)]
pub struct IsolatedOutcome {
    pub end: TurnEnd,
    /// 是不是因为到了时限才停下的。
    pub timed_out: bool,
    /// 调了几次模型。
    pub steps: usize,
    pub duration: Duration,
    pub usage: Usage,
    /// 按价格表估算的花费（百万分之一元）。命中录制的调用不花钱。
    pub cost_micros: i64,
    pub cassette_hits: u64,
    pub cassette_misses: u64,
    pub transcript: PathBuf,
}

impl Orchestrator {
    /// 在 `turn.workdir` 里让 `turn.bot` 把 `turn.prompt` 做完一轮。失败时返回给人看的原因。
    pub async fn run_isolated_turn(&self, turn: IsolatedTurn) -> Result<IsolatedOutcome, String> {
        let shared = &self.shared;
        let bot = &turn.bot;
        if bot.harness != Harness::Builtin {
            return Err(format!(
                "{} 由外部 harness 干活，回放现在只支持内置 Bot",
                bot.name
            ));
        }
        let model = shared.models.resolve(bot.tier)?;
        // 独立目录在数据目录里面：它自己能进，数据目录别的地方（令牌、数据库）照样进不去。
        let fence = shared
            .settings
            .fence
            .within(&turn.workdir)
            .map_err(|e| format!("工作目录 {} 打不开：{e}", turn.workdir.display()))?;
        if let Some(parent) = turn.transcript.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("轨迹目录建不了：{e}"))?;
        }
        let _ = std::fs::remove_file(&turn.transcript);
        let mut transcript =
            Transcript::open(&turn.transcript).map_err(|e| format!("轨迹打不开：{e}"))?;
        let config = TurnConfig {
            model: model.model.clone(),
            system_prompt: crate::render_prompt(
                &fence.root_display(),
                &shared.settings,
                bot,
                &[],
                "",
            ) + REPLAY_RULES,
            max_steps: shared.settings.max_steps,
            max_tokens: None,
            thinking: model.thinking,
            session_id: None,
            context_window: Some(model.context_window.unwrap_or_else(|| {
                model.provider.capabilities(&model.model).context_window as usize
            })),
            spill_dir: None,
            retry: RetryPolicy::default(),
            max_truncated_recoveries: shared.max_truncated_recoveries.load(Ordering::Relaxed),
            hooks: None,
        };
        let cancel = shared.shutdown.child_token();
        let mut ctx = ToolCtx::new(fence);
        ctx.cancel = cancel.clone();
        ctx.allow_private_network = shared.settings.allow_private_network;
        let tools = ToolRegistry::standard();
        let provider = crate::budget::guard(shared, model.provider.clone(), None);
        let cassettes = shared.cassettes.lock().unwrap().clone();
        let stats = || {
            cassettes
                .as_ref()
                .and_then(|c| sa_llm::Cassettes::stats(c.dir()).ok())
                .unwrap_or_default()
        };
        let before = stats();
        let observer = Tally {
            orchestrator: self,
            turn: &turn,
            cost: AtomicI64::new(0),
        };
        let mut inbox = Once(Some(turn.prompt.clone()));
        let timer = {
            let cancel = cancel.clone();
            let limit = turn.timeout;
            tokio::spawn(async move {
                tokio::time::sleep(limit).await;
                cancel.cancel();
            })
        };
        let started = Instant::now();
        let outcome = run_turn(
            &mut transcript,
            provider.as_ref(),
            &tools,
            &ctx,
            &config,
            &mut inbox,
            &observer,
            &cancel,
        )
        .await;
        let duration = started.elapsed();
        timer.abort();
        let after = stats();
        Ok(IsolatedOutcome {
            timed_out: cancel.is_cancelled() && !shared.shutdown.is_cancelled(),
            end: outcome.end,
            steps: outcome.steps,
            duration,
            usage: outcome.usage,
            cost_micros: observer.cost.load(Ordering::Relaxed),
            cassette_hits: after.hits.saturating_sub(before.hits),
            cassette_misses: after.misses.saturating_sub(before.misses),
            transcript: turn.transcript.clone(),
        })
    }
}

/// 只有一条输入。
struct Once(Option<String>);

#[async_trait]
impl Inbox for Once {
    async fn drain(&mut self) -> Vec<UserInput> {
        self.0
            .take()
            .map(|content| UserInput {
                content,
                message_id: None,
                message_seq: None,
            })
            .into_iter()
            .collect()
    }
}

/// 过程不往房间里写，只算花费；要批准的一律按 `auto_approve` 办。
struct Tally<'a> {
    orchestrator: &'a Orchestrator,
    turn: &'a IsolatedTurn,
    cost: AtomicI64,
}

#[async_trait]
impl Observer for Tally<'_> {
    async fn text_delta(&self, _text: &str) {}
    async fn tool_started(&self, _call_id: &str, _tool: &str, _title: &str, _arguments: &str) {}
    async fn tool_finished(&self, _call_id: &str, _end: StepEnd, _output: &str) {}

    async fn usage(&self, model: &str, usage: Usage) {
        let shared = &self.orchestrator.shared;
        self.cost.fetch_add(
            shared.settings.budget.cost_micros(model, usage),
            Ordering::Relaxed,
        );
        if let Some(room_id) = &self.turn.room_id {
            crate::budget::record(shared, room_id, Some(&self.turn.bot.id), None, model, usage)
                .await;
        }
    }

    async fn request_approval(&self, _request: ApprovalRequest<'_>) -> bool {
        self.turn.auto_approve
    }
}
