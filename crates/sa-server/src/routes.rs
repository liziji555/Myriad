use crate::error::AppError;
use crate::AppState;
use axum::body::Bytes;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::Json;
use sa_engine::{AuditFilter, BotPatch, BotProfileOptions, Engine, EngineError, RoutinePatch};
use sa_protocol::{
    ApprovalId, AuditPage, Bot, BotId, CheckpointInfo, ConfigVersion, CreateBotRequest,
    CreateLinkRequest, CreateRoomRequest, CreateRoutineRequest, CreateTaskRequest,
    DecideApprovalRequest, EditQueuedRequest, Extensions, HarnessDesk, Health, ImportReport,
    ImportTemplateRequest, KnowledgeId, KnowledgePage, Link, LinkId, Message, MessagePage,
    ModelSettings, ModelTier, Notice, NoticeId, Pairing, PermissionRule, PostMessageRequest,
    QueuedId, Reflex, ReflexId, ReflexStats, RewindReport, RewindRequest, Room, RoomId, RoomQueue,
    Routine, RoutineId, RuleId, SaveKnowledgeRequest, SaveModelsRequest, SaveReflexRequest, Share,
    ShareCall, SharePoll, ShareReply, StopResponse, Task, TaskActionRequest, TaskDetail, TaskId,
    TeamTemplate, TemplateFile, TestModelRequest, TestModelResult, UpdateBotRequest,
    UpdateRoomRequest, UpdateRoutineRequest, UsageSummary, VersionDiff,
};
#[cfg(feature = "evolution")]
use sa_protocol::{
    Experience, ExperienceId, ExperienceState, SaveExperienceRequest, SelfProfile,
    SetExperienceStateRequest,
};
use serde::Deserialize;

const DEFAULT_PAGE: u32 = 50;

/// 数据库调用是阻塞的，放到阻塞线程池里跑，不占用异步线程。
pub(crate) async fn blocking<T: Send + 'static>(
    state: &AppState,
    f: impl FnOnce(&Engine) -> Result<T, EngineError> + Send + 'static,
) -> Result<T, AppError> {
    let engine = state.engine.clone();
    tokio::task::spawn_blocking(move || f(&engine))
        .await
        .map_err(AppError::internal)?
        .map_err(AppError::from)
}

pub async fn health() -> Json<Health> {
    Json(Health {
        status: "ok".into(),
        version: env!("CARGO_PKG_VERSION").into(),
    })
}

pub async fn list_rooms(State(state): State<AppState>) -> Result<Json<Vec<Room>>, AppError> {
    Ok(Json(blocking(&state, Engine::list_rooms).await?))
}

pub async fn create_room(
    State(state): State<AppState>,
    body: Result<Json<CreateRoomRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Room>), AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let room = blocking(&state, move |engine| engine.create_room_with(&body)).await?;
    Ok((StatusCode::CREATED, Json(room)))
}

pub async fn delete_room(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
) -> Result<StatusCode, AppError> {
    state.orchestrator.stop(&room_id);
    blocking(&state, move |engine| engine.delete_room(&room_id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_bots(State(state): State<AppState>) -> Result<Json<Vec<Bot>>, AppError> {
    Ok(Json(blocking(&state, Engine::list_bots).await?))
}

#[derive(Deserialize)]
pub struct MessagesQuery {
    /// 只要 `seq` 比它小的消息；不给就从最新的开始。
    before: Option<i64>,
    limit: Option<u32>,
}

pub async fn list_messages(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
    query: Result<Query<MessagesQuery>, QueryRejection>,
) -> Result<Json<MessagePage>, AppError> {
    let Query(query) = query.map_err(|e| AppError::bad_request(e.body_text()))?;
    let limit = query.limit.unwrap_or(DEFAULT_PAGE);
    let page = blocking(&state, move |engine| {
        engine.list_messages(&room_id, query.before, limit)
    })
    .await?;
    Ok(Json(page))
}

/// 发一条消息。消息落库后就返回，Bot 的回复通过事件流送达。
pub async fn post_message(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
    body: Result<Json<PostMessageRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Message>), AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let message = state
        .orchestrator
        .post_message(&room_id, body.content)
        .await?;
    Ok((StatusCode::CREATED, Json(message)))
}

/// 房间的待发队列，排在前面的先发。
pub async fn list_queue(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
) -> Result<Json<RoomQueue>, AppError> {
    let queue = blocking(&state, move |engine| engine.list_queue(&room_id)).await?;
    Ok(Json(queue))
}

/// Bot 忙的时候说的话排到队尾，房间闲下来按顺序发出去。
pub async fn queue_message(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
    body: Result<Json<PostMessageRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<RoomQueue>), AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let queue = state
        .orchestrator
        .queue_message(&room_id, body.content)
        .await?;
    Ok((StatusCode::CREATED, Json(queue)))
}

/// 改排着的一句：改字、往前或往后挪一位。已经发出去的是 404。
pub async fn edit_queued(
    State(state): State<AppState>,
    Path(queued_id): Path<QueuedId>,
    body: Result<Json<EditQueuedRequest>, JsonRejection>,
) -> Result<Json<RoomQueue>, AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let queue = blocking(&state, move |engine| engine.edit_queued(&queued_id, &body)).await?;
    Ok(Json(queue))
}

/// 取消排着的一句。已经发出去的是 404。
pub async fn cancel_queued(
    State(state): State<AppState>,
    Path(queued_id): Path<QueuedId>,
) -> Result<Json<RoomQueue>, AppError> {
    let queue = blocking(&state, move |engine| engine.cancel_queued(&queued_id)).await?;
    Ok(Json(queue))
}

/// 停下房间里正在写的回复。没有东西在写时也算成功，`stopped` 为 `false`。
pub async fn stop(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
) -> Result<Json<StopResponse>, AppError> {
    let room = room_id.clone();
    blocking(&state, move |engine| engine.get_room(&room)).await?;
    Ok(Json(StopResponse {
        stopped: state.orchestrator.stop(&room_id),
    }))
}

