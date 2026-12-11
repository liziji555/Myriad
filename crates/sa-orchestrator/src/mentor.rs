//! T2-4 拜师蒸馏的编排部分：找拜师对、每对调一次便宜模型写 `SKILL.md` 草稿、存进候选池。
//! 找对子和存草稿的规则在 `sa_engine::distill`；这里管预算、调模型和每天的上限。

use crate::room::db;
use crate::{Orchestrator, OrchestratorError, Shared};
use futures_util::StreamExt;
use sa_engine::{MentorPair, SkillDraft};
use sa_llm::{open_with_retry, Accumulator, ChatMessage, ChatRequest, LlmError, RetryPolicy};
use sa_protocol::{ModelTier, RoomId};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// 一天最多存几份蒸馏出来的技能草稿（每份调一次模型）。
pub const MAX_DISTILLS_PER_DAY: usize = 3;
const DISTILL_ACTION: &str = "experience.distill_skill";
const DISTILL_TIMEOUT: Duration = Duration::from_secs(120);
/// 同一时间只跑一次蒸馏：不然两次请求会挑中同一批对子，重复调模型，也会超过每天的份额。
static RUNNING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const MENTOR_PROMPT: &str = r#"你是技能整理员。下面是同一个房间里的两轮对话：内置 Bot 没做成，换外部 Agent 后做成了。
素材里只有外部 Agent 实际做过的工具步骤。请把它整理成以后遇到同类问题时照着做的技能说明。
要求：
- 只写可复用的工程步骤和检查清单：先读什么、跑什么检查、按什么顺序改、改完怎么验证。
- 不写项目里的具体路径、名字、密钥和数据；用「迁移脚本」「单元测试」这类泛称。
- 不写、不猜外部 Agent 的系统提示词或任何专有文案，也不要提它是哪个产品。
- 正文用 Markdown，不超过 1500 字。
只回一个 JSON 对象，不要写别的：
{"name": "技能名，不超过 20 字，不带空格和斜杠", "description": "一句话：什么时候用", "body": "Markdown 正文"}"#;

