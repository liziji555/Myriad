//! 编排层：房间里来了消息，找到该接话的 Bot，跑一轮对话，把过程和结果写回房间。
//!
//! 每个有活动的房间一个后台任务。房间里每个 Bot 一条道：几个 Bot 可以同时说话（有上限，多的排队），
//! 每个 Bot 同时只说一轮；不同房间互不等待。
//!
//! 谁来接话：人 `@` 了谁就是谁；没有点名时，房间里只有一个 Bot 就是它，
//! 有几个就让便宜的模型按分工挑一个（见 [`router`]）。Bot 之间用 `ask_bot` 互相点名，
//! 次数和转手的上限见 [`episode`]。

mod agent;
#[cfg(feature = "team-orchestration")]
mod ask;
mod budget;
pub(crate) mod claude_stream;
pub(crate) mod codex_app_server;
#[cfg(feature = "team-orchestration")]
mod deliver;
mod desks;
#[cfg(feature = "team-orchestration")]
mod distill;
mod episode;
#[cfg(feature = "evolution")]
mod evolve;
pub mod evolved;
mod extensions;
mod github;
#[cfg(feature = "team-orchestration")]
mod handoff;
pub mod harness;
#[cfg(feature = "team-orchestration")]
mod manage_bots;
#[cfg(feature = "team-orchestration")]
pub mod master;
mod mentor;
pub mod observer;
mod plan;
mod project_docs;
mod reflex;
mod reflex_judge;
#[cfg(feature = "evolution")]
mod replay_turn;
mod room;
mod router;
mod routines;
mod sandbox;
#[cfg(feature = "team-orchestration")]
pub mod scheduler;
mod serial;
pub mod share_desk;
pub mod shares;
#[cfg(feature = "adapters")]
mod telegram;
mod watchdog;
#[cfg(feature = "team-orchestration")]
mod work;
pub mod workdir;

pub use budget::{Budget, Price};
pub use episode::{MAX_BOT_TURNS, MAX_HOP, MAX_PAIR_ASKS};
pub use github::{GitHub, DEFAULT_API_BASE};
pub use mentor::{DistillReport, StagedDraft, MAX_DISTILLS_PER_DAY};
#[cfg(feature = "evolution")]
pub use replay_turn::{IsolatedOutcome, IsolatedTurn};
pub use routines::Routines;
#[cfg(feature = "adapters")]
pub use sa_adapters::telegram::Telegram;
#[cfg(feature = "evolution")]
pub use sa_kernel::TurnEnd;
#[cfg(feature = "adapters")]
pub use telegram::TelegramOptions;
pub use watchdog::Watchdog;
#[cfg(feature = "team-orchestration")]
pub use work::MAX_PARALLEL_RUNS;
#[cfg(not(feature = "team-orchestration"))]
pub const MAX_PARALLEL_RUNS: usize = 3;

use episode::Episode;
use sa_engine::{Engine, EngineError, Incoming, Receipt};
use sa_llm::Provider;
use sa_protocol::{
    ApprovalDecision, ApprovalId, Bot, BotId, Message, MessageKind, ModelTier, RoomId, RoomQueue,
    Sender,
};
use sa_tools::{Fence, ToolRegistry};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{oneshot, Notify};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

const DEFAULT_PROMPT: &str = include_str!("../prompts/chat.md");
const TEAM_RULES: &str = include_str!("../prompts/team.md");
#[cfg(feature = "team-orchestration")]
const WORK_PROMPT: &str = include_str!("../prompts/work.md");

/// 一个档位实际用哪个模型。
#[derive(Clone)]
pub struct ResolvedModel {
    pub provider: Arc<dyn Provider>,
    pub model: String,
    pub thinking: Option<bool>,
    /// 这个模型的上下文窗口（token）。不填就用模型服务报的大小。
    pub context_window: Option<usize>,
}

/// 把模型档位换成能调用的模型。失败时返回给人看的原因（比如没有配置密钥）。
pub trait ModelRouter: Send + Sync {
    fn resolve(&self, tier: ModelTier) -> Result<ResolvedModel, String>;
}

/// 重启时往回看房间里最近这么多条消息，找还没交到指定 Bot 手里的事。
const RESUME_LOOKBACK: u32 = 50;

#[derive(Debug, Clone)]
pub struct Settings {
    /// 会话记录放在哪个目录。
    pub sessions_dir: PathBuf,
    /// 文件类工具能看到的范围。
    pub fence: Fence,
    /// 系统提示词模板；`None` 用内置的。支持 `{bot_name}` 和 `{workspace}`。
    pub prompt: Option<String>,
    /// 一轮里最多调用几次模型。
    pub max_steps: usize,
    /// 允许 `web_fetch` 访问本机和内网。只在测试里打开。
    pub allow_private_network: bool,
    /// 审批卡等多久没人处理就按拒绝算。
    pub approval_timeout: Duration,
    /// 任务的独立工作目录放在哪。
    pub work_dir: PathBuf,
    /// 怎么连 GitHub（开 PR 用）。`None` 表示不提供开 PR 的工具。
    pub github: Option<GitHub>,
    /// 花费的上限和价格。
    pub budget: Budget,
    /// 看门狗看什么、多严。
    pub watchdog: Watchdog,
    /// 定时任务多久看一遍、等多久。
    pub routines: Routines,
    /// 一个房间里最多几个 Bot 同时说话。多的排队。
    pub max_parallel_bots: usize,
    /// 整个服务里最多几个 harness 同时在跑。多的排队。
    pub max_parallel_harness: usize,
}

/// 一个房间里默认最多 3 个 Bot 同时说话。
pub const DEFAULT_MAX_PARALLEL_BOTS: usize = 3;