/// 只停下房间里这一个 Bot 正在写的回复（它排着的也不再说），别的 Bot 照常。
pub async fn stop_bot(
    State(state): State<AppState>,
    Path((room_id, bot_id)): Path<(RoomId, BotId)>,
) -> Result<Json<StopResponse>, AppError> {
    let room = room_id.clone();
    blocking(&state, move |engine| engine.get_room(&room)).await?;
    Ok(Json(StopResponse {
        stopped: state.orchestrator.stop_bot(&room_id, &bot_id),
    }))
}

/// 答复一张审批卡。卡片已经不在等了（答过、过期、那一轮停了）时返回 409。
pub async fn decide_approval(
    State(state): State<AppState>,
    Path(approval_id): Path<ApprovalId>,
    body: Result<Json<DecideApprovalRequest>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    if state.orchestrator.decide(&approval_id, body.decision) {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::new(
            StatusCode::CONFLICT,
            "approval_closed",
            "这张审批卡已经处理过或者过期了",
        ))
    }
}

/// 房间里已经保存的「总是允许」。
pub async fn list_rules(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
) -> Result<Json<Vec<PermissionRule>>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| engine.list_rules(&room_id)).await?,
    ))
}

/// 撤销一条「总是允许」。
pub async fn delete_rule(
    State(state): State<AppState>,
    Path(rule_id): Path<RuleId>,
) -> Result<StatusCode, AppError> {
    if blocking(&state, move |engine| engine.delete_rule(&rule_id)).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "没有这条许可",
        ))
    }
}

/// 所有反射规则：提醒、组合和拦截。
pub async fn list_reflexes(State(state): State<AppState>) -> Result<Json<Vec<Reflex>>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| engine.list_reflexes()).await?,
    ))
}

/// 每条规则的命中统计。
pub async fn reflex_stats(
    State(state): State<AppState>,
) -> Result<Json<Vec<ReflexStats>>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| engine.reflex_stats()).await?,
    ))
}

/// 用户说这条拦截这次拦错了；攒够次数自动停用。
pub async fn override_reflex(
    State(state): State<AppState>,
    Path(reflex_id): Path<ReflexId>,
) -> Result<Json<Reflex>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| engine.reflex_override(&reflex_id)).await?,
    ))
}

#[derive(Deserialize)]
pub struct EnabledBody {
    enabled: bool,
}

pub async fn set_reflex_enabled(
    State(state): State<AppState>,
    Path(reflex_id): Path<ReflexId>,
    body: Result<Json<EnabledBody>, JsonRejection>,
) -> Result<Json<Reflex>, AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    Ok(Json(
        blocking(&state, move |engine| {
            engine.set_reflex_enabled(&reflex_id, body.enabled)
        })
        .await?,
    ))
}

pub async fn get_reflex(
    State(state): State<AppState>,
    Path(reflex_id): Path<ReflexId>,
) -> Result<Json<Reflex>, AppError> {
    blocking(&state, move |engine| engine.get_reflex(&reflex_id))
        .await?
        .map(Json)
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "not_found", "没有这条规则"))
}

pub async fn create_reflex(
    State(state): State<AppState>,
    body: Result<Json<SaveReflexRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Reflex>), AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let reflex = blocking(&state, move |engine| engine.create_reflex(body)).await?;
    Ok((StatusCode::CREATED, Json(reflex)))
}

/// 整条改写，没写的字段回到默认值。
pub async fn update_reflex(
    State(state): State<AppState>,
    Path(reflex_id): Path<ReflexId>,
    body: Result<Json<SaveReflexRequest>, JsonRejection>,
) -> Result<Json<Reflex>, AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    Ok(Json(
        blocking(&state, move |engine| engine.update_reflex(&reflex_id, body)).await?,
    ))
}

pub async fn delete_reflex(
    State(state): State<AppState>,
    Path(reflex_id): Path<ReflexId>,
) -> Result<StatusCode, AppError> {
    if blocking(&state, move |engine| engine.delete_reflex(&reflex_id)).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::new(
            StatusCode::NOT_FOUND,
            "not_found",
            "没有这条规则",
        ))
    }
}

pub async fn create_bot(
    State(state): State<AppState>,
    body: Result<Json<CreateBotRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Bot>), AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let bot = blocking(&state, move |engine| {
        engine
            .create_bot_with_profile(
                &body.name,
                body.tier.unwrap_or(ModelTier::Mid),
                body.persona.as_deref().unwrap_or(""),
                body.harness.unwrap_or_default(),
                body.harness_command.as_deref().unwrap_or(""),
                BotProfileOptions {
                    is_master: body.is_master,
                    role: body.role,
                    avatar_shape: body.avatar_shape,
                    avatar_color: body.avatar_color,
                    avatar_image: body.avatar_image,
                },
            )
            .and_then(|bot| {
                engine.record_version("you", &format!("新建了 Bot「{}」", bot.name))?;
                Ok(bot)
            })
    })
    .await?;
    Ok((StatusCode::CREATED, Json(bot)))
}

/// 改一个 Bot 的名字、档位、人设、形象或停用/启用它。只改请求里给出的字段。
pub async fn update_bot(
    State(state): State<AppState>,
    Path(bot_id): Path<BotId>,
    body: Result<Json<UpdateBotRequest>, JsonRejection>,
) -> Result<Json<Bot>, AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let patch = BotPatch {
        name: body.name,
        tier: body.tier,
        persona: body.persona,
        enabled: body.enabled,
        harness: body.harness,
        harness_command: body.harness_command,
        is_master: body.is_master,
        role: body.role,
        avatar_shape: body.avatar_shape,
        avatar_color: body.avatar_color,
        avatar_image: body.avatar_image,
    };
    Ok(Json(
        blocking(&state, move |engine| {
            let bot = engine.update_bot(&bot_id, patch)?;
            engine.record_version("you", &format!("改了 Bot「{}」", bot.name))?;
            Ok(bot)
        })
        .await?,
    ))
}