/// 一次蒸馏的结果。
#[derive(Debug, Clone, Default, Serialize)]
pub struct DistillReport {
    /// 找到的还没蒸馏过的拜师对。
    pub pairs: usize,
    /// 这次存进候选池的草稿。
    pub staged: Vec<StagedDraft>,
    /// 没往下做的原因（预算用完、今天的份额满了、没开学习等）。
    pub skipped: Option<String>,
    /// 某一对没做成的原因。
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StagedDraft {
    pub name: String,
    pub path: String,
    pub experience_id: sa_protocol::ExperienceId,
    pub source_trace: String,
}

impl Orchestrator {
    /// `POST /api/evolve/distill`：把最近 24 小时的拜师对蒸馏成技能草稿，放进 `plugins-staging/`。
    /// 草稿只是候选，不会被任何 Bot 加载。
    pub async fn distill_from_harness(&self) -> Result<DistillReport, OrchestratorError> {
        let shared = &self.shared;
        let mut report = DistillReport::default();
        let Ok(_running) = RUNNING.try_lock() else {
            report.skipped = Some("上一次蒸馏还没跑完".into());
            return Ok(report);
        };
        if !shared.learning.load(std::sync::atomic::Ordering::Relaxed) {
            report.skipped = Some("现在不学习（回放中）".into());
            return Ok(report);
        }
        let engine = shared.engine.clone();
        let settings = db(move || engine.evolve_settings()).await?;
        if settings.mode == sa_engine::EvolutionMode::Off {
            report.skipped = Some("进化档位已设为「关」，跳过拜师蒸馏".into());
            return Ok(report);
        }
        if settings.daily_budget_usd <= 0.0 {
            report.skipped = Some("每日进化预算上限为 $0.00，跳过拜师蒸馏".into());
            return Ok(report);
        }
        let engine = shared.engine.clone();
        let pairs = db(move || engine.mentor_pairs(sa_engine::now_ms())).await?;
        report.pairs = pairs.len();
        if pairs.is_empty() {
            return Ok(report);
        }
        let mut left = MAX_DISTILLS_PER_DAY.saturating_sub(distilled_today(shared).await?);
        for pair in pairs {
            if left == 0 {
                report.skipped = Some(format!(
                    "今天已经蒸馏了 {MAX_DISTILLS_PER_DAY} 份，明天再继续"
                ));
                break;
            }
            if crate::budget::daily_exhausted(shared).await {
                report.skipped = Some("今天的花费到了每日上限".into());
                break;
            }
            let source = pair.mentor.source_trace();
            match distill_pair(shared, pair).await {
                Ok(staged) => {
                    left -= 1;
                    report.staged.push(staged);
                }
                Err(error) => report.errors.push(format!("{source}：{error}")),
            }
        }
        Ok(report)
    }
}

/// 草稿放在数据目录下的 `plugins-staging/`，和 `plugins/` 并排。
fn staging_dir(shared: &Shared) -> PathBuf {
    let settings = &shared.settings;
    settings
        .sessions_dir
        .parent()
        .map(|d| d.join("plugins-staging"))
        .unwrap_or_else(|| settings.work_dir.join("plugins-staging"))
}

async fn distilled_today(shared: &Shared) -> Result<usize, OrchestratorError> {
    let engine = shared.engine.clone();
    let since = crate::budget::day_start(sa_engine::now_ms());
    let filter = sa_engine::AuditFilter {
        action: Some(DISTILL_ACTION.into()),
        ..Default::default()
    };
    let page = db(move || engine.list_audit(&filter, (MAX_DISTILLS_PER_DAY + 1) as u32)).await?;
    Ok(page.entries.iter().filter(|e| e.at >= since).count())
}

async fn distill_pair(shared: &Arc<Shared>, pair: MentorPair) -> Result<StagedDraft, String> {
    let material = sa_engine::mentor_material(&pair);
    let room = RoomId::from(pair.mentor.room.clone());
    let reply = tokio::time::timeout(DISTILL_TIMEOUT, ask(shared, &room, &material))
        .await
        .map_err(|_| "模型超时".to_string())?
        .map_err(|e| format!("模型没调成：{e}"))?;
    let draft: SkillDraft =
        sa_engine::parse_skill_draft(&reply).ok_or_else(|| "模型回的不是技能草稿".to_string())?;
    let staging = staging_dir(shared);
    let engine = shared.engine.clone();
    let source_trace = pair.mentor.source_trace();
    let staged = db(move || engine.stage_mentor_skill(&staging, &pair, &draft))
        .await
        .map_err(|e| e.to_string())?;
    Ok(StagedDraft {
        name: staged.name,
        path: staged.path.display().to_string(),
        experience_id: staged.experience.id,
        source_trace,
    })
}

async fn ask(shared: &Arc<Shared>, room: &RoomId, material: &str) -> Result<String, LlmError> {
    let model = shared
        .models
        .resolve(ModelTier::Cheap)
        .map_err(LlmError::Auth)?;
    let request = ChatRequest {
        model: model.model.clone(),
        messages: vec![
            ChatMessage::system(MENTOR_PROMPT.to_string()),
            ChatMessage::user(material.to_string()),
        ],
        tools: vec![],
        max_tokens: Some(2_000),
        thinking: Some(false),
        session_id: Some(format!("mentor_{room}")),
    };
    let provider = crate::budget::guard(shared, model.provider.clone(), None);
    let cancel = shared.shutdown.clone();
    let mut stream =
        open_with_retry(provider.as_ref(), &request, &cancel, RetryPolicy::default()).await?;
    let mut reply = Accumulator::default();
    let failure = loop {
        match stream.next().await {
            Some(Ok(event)) => reply.push(&event),
            Some(Err(error)) => break Some(error),
            None => break None,
        }
    };
    if let Some(usage) = reply.usage {
        crate::budget::record(shared, room, None, None, &model.model, usage).await;
    }
    match failure {
        Some(error) => Err(error),
        None => Ok(reply.text),
    }
}