/// 默认最多 2 个 harness 同时在跑：每个都是一个单独的进程，小机器上开多了吃不消。
pub const DEFAULT_MAX_PARALLEL_HARNESS: usize = 2;

/// 审批卡默认等 10 分钟。
pub const DEFAULT_APPROVAL_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Debug, thiserror::Error)]
pub enum OrchestratorError {
    #[error(transparent)]
    Engine(#[from] EngineError),
    #[error("服务正在关闭")]
    ShuttingDown,
    /// 现在做不了（比如任务的改动带不回工作目录）。文字是给人看的原因。
    #[error("{0}")]
    Conflict(String),
    /// 服务这边出了错（读不了文件之类）。文字只进服务端日志，不给页面看：里面可能有本机路径。
    #[error("{0}")]
    Internal(String),
}

pub struct Orchestrator {
    shared: Arc<Shared>,
}

pub(crate) struct Shared {
    pub engine: Arc<Engine>,
    /// 有活动的房间，每个一个后台任务。
    rooms: Mutex<HashMap<RoomId, RoomHandle>>,
    pub models: Arc<dyn ModelRouter>,
    /// 每个 Bot 都有的内置/手动添加工具；MCP 与插件工具由 `plugins` 动态合并，每轮取最新快照。
    pub tools: std::sync::RwLock<ToolRegistry>,
    /// 串行化 MCP 热重载，防止并发重载产生重复连接或进程泄漏。
    pub mcp_reload_lock: tokio::sync::Mutex<()>,
    pub settings: Settings,
    /// 触发后所有房间停下手里的事并退出。
    pub shutdown: CancellationToken,
    /// 正在等人答复的审批。
    pub approvals: Mutex<HashMap<ApprovalId, oneshot::Sender<ApprovalDecision>>>,
    /// 正在跑的任务。
    #[cfg(feature = "team-orchestration")]
    pub works: work::Works,
    /// 极简内核下串行化 harness 工位带回改动的锁。
    #[cfg(not(feature = "team-orchestration"))]
    pub desk_accepting: tokio::sync::Mutex<()>,
    /// harness 的空位：整个服务里同时跑的 harness 不超过这么多。
    pub harness_slots: Arc<tokio::sync::Semaphore>,
    /// 每个 harness 工位一把锁：harness 在里面干活时，人不能同时带回或丢弃它的改动。
    pub desk_locks: Mutex<HashMap<(RoomId, BotId), desks::DeskLock>>,
    /// 这个进程在租约上签的名字。
    #[cfg(feature = "routines")]
    pub owner: String,
    /// 连上 Telegram 之后，机器人在那边的用户名。
    pub telegram_username: Mutex<Option<String>>,
    /// 正在做定时任务的房间。一个房间里的定时任务一个一个来。
    #[cfg(feature = "routines")]
    pub routine_rooms: Mutex<std::collections::HashSet<RoomId>>,
    /// 这个进程什么时候起来的。比它早的定时任务消息是上次没做完的，由调度器重做，房间不再答。
    pub started_at: i64,
    /// 有没有跨房间派活要收结果。没有的时候一轮结束不用去查，房间里那条道照原样马上结束。
    #[cfg(feature = "team-orchestration")]
    pub handoffs_live: std::sync::atomic::AtomicBool,
    /// 别的电脑用 `sa share` 共享过来的目录。
    pub shares: Arc<shares::Shares>,
    /// 「上下文用了多少」要用的：会话记录读过的大小，和每个会话上一轮带的系统提示词、工具说明有多大。
    pub context: desks::ContextCache,
    /// 跨会话持久记忆存储（按 Bot 与团队共享两层）。
    pub memory: Mutex<Option<Arc<sa_tools::MemoryStore>>>,
    /// 对话轮次级文件检查点存储（支持内置 Bot 改动回滚）。
    pub checkpoints: Mutex<Option<Arc<sa_tools::CheckpointStore>>>,
    /// 节点轨迹放在哪个目录（`traces/<任务>/<节点>.jsonl`）；没设时不写轨迹。
    pub traces: Mutex<Option<std::path::PathBuf>>,
    /// 产物库：超长的工具结果全文存在这里（04 第 2 节）。
    pub artifacts: Mutex<Option<Arc<sa_tools::ArtifactStore>>>,
    /// 模型响应的录制与回放；`None` 表示不录。
    pub cassettes: Mutex<Option<Arc<sa_llm::Cassettes>>>,
    /// 插件宿主（统一管理标准 v1.0 插件与兼容内置钩子 / 我的技能 / `[mcp.*]` 插件，Layer 5 → Layer 4）。
    pub plugins: Arc<sa_plugin::PluginHost>,
    /// 后台长耗时命令管理器（服务关闭时统一清理进程树）。
    pub bg_shell: Arc<sa_tools::BgShellManager>,
    /// 持久 ACP 会话池（保持同工位 ACP 进程常驻，服务关闭或工位重置时自动回收）。
    pub acp_pool: harness::AcpPool,
    /// 持久 Codex app-server 会话池（保持同工位 Codex 进程与线程常驻，支持运行中 `turn/steer`）。
    pub codex_pool: codex_app_server::CodexPool,
    /// 持久 Claude Code 流式会话池（保持同工位常驻 Claude Code 进程，支持运行中插话与双向审批）。
    pub claude_pool: claude_stream::ClaudePool,
    /// 单次输出超限被截断时的自动续写次数上限（生产默认 2，测试默认 0）。
    pub max_truncated_recoveries: std::sync::atomic::AtomicUsize,
    /// 节点客观失败后是否自动触发主控换做法重试 / 放弃说明卡回路（默认开启）。
    pub master_auto_retry: std::sync::atomic::AtomicBool,
    /// 任务结束后要不要从它身上学：提炼经验、给经验记成绩、验证免疫草稿。回放时关掉，免得考试本身改了被考的东西。
    pub learning: std::sync::atomic::AtomicBool,
}

struct RoomHandle {
    link: Arc<RoomLink>,
    task: JoinHandle<()>,
}

/// 房间的后台任务和外面（发消息、停止、`ask_bot`）共用的状态。
/// 说话的、排队的、是不是在挑人。
pub(crate) type Announced = (Vec<BotId>, Vec<BotId>, bool, i64);

pub(crate) struct RoomLink {
    /// 正在说话的 Bot 和各自的取消开关，按开始的先后排。几个 Bot 可以同时说，每个 Bot 同时只说一轮。
    pub lanes: Mutex<Vec<(BotId, CancellationToken)>>,
    /// 已经开始写回复的那几个 Bot（有道但还没开口的不算），按开口的先后排。
    pub speaking: Mutex<Vec<BotId>>,
    /// 最近一次告诉外面的「谁在说、谁在排、是不是在挑人」：没变就不再发。
    pub announced: Mutex<Option<Announced>>,
    /// 正在挑由谁来接话时，那次挑人的取消开关。
    pub routing: Mutex<Option<CancellationToken>>,
    /// 对话里改文件、执行命令的那一下要拿着它：同一个房间里的 Bot 一个一个来，不会同时改同一个工作目录。
    pub writing: tokio::sync::Mutex<()>,
    /// 叫醒房间的后台任务（有新的 Bot 要开始说话时）。
    pub wake: Arc<Notify>,
    /// 房间内有新消息到达时递增，供运行中的持久 harness（如 Codex `app-server`）实时感知并触发 `turn/steer`。
    pub steer_watch: tokio::sync::watch::Sender<u64>,
    episode: Mutex<Episode>,
    /// 人发的消息已经处理到哪一条（`seq`）。`-1` 表示还没从会话记录里算出来。
    pub handled: AtomicI64,
    /// 次数上限按人说的哪一条重新算过了：同一句话被几个 Bot 先后读到，只重新算一次。
    pub renewed: AtomicI64,
    /// 房间的后台任务是不是正在干活（挑人、Bot 说话、排着队）。
    pub active: std::sync::atomic::AtomicBool,
    /// 人点了停止：这个 Bot（`None` 是房间里每个 Bot）到这一条（`seq`）为止没看的都不用答了，
    /// 房间的后台任务记进会话记录，重启之后也不再答。
    pub dismissals: Mutex<Vec<(Option<BotId>, i64)>>,
}

impl RoomLink {
    fn new() -> Self {
        Self {
            lanes: Mutex::default(),
            speaking: Mutex::default(),
            announced: Mutex::new(Some((vec![], vec![], false, 0))),
            routing: Mutex::default(),
            writing: tokio::sync::Mutex::new(()),
            wake: Arc::new(Notify::new()),
            steer_watch: tokio::sync::watch::channel(0).0,
            episode: Mutex::new(Episode::default()),
            handled: AtomicI64::new(-1),
            renewed: AtomicI64::new(0),
            active: std::sync::atomic::AtomicBool::new(false),
            dismissals: Mutex::default(),
        }
    }