/// 删掉一个 Bot。它发过的消息留着。
pub async fn delete_bot(
    State(state): State<AppState>,
    Path(bot_id): Path<BotId>,
) -> Result<StatusCode, AppError> {
    blocking(&state, move |engine| {
        let name = engine.get_bot(&bot_id).map(|bot| bot.name).ok();
        engine.delete_bot(&bot_id)?;
        let name = name.unwrap_or_else(|| bot_id.to_string());
        engine.record_version("you", &format!("删除了 Bot「{name}」"))?;
        Ok(())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 改房间的名字或入口 Bot。
pub async fn update_room(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
    body: Result<Json<UpdateRoomRequest>, JsonRejection>,
) -> Result<Json<Room>, AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    Ok(Json(
        blocking(&state, move |engine| engine.edit_room(&room_id, &body)).await?,
    ))
}

/// 房间里 harness 成员开着的独立目录，和里面改了哪些文件。
pub async fn list_desks(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
) -> Result<Json<Vec<HarnessDesk>>, AppError> {
    let room = room_id.clone();
    blocking(&state, move |engine| engine.get_room(&room)).await?;
    Ok(Json(state.orchestrator.room_desks(&room_id).await?))
}

#[derive(Deserialize)]
pub struct DiffQuery {
    path: String,
}

/// 查看 harness 独立目录里单个文件的 Unified Diff。
pub async fn desk_diff(
    State(state): State<AppState>,
    Path((room_id, bot_id)): Path<(RoomId, BotId)>,
    Query(query): Query<DiffQuery>,
) -> Result<Json<sa_protocol::DeskDiff>, AppError> {
    Ok(Json(
        state
            .orchestrator
            .desk_diff(&room_id, &bot_id, &query.path)
            .await?,
    ))
}

/// 只清空 harness 的会话号，保留独立目录和改动。
pub async fn reset_desk_session(
    State(state): State<AppState>,
    Path((room_id, bot_id)): Path<(RoomId, BotId)>,
) -> Result<StatusCode, AppError> {
    state
        .orchestrator
        .reset_desk_session(&room_id, &bot_id)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct FilesQuery {
    #[serde(default)]
    dir: String,
    desk: Option<BotId>,
}

/// 列出工作目录（或指定 harness 工位）的文件与子目录。
pub async fn list_files(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
    Query(query): Query<FilesQuery>,
) -> Result<Json<Vec<sa_protocol::WorkspaceEntry>>, AppError> {
    Ok(Json(
        state
            .orchestrator
            .list_workspace_files(&room_id, &query.dir, query.desk.as_ref())
            .await?,
    ))
}

#[derive(Deserialize)]
pub struct FileContentQuery {
    path: String,
    desk: Option<BotId>,
}

/// 读取工作目录（或指定 harness 工位）里的单个文本文件。
pub async fn read_file(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
    Query(query): Query<FileContentQuery>,
) -> Result<Json<sa_protocol::WorkspaceFile>, AppError> {
    Ok(Json(
        state
            .orchestrator
            .read_workspace_file(&room_id, &query.path, query.desk.as_ref())
            .await?,
    ))
}

/// 探测本机已安装的外部 Agent CLI。
pub async fn list_harnesses(State(state): State<AppState>) -> Json<Vec<sa_protocol::HarnessProbe>> {
    Json(state.orchestrator.probe_harnesses().await)
}

/// 入口 Bot 在这个房间里的对话占了上下文窗口多少。
pub async fn room_context(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
) -> Result<Json<Option<sa_protocol::ContextUsage>>, AppError> {
    Ok(Json(state.orchestrator.room_context(&room_id).await?))
}

/// 把 harness 工位里的改动带回工作目录。带不回去时返回 409，工位留着。
pub async fn accept_desk(
    State(state): State<AppState>,
    Path((room_id, bot_id)): Path<(RoomId, BotId)>,
) -> Result<Json<Vec<HarnessDesk>>, AppError> {
    Ok(Json(
        state.orchestrator.accept_desk(&room_id, &bot_id).await?,
    ))
}

/// 丢掉 harness 工位里的改动。
pub async fn discard_desk(
    State(state): State<AppState>,
    Path((room_id, bot_id)): Path<(RoomId, BotId)>,
) -> Result<Json<Vec<HarnessDesk>>, AppError> {
    Ok(Json(
        state.orchestrator.discard_desk(&room_id, &bot_id).await?,
    ))
}

/// 把一个 Bot 拉进房间。已经在里面时什么都不变。
pub async fn add_member(
    State(state): State<AppState>,
    Path((room_id, bot_id)): Path<(RoomId, BotId)>,
) -> Result<Json<Room>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| {
            engine.add_room_member(&room_id, &bot_id)
        })
        .await?,
    ))
}

/// 把一个 Bot 请出房间。
pub async fn remove_member(
    State(state): State<AppState>,
    Path((room_id, bot_id)): Path<(RoomId, BotId)>,
) -> Result<Json<Room>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| {
            engine.remove_room_member(&room_id, &bot_id)
        })
        .await?,
    ))
}

/// 房间里的全部任务，按创建时间升序。
pub async fn list_tasks(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
) -> Result<Json<Vec<Task>>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| engine.list_tasks(&room_id)).await?,
    ))
}

/// 人开一个任务。指定了负责人就排队开工，没指定就是草稿。
pub async fn create_task(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
    body: Result<Json<CreateTaskRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Task>), AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let task = state.orchestrator.create_task(&room_id, body).await?;
    Ok((StatusCode::CREATED, Json(task)))
}

/// 一个任务和它的执行历史。
pub async fn get_task(
    State(state): State<AppState>,
    Path(task_id): Path<TaskId>,
) -> Result<Json<TaskDetail>, AppError> {
    let detail = blocking(&state, move |engine| {
        Ok(TaskDetail {
            task: engine.get_task(&task_id)?,
            runs: engine.task_runs(&task_id)?,
        })
    })
    .await?;
    Ok(Json(detail))
}

pub async fn task_plan(
    State(state): State<AppState>,
    Path(task_id): Path<TaskId>,
) -> Result<Json<sa_protocol::TaskPlan>, AppError> {
    let plan = blocking(&state, move |engine| engine.get_task_plan(&task_id)).await?;
    Ok(Json(plan))
}

pub async fn list_room_plans(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
) -> Result<Json<Vec<sa_protocol::PlanRevision>>, AppError> {
    let plans = blocking(&state, move |engine| engine.list_room_plans(&room_id)).await?;
    Ok(Json(plans))
}

pub async fn task_nodes(
    State(state): State<AppState>,
    Path(task_id): Path<TaskId>,
) -> Result<Json<Vec<sa_protocol::Node>>, AppError> {
    let nodes = blocking(&state, move |engine| engine.list_task_nodes(&task_id)).await?;
    Ok(Json(nodes))
}

/// 查询任务最新一张结构化结果卡（01 主控与执行 第 6 节）。
pub async fn task_result(
    State(state): State<AppState>,
    Path(task_id): Path<TaskId>,
) -> Result<Json<Option<sa_protocol::ResultCard>>, AppError> {
    let card = blocking(&state, move |engine| engine.task_result_card(&task_id)).await?;
    Ok(Json(card))
}

/// 查看任务独立目录里某个改动文件的 Unified Diff，供结果卡「看修改」使用。
pub async fn task_diff(
    State(state): State<AppState>,
    Path(task_id): Path<TaskId>,
    Query(query): Query<DiffQuery>,
) -> Result<Json<sa_protocol::DeskDiff>, AppError> {
    Ok(Json(
        state.orchestrator.task_diff(&task_id, &query.path).await?,
    ))
}

pub async fn get_node(
    State(state): State<AppState>,
    Path(node_id): Path<sa_protocol::NodeId>,
) -> Result<Json<sa_protocol::Node>, AppError> {
    let node = blocking(&state, move |engine| engine.get_node(&node_id)).await?;
    Ok(Json(node))
}

#[cfg(feature = "evolution")]
#[derive(Deserialize)]
pub struct TracePageQuery {
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
}

#[cfg(feature = "evolution")]
#[derive(serde::Serialize)]
pub struct TracePage {
    items: Vec<serde_json::Value>,
    total: usize,
}

/// 一个节点的轨迹，分页读。
#[cfg(feature = "evolution")]
pub async fn node_trace(
    State(state): State<AppState>,
    Path(node_id): Path<sa_protocol::NodeId>,
    Query(query): Query<TracePageQuery>,
) -> Result<Json<TracePage>, AppError> {
    let records = blocking(&state, move |engine| engine.node_trace(&node_id)).await?;
    let total = records.len();
    let limit = query.limit.unwrap_or(500).clamp(1, 5000);
    let items = records.into_iter().skip(query.offset).take(limit).collect();
    Ok(Json(TracePage { items, total }))
}

#[cfg(feature = "evolution")]
#[derive(Deserialize)]
pub struct TraceSearchQuery {
    node: Option<String>,
    task: Option<String>,
    code: Option<String>,
    since: Option<i64>,
    text: Option<String>,
    limit: Option<u32>,
    room: Option<String>,
    harness: Option<String>,
}

#[cfg(feature = "evolution")]
#[derive(serde::Serialize)]
pub struct TraceItems {
    items: Vec<serde_json::Value>,
}

/// 按节点、任务、失败签名（如 `F-TEST`）、房间、harness（如 `codex`）、开始时间（毫秒）和文字查轨迹。
/// 不给节点、任务和失败签名时，房间里的对话轮次也一起查。
#[cfg(feature = "evolution")]
pub async fn search_traces(
    State(state): State<AppState>,
    Query(query): Query<TraceSearchQuery>,
) -> Result<Json<TraceItems>, AppError> {
    let code = match query.code.as_deref() {
        Some(raw) => Some(
            sa_protocol::FailureCode::parse(raw)
                .ok_or_else(|| AppError::bad_request(format!("没有这种失败签名：{raw}")))?,
        ),
        None => None,
    };
    if let Some(raw) = query.harness.as_deref() {
        if sa_protocol::Harness::parse(raw).is_none() {
            return Err(AppError::bad_request(format!("没有这种 harness：{raw}")));
        }
    }
    let filter = sa_engine::TraceQuery {
        node: query.node.map(sa_protocol::NodeId::from),
        task: query.task.map(TaskId::from),
        code,
        since_ms: query.since,
        text: query.text,
        limit: query.limit,
        room: query.room.map(sa_protocol::RoomId::from),
        harness: query.harness,
        chats: true,
    };
    let items = blocking(&state, move |engine| engine.search_traces(&filter)).await?;
    Ok(Json(TraceItems { items }))
}

#[derive(serde::Serialize)]
pub struct VersionList {
    items: Vec<ConfigVersion>,
}

/// 全部配置版本，新的在前。
/// 自我画像：每一格的历史成绩和每个配置版本的预估准确度（P3-4）。
#[cfg(feature = "evolution")]
pub async fn self_profile(State(state): State<AppState>) -> Result<Json<SelfProfile>, AppError> {
    Ok(Json(
        blocking(&state, |engine| engine.self_profile()).await?,
    ))
}

pub async fn list_versions(State(state): State<AppState>) -> Result<Json<VersionList>, AppError> {
    let items = blocking(&state, |engine| engine.list_versions()).await?;
    Ok(Json(VersionList { items }))
}