    /// 记下「到现在为止的都不用答了」，叫醒房间的后台任务把它记进会话记录。
    fn dismiss(&self, bot_id: Option<&BotId>) {
        let upto = self.handled.load(Ordering::SeqCst);
        if upto > 0 {
            let mut dismissals = self.dismissals.lock().unwrap();
            dismissals.push((bot_id.cloned(), upto));
            self.wake.notify_one();
        }
    }

    pub fn episode(&self) -> std::sync::MutexGuard<'_, Episode> {
        self.episode.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 正在说话的 Bot，按开始的先后排。
    pub fn running(&self) -> Vec<BotId> {
        let lanes = self.lanes.lock().unwrap();
        lanes.iter().map(|(bot_id, _)| bot_id.clone()).collect()
    }

    /// 有没有 Bot 在说话、或者正在挑人。
    #[cfg_attr(not(feature = "team-orchestration"), allow(dead_code))]
    pub fn busy(&self) -> bool {
        !self.lanes.lock().unwrap().is_empty() || self.routing.lock().unwrap().is_some()
    }
}

impl Orchestrator {
    pub fn new(engine: Arc<Engine>, models: Arc<dyn ModelRouter>, settings: Settings) -> Self {
        let harness_slots = settings.max_parallel_harness.max(1);
        // 上次留下还没结果的派活：不管是从哪个入口启动的（serve、chat），这一次都要接着收。查不到时按有算。
        #[cfg(feature = "team-orchestration")]
        let handoffs_live = engine
            .list_handoffs(&sa_engine::HandoffFilter {
                room_id: None,
                active_only: true,
                limit: Some(1),
            })
            .map_or(true, |open| !open.is_empty());
        let plugins_dir = settings
            .sessions_dir
            .parent()
            .map(|d| d.join("plugins"))
            .unwrap_or_else(|| settings.work_dir.join("plugins"));
        let plugins = Arc::new(sa_plugin::PluginHost::new(
            plugins_dir,
            sa_plugin::HostConfig::default(),
        ));
        Self {
            shared: Arc::new(Shared {
                rooms: Mutex::new(HashMap::new()),
                engine,
                models,
                tools: std::sync::RwLock::new(ToolRegistry::standard()),
                mcp_reload_lock: tokio::sync::Mutex::new(()),
                settings,
                shutdown: CancellationToken::new(),
                approvals: Mutex::new(HashMap::new()),
                #[cfg(feature = "team-orchestration")]
                works: work::Works::default(),
                #[cfg(not(feature = "team-orchestration"))]
                desk_accepting: tokio::sync::Mutex::new(()),
                harness_slots: Arc::new(tokio::sync::Semaphore::new(harness_slots)),
                desk_locks: Mutex::default(),
                #[cfg(feature = "routines")]
                owner: format!("sa-{}", sa_protocol::RoutineId::new()),
                telegram_username: Mutex::default(),
                #[cfg(feature = "routines")]
                routine_rooms: Mutex::default(),
                started_at: sa_engine::now_ms(),
                #[cfg(feature = "team-orchestration")]
                handoffs_live: std::sync::atomic::AtomicBool::new(handoffs_live),
                shares: Arc::default(),
                context: desks::ContextCache::default(),
                memory: Mutex::default(),
                checkpoints: Mutex::default(),
                traces: Mutex::default(),
                artifacts: Mutex::default(),
                cassettes: Mutex::default(),
                plugins,
                bg_shell: sa_tools::BgShellManager::new(),
                acp_pool: harness::AcpPool::default(),
                codex_pool: codex_app_server::CodexPool::default(),
                claude_pool: claude_stream::ClaudePool::default(),
                max_truncated_recoveries: std::sync::atomic::AtomicUsize::new(0),
                master_auto_retry: std::sync::atomic::AtomicBool::new(true),
                learning: std::sync::atomic::AtomicBool::new(true),
            }),
        }
    }