pub async fn get_version(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ConfigVersion>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| engine.get_version(&id)).await?,
    ))
}

pub async fn diff_versions(
    State(state): State<AppState>,
    Path((from, to)): Path<(String, String)>,
) -> Result<Json<VersionDiff>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| engine.diff_versions(&from, &to)).await?,
    ))
}

/// 切到一个版本（回滚也用它）。
pub async fn activate_version(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<ConfigVersion>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| engine.activate_version(&id)).await?,
    ))
}

/// 任务操作的请求体可以不带；带了就必须是合法的 JSON。
#[derive(Deserialize)]
pub struct ArtifactQuery {
    #[serde(default)]
    offset: u64,
    limit: Option<usize>,
}

#[derive(serde::Serialize)]
pub struct ArtifactPage {
    /// 按 UTF-8 解出来的内容；切在多字节字符中间时那几个字节会变成替换符。
    content: String,
    total_size: u64,
    eof: bool,
}

/// 读一个产物，按字节分段。
pub async fn get_artifact(
    State(state): State<AppState>,
    Path(artifact): Path<String>,
    Query(query): Query<ArtifactQuery>,
) -> Result<Json<ArtifactPage>, AppError> {
    let store = state
        .orchestrator
        .artifacts()
        .ok_or_else(|| AppError::new(StatusCode::NOT_FOUND, "not_found", "没有启用产物库"))?;
    if store.locate(&artifact).is_none() {
        return Err(AppError::bad_request(format!("{artifact} 不是产物句柄")));
    }
    let limit = query.limit.unwrap_or(256 * 1024).clamp(1, 4 * 1024 * 1024);
    let slice = tokio::task::spawn_blocking(move || store.read(&artifact, query.offset, limit))
        .await
        .map_err(AppError::internal)?
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => {
                AppError::new(StatusCode::NOT_FOUND, "not_found", "没有这个产物")
            }
            _ => AppError::internal(e),
        })?;
    Ok(Json(ArtifactPage {
        content: String::from_utf8_lossy(&slice.bytes).into_owned(),
        total_size: slice.total,
        eof: slice.eof,
    }))
}

fn action_body(body: &Bytes) -> Result<TaskActionRequest, AppError> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(TaskActionRequest::default());
    }
    serde_json::from_slice(body).map_err(|e| AppError::bad_request(format!("请求体不对：{e}")))
}

/// 让任务继续：草稿、等回答、卡住的任务重新排队。`note` 是给负责的 Bot 的话，任务正在做时只把话带到。
pub async fn resume_task(
    State(state): State<AppState>,
    Path(task_id): Path<TaskId>,
    body: Bytes,
) -> Result<Json<Task>, AppError> {
    let body = action_body(&body)?;
    let note = body.note.unwrap_or_default();
    Ok(Json(
        state
            .orchestrator
            .resume_task(&task_id, note, body.owner_bot_id)
            .await?,
    ))
}

/// 验收通过：任务的改动带回工作目录。带不回去时返回 409，任务留在「等验收」。
pub async fn accept_task(
    State(state): State<AppState>,
    Path(task_id): Path<TaskId>,
) -> Result<Json<Task>, AppError> {
    Ok(Json(state.orchestrator.accept_task(&task_id).await?))
}

/// 验收不通过：带着 `note` 里的意见打回重做。
pub async fn reject_task(
    State(state): State<AppState>,
    Path(task_id): Path<TaskId>,
    body: Bytes,
) -> Result<Json<Task>, AppError> {
    let note = action_body(&body)?.note.unwrap_or_default();
    Ok(Json(state.orchestrator.reject_task(&task_id, note).await?))
}

/// 停下任务正在进行的运行。没有运行在进行时也算成功，`stopped` 为 `false`。
pub async fn stop_task(
    State(state): State<AppState>,
    Path(task_id): Path<TaskId>,
) -> Result<Json<StopResponse>, AppError> {
    let id = task_id.clone();
    blocking(&state, move |engine| engine.get_task(&id)).await?;
    Ok(Json(StopResponse {
        stopped: state.orchestrator.stop_task(&task_id),
    }))
}

/// 取消任务。
pub async fn cancel_task(
    State(state): State<AppState>,
    Path(task_id): Path<TaskId>,
    body: Bytes,
) -> Result<Json<Task>, AppError> {
    let note = action_body(&body)?.note.unwrap_or_default();
    Ok(Json(state.orchestrator.cancel_task(&task_id, note).await?))
}

/// 「用量」面板：今天和最近几天花了多少，按模型、Bot、任务分。
pub async fn usage(State(state): State<AppState>) -> Result<Json<UsageSummary>, AppError> {
    Ok(Json(state.orchestrator.usage_summary().await?))
}

#[derive(Deserialize)]
pub struct HandoffQuery {
    /// 只看和这个房间有关的（从它派出去的，或者派到它里面的）。
    room_id: Option<RoomId>,
    /// 只看还没有结果的。
    active_only: Option<bool>,
    limit: Option<u32>,
}

/// 跨房间派出去的活，先派的在前。
pub async fn list_handoffs(
    State(state): State<AppState>,
    query: Result<Query<HandoffQuery>, QueryRejection>,
) -> Result<Json<Vec<sa_protocol::Handoff>>, AppError> {
    let Query(query) = query.map_err(|e| AppError::bad_request(e.body_text()))?;
    let filter = sa_engine::HandoffFilter {
        room_id: query.room_id,
        active_only: query.active_only.unwrap_or(false),
        limit: Some(query.limit.unwrap_or(200).min(500)),
    };
    Ok(Json(state.orchestrator.list_handoffs(filter).await?))
}