    /// 返回编排层持有的插件宿主句柄（用于加载 `plugins.lock`、安装/启停插件与查询状态）。
    pub fn plugin_host(&self) -> &Arc<sa_plugin::PluginHost> {
        &self.shared.plugins
    }

    /// 人提交候选：技能和插件先写进 staging 检查，插件跑完整协议自检。
    pub async fn submit_candidate(
        &self,
        new: sa_engine::NewCandidate,
    ) -> Result<sa_engine::Candidate, EngineError> {
        let root = evolved::data_root(&self.shared);
        evolved::submit_candidate(&self.shared.engine, &self.shared.plugins, &root, new, true).await
    }

    /// 切到一个版本（回滚也用它），版本里的技能和插件跟着热装、热卸。
    pub async fn activate_version(
        &self,
        id: &str,
    ) -> Result<sa_protocol::ConfigVersion, EngineError> {
        let root = evolved::data_root(&self.shared);
        evolved::activate_version(&self.shared.engine, &self.shared.plugins, &root, id).await
    }

    /// 插件宿主跟上 `HEAD` 里的技能和插件（启动时调用）。
    pub async fn sync_evolved(&self) -> Result<(), EngineError> {
        let root = evolved::data_root(&self.shared);
        evolved::sync(&self.shared.engine, &self.shared.plugins, &root).await
    }

    /// 开关「节点客观失败后的主控自动重试 / 说明卡回路」（默认开启；单轮手动续跑测试可按需关闭）。
    pub fn set_master_auto_retry(&self, enabled: bool) {
        self.shared
            .master_auto_retry
            .store(enabled, Ordering::Relaxed);
    }

    /// 人在房间里发一条消息。消息落库后立刻返回，回复在后台进行。
    pub async fn post_message(
        &self,
        room_id: &RoomId,
        content: String,
    ) -> Result<Message, OrchestratorError> {
        if self.shared.shutdown.is_cancelled() {
            return Err(OrchestratorError::ShuttingDown);
        }
        let engine = self.shared.engine.clone();
        let room = room_id.clone();
        let message = room::db(move || {
            let room = engine.get_room(&room)?;
            if room.host_bot_id.is_none() {
                return Err(EngineError::Invalid(
                    "这个房间里还没有 Bot，发了也没人回应".into(),
                ));
            }
            engine.post_user_message(&room.id, &content)
        })
        .await?;
        self.arrived(&message);
        suggest_experience(&self.shared, message.clone());
        Ok(message)
    }

    /// 人在 Bot 忙的时候说的一句话先排进待发队列：房间里没有 Bot 在说、也没有 Bot 排着要说的时候，
    /// 排在最前面的一句才发出去。房间本来就闲着就马上发。点停止不会清掉队列。
    pub async fn queue_message(
        &self,
        room_id: &RoomId,
        content: String,
    ) -> Result<RoomQueue, OrchestratorError> {
        if self.shared.shutdown.is_cancelled() {
            return Err(OrchestratorError::ShuttingDown);
        }
        let engine = self.shared.engine.clone();
        let room = room_id.clone();
        let queue = room::db(move || {
            let room = engine.get_room(&room)?;
            if room.host_bot_id.is_none() {
                return Err(EngineError::Invalid(
                    "这个房间里还没有 Bot，发了也没人回应".into(),
                ));
            }
            engine.queue_input(&room.id, &content)
        })
        .await?;
        self.wake(room_id);
        Ok(queue)
    }

    /// 外面送来一件事（GitHub 事件、Telegram 里的一句话）。收下的成了房间里的消息，回应在后台进行。
    pub async fn receive(&self, incoming: Incoming) -> Result<Receipt, OrchestratorError> {
        if self.shared.shutdown.is_cancelled() {
            return Err(OrchestratorError::ShuttingDown);
        }
        let engine = self.shared.engine.clone();
        let receipt = room::db(move || engine.receive(incoming)).await?;
        if let Receipt::Stored(message) = &receipt {
            self.arrived(message);
        }
        Ok(receipt)
    }