/// 取消一件派出去的活，连同它下面还没结果的。返回被取消的那几件。
pub async fn cancel_handoff(
    State(state): State<AppState>,
    Path(handoff_id): Path<sa_protocol::HandoffId>,
) -> Result<Json<Vec<sa_protocol::Handoff>>, AppError> {
    Ok(Json(state.orchestrator.cancel_handoff(&handoff_id).await?))
}

#[derive(Deserialize)]
pub struct AuditQuery {
    room: Option<RoomId>,
    task: Option<TaskId>,
    /// 动作名的开头，例如 `approval.`。
    action: Option<String>,
    /// 只要 `id` 比它小的；不给就从最新的开始。
    before: Option<i64>,
    limit: Option<u32>,
}

/// 审计日志，新的在前。可以按房间、任务、动作找。
pub async fn audit(
    State(state): State<AppState>,
    query: Result<Query<AuditQuery>, QueryRejection>,
) -> Result<Json<AuditPage>, AppError> {
    let Query(query) = query.map_err(|e| AppError::bad_request(e.body_text()))?;
    let filter = AuditFilter {
        room_id: query.room,
        task_id: query.task,
        action: query.action.filter(|action| !action.trim().is_empty()),
        before: query.before,
    };
    let limit = query.limit.unwrap_or(DEFAULT_PAGE);
    Ok(Json(
        blocking(&state, move |engine| engine.list_audit(&filter, limit)).await?,
    ))
}

/// 所有 Bot 导出成一份模板。
pub async fn export_bots(State(state): State<AppState>) -> Result<Json<TemplateFile>, AppError> {
    let team = blocking(&state, |engine| engine.export_bots(&[])).await?;
    Ok(Json(template_file(&team)))
}

fn template_file(team: &TeamTemplate) -> TemplateFile {
    TemplateFile {
        name: sa_engine::template_file_name(team),
        text: sa_engine::template_text(team),
    }
}

/// 一个房间的团队导出成一份模板：成员、谁是入口、房间叫什么。
pub async fn export_room(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
) -> Result<Json<TemplateFile>, AppError> {
    let team = blocking(&state, move |engine| engine.export_room(&room_id)).await?;
    Ok(Json(template_file(&team)))
}

/// 导入一份模板。已经有同名的 Bot 跳过；模板有一处不对就什么都不建。
pub async fn import_team(
    State(state): State<AppState>,
    body: Result<Json<ImportTemplateRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<ImportReport>), AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let report = blocking(&state, move |engine| {
        let team = sa_engine::parse_template(&body.text)?;
        engine.import_team(&team, body.update_existing.unwrap_or(false))
    })
    .await?;
    Ok((StatusCode::CREATED, Json(report)))
}

/// 还没收起来的提醒，新的在前。
pub async fn list_notices(State(state): State<AppState>) -> Result<Json<Vec<Notice>>, AppError> {
    Ok(Json(blocking(&state, Engine::list_notices).await?))
}

/// 收起一条提醒。
pub async fn dismiss_notice(
    State(state): State<AppState>,
    Path(notice_id): Path<NoticeId>,
) -> Result<Json<Notice>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| engine.dismiss_notice(&notice_id)).await?,
    ))
}

pub async fn list_routines(State(state): State<AppState>) -> Result<Json<Vec<Routine>>, AppError> {
    Ok(Json(
        blocking(&state, |engine| engine.list_routines()).await?,
    ))
}

pub async fn create_routine(
    State(state): State<AppState>,
    body: Result<Json<CreateRoutineRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Routine>), AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let routine = blocking(&state, move |engine| {
        engine.create_routine(
            &body.room_id,
            body.bot_id.as_ref(),
            &body.title,
            &body.prompt,
            &body.schedule,
        )
    })
    .await?;
    Ok((StatusCode::CREATED, Json(routine)))
}

pub async fn update_routine(
    State(state): State<AppState>,
    Path(routine_id): Path<RoutineId>,
    body: Result<Json<UpdateRoutineRequest>, JsonRejection>,
) -> Result<Json<Routine>, AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let patch = RoutinePatch {
        bot_id: body.bot_id,
        title: body.title,
        prompt: body.prompt,
        schedule: body.schedule,
        enabled: body.enabled,
    };
    Ok(Json(
        blocking(&state, move |engine| {
            engine.update_routine(&routine_id, patch)
        })
        .await?,
    ))
}

pub async fn delete_routine(
    State(state): State<AppState>,
    Path(routine_id): Path<RoutineId>,
) -> Result<StatusCode, AppError> {
    blocking(&state, move |engine| engine.delete_routine(&routine_id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 现在就做一次。马上返回；做完之后结果通过 `routine.updated` 事件到达。
pub async fn run_routine(
    State(state): State<AppState>,
    Path(routine_id): Path<RoutineId>,
) -> Result<(StatusCode, Json<Routine>), AppError> {
    #[cfg(feature = "routines")]
    {
        let routine = state.orchestrator.run_routine_now(&routine_id).await?;
        Ok((StatusCode::ACCEPTED, Json(routine)))
    }
    #[cfg(not(feature = "routines"))]
    {
        let _ = (&state, &routine_id);
        Err(AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "routines_disabled",
            "当前为 2.0 极简内核，定时任务调度未启用；请安装定时任务插件或以 `--features routines` 构建。",
        ))
    }
}

pub async fn list_links(State(state): State<AppState>) -> Result<Json<Vec<Link>>, AppError> {
    Ok(Json(blocking(&state, |engine| engine.list_links()).await?))
}

/// 把一个 GitHub 仓库连到房间。
pub async fn create_link(
    State(state): State<AppState>,
    body: Result<Json<CreateLinkRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Link>), AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let link = blocking(&state, move |engine| {
        engine.link_repo(&body.room_id, &body.repo)
    })
    .await?;
    Ok((StatusCode::CREATED, Json(link)))
}

pub async fn delete_link(
    State(state): State<AppState>,
    Path(link_id): Path<LinkId>,
) -> Result<StatusCode, AppError> {
    blocking(&state, move |engine| engine.delete_link(&link_id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// 给房间生成一个 Telegram 配对码。码只在这里给一次。
pub async fn create_pairing(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
) -> Result<(StatusCode, Json<Pairing>), AppError> {
    let mut pairing = blocking(&state, move |engine| engine.create_pairing(&room_id)).await?;
    pairing.bot_username = state.orchestrator.telegram_username();
    Ok((StatusCode::CREATED, Json(pairing)))
}

/// 现在有哪些技能、哪些外部 MCP 服务。技能每次都从磁盘上重新读。
/// 持久记忆之间常一起读的关联（E7），分量大的在前。
pub async fn memory_links(
    State(state): State<AppState>,
) -> Result<Json<Vec<sa_protocol::MemoryLink>>, AppError> {
    let orchestrator = state.orchestrator.clone();
    let links = tokio::task::spawn_blocking(move || orchestrator.memory_links())
        .await
        .map_err(AppError::internal)?;
    Ok(Json(links))
}

pub async fn extensions(State(state): State<AppState>) -> Result<Json<Extensions>, AppError> {
    let orchestrator = state.orchestrator.clone();
    let found = tokio::task::spawn_blocking(move || orchestrator.extensions())
        .await
        .map_err(AppError::internal)?;
    Ok(Json(found))
}

/// 热重载 `config.toml` 中的外部 MCP 服务与生命周期钩子，同时重新扫描磁盘技能。
pub async fn reload_extensions(
    State(state): State<AppState>,
) -> Result<Json<Extensions>, AppError> {
    if let Some(admin) = state.extensions_admin.clone() {
        let found = admin
            .reload()
            .await
            .map_err(|message| AppError::new(StatusCode::BAD_REQUEST, "reload_failed", message))?;
        return Ok(Json(found));
    }
    extensions(State(state)).await
}

fn update_admin(state: &AppState) -> Result<std::sync::Arc<dyn crate::UpdateAdmin>, AppError> {
    state.updater.clone().ok_or_else(|| {
        AppError::new(
            StatusCode::CONFLICT,
            "conflict",
            "当前运行模式不支持在线更新",
        )
    })
}

/// 检查服务端是否有新版本。
pub async fn check_update(
    State(state): State<AppState>,
) -> Result<Json<sa_protocol::UpdateStatus>, AppError> {
    let updater = update_admin(&state)?;
    let status = updater.check().await.map_err(|message| {
        AppError::new(StatusCode::BAD_GATEWAY, "update_check_failed", message)
    })?;
    Ok(Json(status))
}

/// 下载并替换当前服务端二进制，必要时自动触发重启。
pub async fn apply_update(
    State(state): State<AppState>,
) -> Result<Json<sa_protocol::UpdateApplyResult>, AppError> {
    let updater = update_admin(&state)?;
    let result = updater
        .apply()
        .await
        .map_err(|message| AppError::new(StatusCode::CONFLICT, "update_failed", message))?;
    Ok(Json(result))
}

fn model_admin(state: &AppState) -> Result<std::sync::Arc<dyn crate::ModelAdmin>, AppError> {
    state.models.clone().ok_or_else(|| {
        AppError::new(
            StatusCode::CONFLICT,
            "conflict",
            "现在用的是不联网的假模型（--mock），没有模型设置",
        )
    })
}

/// 接了哪些模型服务，三个档位各用哪个模型。
pub async fn models(State(state): State<AppState>) -> Result<Json<ModelSettings>, AppError> {
    Ok(Json(model_admin(&state)?.settings()))
}

/// 保存模型设置，马上生效。写得不对时什么都不改。
pub async fn save_models(
    State(state): State<AppState>,
    body: Result<Json<SaveModelsRequest>, JsonRejection>,
) -> Result<Json<ModelSettings>, AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let admin = model_admin(&state)?;
    let saved = tokio::task::spawn_blocking(move || admin.save(body))
        .await
        .map_err(AppError::internal)?
        .map_err(|message| AppError::new(StatusCode::BAD_REQUEST, "invalid", message))?;
    Ok(Json(saved))
}

/// 调一次模型看通不通。没通也是 200，原因在 `message` 里。
pub async fn test_model(
    State(state): State<AppState>,
    body: Result<Json<TestModelRequest>, JsonRejection>,
) -> Result<Json<TestModelResult>, AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    Ok(Json(model_admin(&state)?.test(body).await))
}

pub async fn list_shares(State(state): State<AppState>) -> Json<Vec<Share>> {
    Json(state.orchestrator.shares().list())
}

/// `sa share` 来取活最多等这么久，没有活就回 204，它再来。
const SHARE_POLL_WAIT: std::time::Duration = std::time::Duration::from_secs(25);

/// `sa share` 来取下一件要在共享目录里做的事。
pub async fn poll_share(
    State(state): State<AppState>,
    body: Result<Json<SharePoll>, JsonRejection>,
) -> Result<axum::response::Response, AppError> {
    use axum::response::IntoResponse;
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let shares = state.orchestrator.shares();
    let mut closing = state.closing.subscribe();
    let call: Option<ShareCall> = tokio::select! {
        polled = shares.poll(body, SHARE_POLL_WAIT) => {
            polled.map_err(|e| AppError::new(StatusCode::CONFLICT, "share_taken", e))?
        }
        _ = closing.wait_for(|closing| *closing) => None,
    };
    Ok(match call {
        Some(call) => Json(call).into_response(),
        None => StatusCode::NO_CONTENT.into_response(),
    })
}

/// `sa share` 交回一件事的结果。
pub async fn reply_share(
    State(state): State<AppState>,
    body: Result<Json<ShareReply>, JsonRejection>,
) -> Result<StatusCode, AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    state
        .orchestrator
        .shares()
        .reply(body)
        .map_err(|e| AppError::new(StatusCode::CONFLICT, "share_taken", e))?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list_checkpoints(
    State(state): State<AppState>,
    Path(room_id): Path<RoomId>,
) -> Result<Json<Vec<CheckpointInfo>>, AppError> {
    Ok(Json(state.orchestrator.list_checkpoints(&room_id).await?))
}

pub async fn rewind_checkpoint(
    State(state): State<AppState>,
    Path((room_id, checkpoint_id)): Path<(RoomId, String)>,
    body: Option<Json<RewindRequest>>,
) -> Result<Json<RewindReport>, AppError> {
    let force = body.and_then(|Json(req)| req.force).unwrap_or(false);
    Ok(Json(
        state
            .orchestrator
            .rewind_checkpoint(&room_id, &checkpoint_id, force)
            .await?,
    ))
}

pub async fn api_not_found() -> AppError {
    AppError::new(StatusCode::NOT_FOUND, "not_found", "没有这个接口")
}

#[cfg(feature = "evolution")]
#[derive(Deserialize)]
pub struct ExperienceQuery {
    state: Option<String>,
    q: Option<String>,
    code: Option<String>,
    detail_hash: Option<String>,
    limit: Option<u32>,
}

/// 经验库：给了失败签名按签名取，给了文字按全文搜，都没给就按状态列。
#[cfg(feature = "evolution")]
pub async fn list_experiences(
    State(state): State<AppState>,
    query: Result<Query<ExperienceQuery>, QueryRejection>,
) -> Result<Json<Vec<Experience>>, AppError> {
    let Query(query) = query.map_err(|e| AppError::bad_request(e.body_text()))?;
    let wanted = match query.state.as_deref() {
        Some(raw) => Some(
            ExperienceState::parse(raw)
                .ok_or_else(|| AppError::bad_request(format!("没有这种经验状态：{raw}")))?,
        ),
        None => None,
    };
    let code = match query.code.as_deref() {
        Some(raw) => Some(
            sa_protocol::FailureCode::parse(raw)
                .ok_or_else(|| AppError::bad_request(format!("没有这种失败签名：{raw}")))?,
        ),
        None => None,
    };
    let limit = query.limit.unwrap_or(50);
    let text = query.q.unwrap_or_default();
    let detail_hash = query.detail_hash.unwrap_or_default();
    Ok(Json(
        blocking(&state, move |engine| match code {
            Some(code) => engine.experiences_for_failure(code, &detail_hash, limit),
            None if !text.trim().is_empty() => engine.search_experiences(&text, limit),
            None => engine.list_experiences(wanted, limit),
        })
        .await?,
    ))
}

#[cfg(feature = "evolution")]
pub async fn create_experience(
    State(state): State<AppState>,
    body: Result<Json<SaveExperienceRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Experience>), AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let experience = blocking(&state, move |engine| engine.save_experience(body)).await?;
    Ok((StatusCode::CREATED, Json(experience)))
}

/// 对话里的规矩建议点了「记住」：存成你定的策略，马上生效。
pub async fn quick_save_experience(
    State(state): State<AppState>,
    body: Result<Json<sa_protocol::QuickSaveExperienceRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<sa_protocol::Experience>), AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let saved = blocking(&state, move |engine| engine.quick_save_experience(body)).await?;
    Ok((StatusCode::CREATED, Json(saved)))
}