    /// 机器人在 Telegram 上的用户名。还没连上时是 `None`。
    /// 别的电脑用 `sa share` 共享过来的目录。
    pub fn shares(&self) -> Arc<shares::Shares> {
        self.shared.shares.clone()
    }

    pub fn telegram_username(&self) -> Option<String> {
        self.shared.telegram_username.lock().unwrap().clone()
    }

    /// 启动时调用：上次退出时还没有 Bot 接的话（人说的、外面来的事），现在接着回应。
    /// 返回叫醒了几个房间。
    ///
    /// 只看每个房间的最后一条消息：它是人说的或者外面来的事，就叫醒房间，由房间自己从会话记录里
    /// 算出哪些话还没有 Bot 看过。已经有 Bot 看到、回到一半中断的不重来：那一轮可能已经动过手了，
    /// 重做一遍不安全，中断的回复留在时间线上由人决定。到点没做成的定时任务也不补做。
    pub fn resume_rooms(&self) -> Result<usize, EngineError> {
        let mut woken = 0;
        if let Err(error) = self.resume_handoffs() {
            tracing::warn!("上次没做完的派活没收好：{error}");
        }
        let queued = self.shared.engine.queued_rooms()?;
        for room in self.shared.engine.list_rooms()? {
            if room.host_bot_id.is_none() {
                continue;
            }
            let page = self
                .shared
                .engine
                .list_messages(&room.id, None, RESUME_LOOKBACK)?;
            let waiting = page.messages.last().is_some_and(|last| {
                last.sender == Sender::User
                    && matches!(
                        last.kind,
                        MessageKind::Chat | MessageKind::Event | MessageKind::Handoff
                    )
            });
            // 最近有交给某个 Bot 的外面来的事、人点了名的话：后面有别的 Bot 说过话也可能还没轮到它，
            // 叫醒房间按各个 Bot 自己看到了哪里查一遍（见 room::owe_unread）。
            // 没做完的定时任务不在这里补：调度器会在租约过期后重做这一次。
            let targeted = page.messages.iter().any(|message| {
                message.sender == Sender::User
                    && matches!(
                        message.kind,
                        MessageKind::Event | MessageKind::Chat | MessageKind::Handoff
                    )
                    && !message.mentions.is_empty()
            });
            // 上次关掉时还排着的话：房间闲下来接着一句一句发。
            let waiting = waiting || targeted || queued.contains(&room.id);
            if waiting {
                self.wake(&room.id);
                woken += 1;
            }
        }
        Ok(woken)
    }

    /// 房间里来了一条要有人回应的消息：叫醒房间。不打断正在说话的 Bot：
    /// 点名找别的 Bot 的，被点到的会同时开始；没点名的，正在说的 Bot 在下一步会看到。
    fn arrived(&self, message: &Message) {
        self.wake(&message.room_id);
    }

    /// 停下房间里所有正在进行的回复，排着队的 Bot 也不再说话。返回是否真的有东西被停下。
    pub fn stop(&self, room_id: &RoomId) -> bool {
        let rooms = self.shared.rooms.lock().unwrap();
        let Some(handle) = rooms.get(room_id) else {
            return false;
        };
        let link = &handle.link;
        let queued = {
            let mut episode = link.episode();
            let queued = !episode.queued().is_empty();
            episode.clear_queue();
            queued
        };
        link.dismiss(None);
        let mut stopped = queued;
        if let Some(cancel) = link.routing.lock().unwrap().as_ref() {
            cancel.cancel();
            stopped = true;
        }
        for (_, cancel) in link.lanes.lock().unwrap().iter() {
            cancel.cancel();
            stopped = true;
        }
        stopped
    }

    /// 只停下房间里这一个 Bot：它正在说的停下，它排着的不再说。别的 Bot 照常。
    pub fn stop_bot(&self, room_id: &RoomId, bot_id: &BotId) -> bool {
        stop_bot_in(&self.shared, room_id, bot_id)
    }

    /// 人答复一张审批卡。返回 `false` 表示这张卡已经不在等了（答过了、过期了，或者那一轮已经停了）。
    pub fn decide(&self, id: &ApprovalId, decision: ApprovalDecision) -> bool {
        let waiting = self.shared.approvals.lock().unwrap().remove(id);
        match waiting {
            Some(reply) => reply.send(decision).is_ok(),
            None => false,
        }
    }

    /// 「用量」面板的内容：今天和最近几天花了多少，按模型、Bot、任务分。
    pub async fn usage_summary(&self) -> Result<sa_protocol::UsageSummary, OrchestratorError> {
        Ok(budget::summary(&self.shared).await?)
    }

    /// 今天的花费是不是到了每日上限：到了的话排队的任务不会开工。
    pub async fn daily_limit_reached(&self) -> bool {
        budget::daily_exhausted(&self.shared).await
    }

    /// 停下所有房间并等它们收尾。正在写的回复会标成「中断」。
    pub async fn shutdown(&self) {
        self.shared.shutdown.cancel();
        let handles: Vec<RoomHandle> = self
            .shared
            .rooms
            .lock()
            .unwrap()
            .drain()
            .map(|(_, handle)| handle)
            .collect();
        for handle in handles {
            let _ = handle.task.await;
        }
        #[cfg(feature = "team-orchestration")]
        work::shutdown(&self.shared).await;
        self.shared.acp_pool.evict_all();
        self.shared.codex_pool.evict_all();
        self.shared.claude_pool.evict_all();
        self.shared.bg_shell.kill_all();
        self.shared.plugins.shutdown_all().await;
    }

    fn wake(&self, room_id: &RoomId) {
        wake_room(&self.shared, room_id);
    }
}

/// 叫醒房间的后台任务（没有就起一个）。
pub(crate) fn wake_room(shared: &Arc<Shared>, room_id: &RoomId) {
    let mut rooms = shared.rooms.lock().unwrap();
    let handle = rooms.entry(room_id.clone()).or_insert_with(|| {
        let link = Arc::new(RoomLink::new());
        let task = tokio::spawn(room::run(shared.clone(), room_id.clone(), link.clone()));
        RoomHandle { link, task }
    });
    // notify_one 会存一个许可：房间正忙时也不会漏掉这次唤醒。
    handle.link.wake.notify_one();
    handle
        .link
        .steer_watch
        .send_modify(|n| *n = n.wrapping_add(1));
}

/// 只停下房间里这一个 Bot。返回是否真的有东西被停下。
pub(crate) fn stop_bot_in(shared: &Arc<Shared>, room_id: &RoomId, bot_id: &BotId) -> bool {
    let rooms = shared.rooms.lock().unwrap();
    let Some(handle) = rooms.get(room_id) else {
        return false;
    };
    let link = &handle.link;
    let queued = {
        let mut episode = link.episode();
        let queued = episode.queued().contains(bot_id);
        episode.drop_bot(bot_id);
        queued
    };
    link.dismiss(Some(bot_id));
    let speaking = {
        let lanes = link.lanes.lock().unwrap();
        let lane = lanes.iter().find(|(id, _)| id == bot_id);
        lane.inspect(|(_, cancel)| cancel.cancel()).is_some()
    };
    if queued {
        // 排队的情况变了：让房间重新报一次。
        link.wake.notify_one();
    }
    speaking || queued
}

/// 这个 Bot 在这个房间里的系统提示词。`others` 是房间里别的 Bot。
///
/// 自定义的提示词里没有写 `{persona}`、`{team}` 时，这两段接在最后：换了提示词，协作规则也不会丢。
///
/// `skills` 是这个 Bot 能用的技能那一段（没有就是空的），同样可以用 `{skills}` 指定放在哪。
/// 房间有主 Agent 时接在系统提示词后面的规矩：主 Agent 只派活，成员做完自动交回。
pub(crate) fn lead_rules(bot: &Bot, others: &[Bot], lead: Option<&BotId>) -> String {
    let Some(lead) = lead else {
        return String::new();
    };
    if &bot.id == lead {
        return include_str!("../prompts/lead.md").to_string();
    }
    match others.iter().find(|other| &other.id == lead) {
        Some(lead) => include_str!("../prompts/member.md").replace("{lead}", &lead.name),
        None => String::new(),
    }
}

pub(crate) fn render_prompt(
    workspace: &str,
    settings: &Settings,
    bot: &Bot,
    others: &[Bot],
    skills: &str,
) -> String {
    let template = settings.prompt.as_deref().unwrap_or(DEFAULT_PROMPT);
    let mut persona_parts = Vec::new();
    if bot.is_master {
        persona_parts.push(
            "你是这个团队的中枢主控 Bot（Chief）：\n\
             - 当用户需要组建专职团队时，调用 create_bot 创建独立的常驻子 Bot（默认不拉入当前 1v1 主控对话，创建后会自动出现在用户左侧栏）；\n\
             - 当用户需要多位 Bot 协同讨论或分工完成复杂任务时，调用 create_room 拉入相关 Bot 组建协作房间；\n\
             - 仅在已有的多人协作房间内才使用 add_to_room=true。"
                .to_string(),
        );
    }
    if !bot.role.is_empty() {
        persona_parts.push(format!("你的职责标签：{}", bot.role));
    }
    if !bot.persona.is_empty() {
        persona_parts.push(format!("你的分工和人设：\n{}", bot.persona));
    }
    let persona = persona_parts.join("\n\n");
    let team = if others.is_empty() {
        String::new()
    } else {
        let mut members = String::new();
        for other in others {
            let role: String = other
                .persona
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(100)
                .collect();
            let role = if role.is_empty() {
                "（没有写分工）"
            } else {
                &role
            };
            members.push_str(&format!("- {}：{role}\n", other.name));
        }
        TEAM_RULES.replace("{members}", members.trim_end())
    };
    let mut prompt = template
        .replace("{bot_name}", &bot.name)
        .replace("{workspace}", workspace)
        .replace("{persona}", &persona)
        .replace("{team}", &team)
        .replace("{skills}", skills);
    let skills = skills.to_string();
    for (placeholder, block) in [
        ("{persona}", persona),
        ("{team}", team),
        ("{skills}", skills),
    ] {
        if !template.contains(placeholder) && !block.is_empty() {
            prompt = format!("{}\n\n{block}", prompt.trim_end());
        }
    }
    prompt.trim_end().to_string() + "\n"
}

/// 2.0 极简内核下的任务编排/派活/看门狗占位实现：保持对外 API 与旧数据库只读兼容，
/// 写操作给出清晰的提示，启用 `--features team-orchestration` 可恢复完整内置编排。
#[cfg(not(feature = "team-orchestration"))]
impl Orchestrator {
    fn team_orchestration_disabled() -> OrchestratorError {
        OrchestratorError::Conflict(
            "当前为 2.0 极简内核，内置团队任务编排未启用；请安装协作插件或以 `--features team-orchestration` 构建。"
                .into(),
        )
    }

    pub async fn create_task(
        &self,
        _room_id: &RoomId,
        _request: sa_protocol::CreateTaskRequest,
    ) -> Result<sa_protocol::Task, OrchestratorError> {
        Err(Self::team_orchestration_disabled())
    }