/// 把最近 24 小时「内置没做成、换外部 harness 做成了」的对话蒸馏成技能草稿，只进候选池。
pub async fn distill_from_harness(
    State(state): State<AppState>,
) -> Result<Json<sa_orchestrator::DistillReport>, AppError> {
    Ok(Json(state.orchestrator.distill_from_harness().await?))
}

/// 撤销记住的规矩：直接删掉，马上不再生效。
pub async fn delete_experience(
    State(state): State<AppState>,
    Path(id): Path<sa_protocol::ExperienceId>,
) -> Result<StatusCode, AppError> {
    blocking(&state, move |engine| engine.delete_experience(&id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(feature = "evolution")]
pub async fn get_experience(
    State(state): State<AppState>,
    Path(id): Path<ExperienceId>,
) -> Result<Json<Experience>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| engine.get_experience(&id)).await?,
    ))
}

#[cfg(feature = "evolution")]
pub async fn set_experience_state(
    State(state): State<AppState>,
    Path(id): Path<ExperienceId>,
    body: Result<Json<SetExperienceStateRequest>, JsonRejection>,
) -> Result<Json<Experience>, AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    Ok(Json(
        blocking(&state, move |engine| {
            engine.set_experience_state(&id, body.state)
        })
        .await?,
    ))
}

#[derive(Deserialize)]
pub struct KnowledgeQuery {
    q: Option<String>,
    limit: Option<u32>,
}

pub async fn list_knowledge(
    State(state): State<AppState>,
    query: Result<Query<KnowledgeQuery>, QueryRejection>,
) -> Result<Json<Vec<KnowledgePage>>, AppError> {
    let Query(query) = query.map_err(|e| AppError::bad_request(e.body_text()))?;
    let text = query.q.unwrap_or_default();
    let limit = query.limit.unwrap_or(50);
    Ok(Json(
        blocking(&state, move |engine| engine.list_knowledge(&text, limit)).await?,
    ))
}

pub async fn create_knowledge(
    State(state): State<AppState>,
    body: Result<Json<SaveKnowledgeRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<KnowledgePage>), AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let page = blocking(&state, move |engine| engine.save_knowledge(body)).await?;
    Ok((StatusCode::CREATED, Json(page)))
}

pub async fn get_knowledge(
    State(state): State<AppState>,
    Path(id): Path<KnowledgeId>,
) -> Result<Json<KnowledgePage>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| engine.get_knowledge(&id)).await?,
    ))
}