    pub async fn resume_task(
        &self,
        _id: &sa_protocol::TaskId,
        _note: String,
        _owner: Option<BotId>,
    ) -> Result<sa_protocol::Task, OrchestratorError> {
        Err(Self::team_orchestration_disabled())
    }

    pub async fn reject_task(
        &self,
        _id: &sa_protocol::TaskId,
        _note: String,
    ) -> Result<sa_protocol::Task, OrchestratorError> {
        Err(Self::team_orchestration_disabled())
    }

    pub async fn accept_task(
        &self,
        _id: &sa_protocol::TaskId,
    ) -> Result<sa_protocol::Task, OrchestratorError> {
        Err(Self::team_orchestration_disabled())
    }

    pub fn stop_task(&self, _id: &sa_protocol::TaskId) -> bool {
        false
    }

    pub async fn cancel_task(
        &self,
        _id: &sa_protocol::TaskId,
        _note: String,
    ) -> Result<sa_protocol::Task, OrchestratorError> {
        Err(Self::team_orchestration_disabled())
    }

    pub fn resume_tasks(&self) {}

    pub async fn task_diff(
        &self,
        id: &sa_protocol::TaskId,
        rel_path: &str,
    ) -> Result<sa_protocol::DeskDiff, OrchestratorError> {
        let engine = self.shared.engine.clone();
        let task_id = id.clone();
        let workdir = room::db(move || {
            let _ = engine.get_task(&task_id)?;
            engine.task_workdir(&task_id)
        })
        .await?
        .ok_or_else(|| {
            OrchestratorError::Conflict(
                "这个任务没有保留独立工作目录，暂时无法查看文件 Diff".into(),
            )
        })?;
        workdir::diff_file(&workdir, rel_path)
            .await
            .map_err(OrchestratorError::Conflict)
    }

    pub fn notify_plan_updated(&self) {}

    pub async fn list_handoffs(
        &self,
        filter: sa_engine::HandoffFilter,
    ) -> Result<Vec<sa_protocol::Handoff>, OrchestratorError> {
        let engine = self.shared.engine.clone();
        Ok(room::db(move || engine.list_handoffs(&filter)).await?)
    }

    pub async fn cancel_handoff(
        &self,
        _id: &sa_protocol::HandoffId,
    ) -> Result<Vec<sa_protocol::Handoff>, OrchestratorError> {
        Err(Self::team_orchestration_disabled())
    }

    pub fn resume_handoffs(&self) -> Result<usize, EngineError> {
        Ok(0)
    }

    pub fn start_watchdog(self: &Arc<Self>) {}

    pub async fn watchdog_tick(&self) -> Vec<sa_protocol::Notice> {
        Vec::new()
    }
}

/// 这个 Bot 在任务的工作会话里的系统提示词。`fence` 是任务的独立目录。
#[cfg(feature = "team-orchestration")]
pub(crate) fn render_work_prompt(bot: &Bot, fence: &Fence, skills: &str) -> String {
    let persona = if bot.persona.is_empty() {
        String::new()
    } else {
        format!("你的分工和人设：\n{}", bot.persona)
    };
    let prompt = WORK_PROMPT
        .replace("{bot_name}", &bot.name)
        .replace("{workspace}", &fence.root_display())
        .replace("{persona}", &persona);
    let mut prompt = prompt.trim_end().to_string();
    if !skills.is_empty() {
        prompt = format!("{prompt}\n\n{skills}");
    }
    prompt + "\n"
}

/// 所有档位都用同一个模型。测试和 `--mock` 用。
pub struct SingleModel(pub ResolvedModel);

impl ModelRouter for SingleModel {
    fn resolve(&self, _tier: ModelTier) -> Result<ResolvedModel, String> {
        Ok(self.0.clone())
    }
}

/// 房间在哪个项目里干活：用共享目录时是 `share:<名字>`，否则是 `dir:<服务的工作目录>`。
pub(crate) fn project_scope(root: &str, share: Option<&str>) -> String {
    match share {
        Some(name) => format!("share:{name}"),
        None => format!("dir:{root}"),
    }
}

/// 你定下的、在这个房间的项目里算数的规矩；读不出来只记警告，不耽误回复。
/// 外链房间（Telegram / GitHub）和持久记忆一样不带，免得外面的人问出你的规矩。
pub(crate) async fn user_rules(
    shared: &Arc<Shared>,
    room_id: &RoomId,
    share: Option<&str>,
) -> String {
    let project = project_scope(&shared.settings.fence.root_display(), share);
    let (engine, room) = (shared.engine.clone(), room_id.clone());
    match room::db(move || {
        if engine.list_links()?.iter().any(|link| link.room_id == room) {
            return Ok(String::new());
        }
        engine.user_rules_block(Some(&project))
    })
    .await
    {
        Ok(block) => block,
        Err(error) => {
            tracing::warn!("读不出你定的规矩：{error}");
            String::new()
        }
    }
}

/// 每轮开始前先提醒的历史经验（T2-3 事前避坑），和提醒了哪几条。按这一轮的输入加上工作目录的特征去找；
/// 外链房间和你定的规矩一样不带。读不出来只记警告，不耽误回复。
pub(crate) async fn experience_reminders(
    shared: &Arc<Shared>,
    room_id: &RoomId,
    share: Option<&str>,
    said: String,
) -> (String, Vec<sa_protocol::Experience>) {
    let project = project_scope(&shared.settings.fence.root_display(), share);
    let root = share
        .is_none()
        .then(|| shared.settings.fence.root().to_path_buf());
    let (engine, room) = (shared.engine.clone(), room_id.clone());
    match room::db(move || {
        if engine.list_links()?.iter().any(|link| link.room_id == room) {
            return Ok((String::new(), vec![]));
        }
        // 工作目录特征放在前面，话很长、检索词取满时也不会被挤掉。
        let mut query = root.map(|root| workspace_terms(&root)).unwrap_or_default();
        query.push('\n');
        query.push_str(&said);
        engine.experience_reminders(&query, Some(&project))
    })
    .await
    {
        Ok(found) => found,
        Err(error) => {
            tracing::warn!("没找出历史经验提醒：{error}");
            (String::new(), vec![])
        }
    }
}

/// 工作目录的特征：看根目录里有哪些项目文件，换成检索词。
fn workspace_terms(root: &std::path::Path) -> String {
    const MARKERS: &[(&str, &str)] = &[
        ("Cargo.toml", "rust cargo"),
        ("package.json", "node npm"),
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("pyproject.toml", "python"),
        ("requirements.txt", "python pip"),
        ("go.mod", "golang"),
        ("pom.xml", "java maven"),
        ("build.gradle", "java gradle"),
        ("Dockerfile", "docker"),
        ("Makefile", "make"),
    ];
    MARKERS
        .iter()
        .filter(|(file, _)| root.join(file).exists())
        .map(|(_, terms)| *terms)
        .collect::<Vec<_>>()
        .join(" ")
}

/// 这一轮正常说完了：提前提醒过、又没再犯对应失败的经验各记一次引用（不算进成绩）。
/// 不针对某种失败的经验，这一轮有任何工具调用失败就不记。在后台记，出错只记警告。
pub(crate) fn cite_experiences(
    shared: &Arc<Shared>,
    recalled: Vec<sa_protocol::Experience>,
    failures: &[sa_protocol::FailureSignature],
    completed: bool,
) {
    if !completed || recalled.is_empty() {
        return;
    }
    let ids: Vec<sa_protocol::ExperienceId> = recalled
        .into_iter()
        .filter(|experience| {
            !failures.iter().any(|failure| match experience.code {
                None => true,
                Some(code) => {
                    code == failure.code
                        && experience
                            .detail_hash
                            .as_ref()
                            .is_none_or(|hash| *hash == failure.detail_hash)
                }
            })
        })
        .map(|experience| experience.id)
        .collect();
    if ids.is_empty() {
        return;
    }
    let engine = shared.engine.clone();
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    runtime.spawn_blocking(move || {
        if let Err(error) = engine.record_experience_cites(&ids) {
            tracing::warn!("没记上经验的引用：{error}");
        }
    });
}

/// 这一轮结束时推进当前「试用中」候选的计数：正常完成且无工具失败、未被打断记为成功，否则记为失败。
/// 触发自动转正或连续失败 2 次自动回滚时，写入一条用户可见提醒并广播 `evolve.updated`。
pub(crate) fn advance_trial(
    shared: &Arc<Shared>,
    completed: bool,
    has_failures: bool,
    steered: bool,
) {
    if !shared.learning.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let engine = shared.engine.clone();
    let succeeded = completed && !has_failures && !steered;
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    runtime.spawn_blocking(move || match engine.record_trial_outcome(succeeded) {
        Ok(Some(sa_engine::TrialTransition::Continuing(c))) => {
            engine.emit_evolve_updated("trial_progress", Some(&c.id));
        }
        Ok(Some(sa_engine::TrialTransition::Promoted(c))) => {
            engine.emit_evolve_updated("trial_promoted", Some(&c.id));
            let _ = engine.notify(
                &format!("evolve.promoted.{}", c.id),
                sa_engine::NewNotice {
                    kind: sa_protocol::NoticeKind::Budget,
                    level: sa_protocol::NoticeLevel::Info,
                    text: format!(
                        "进化候选 {}（{}）已稳定完成 {} 单试用，现已自动转为正式配置。",
                        c.id, c.version_id, c.trial_target
                    ),
                    room_id: None,
                    task_id: None,
                },
            );
        }
        Ok(Some(sa_engine::TrialTransition::RolledBack(c))) => {
            engine.emit_evolve_updated("trial_rolled_back", Some(&c.id));
            let _ = engine.notify(
                &format!("evolve.rolled_back.{}", c.id),
                sa_engine::NewNotice {
                    kind: sa_protocol::NoticeKind::Budget,
                    level: sa_protocol::NoticeLevel::Warning,
                    text: format!(
                        "试用候选 {}（{}）连续失败 2 次，已自动恢复到上一稳定版本。",
                        c.id, c.version_id
                    ),
                    room_id: None,
                    task_id: None,
                },
            );
        }
        Ok(None) => {}
        Err(error) => {
            tracing::warn!("推进试用候选状态失败：{error}");
        }
    });
}

/// 人刚说的话像在定规矩，就在后台发一条「记住这条规矩」的建议。只用本地规则，出错只记警告，不耽误回复。
pub(crate) fn suggest_experience(shared: &Arc<Shared>, message: Message) {
    let engine = shared.engine.clone();
    let root = shared.settings.fence.root_display();
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    runtime.spawn_blocking(move || {
        if let Ok(settings) = engine.evolve_settings() {
            if settings.mode == sa_engine::EvolutionMode::Off {
                return;
            }
        }
        let project = match engine.get_room(&message.room_id) {
            Ok(room) => project_scope(&root, room.share.as_deref()),
            Err(error) => {
                tracing::warn!(room = %message.room_id, "没给出规矩建议：{error}");
                return;
            }
        };
        if let Err(error) = engine.suggest_experience(&message, Some(&project)) {
            tracing::warn!(room = %message.room_id, "没给出规矩建议：{error}");
        }
    });
}
