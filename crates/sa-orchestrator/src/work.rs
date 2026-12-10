//! 任务的工作层：把「等着开工」的任务一个个跑起来。
//!
//! 每个任务有自己的工作会话和独立目录（见 [`crate::workdir`]）。负责的 Bot 用强档模型在里面干活，
//! 结束时用 `report` 交结果：做完了等人验收、缺一个回答、卡住了，或者这件事不用做。
//! 同时最多跑 [`MAX_PARALLEL_RUNS`] 个任务，多的排队。

use crate::agent::AgentTool;
use crate::deliver::{push_key, Delivery, GitPushTool, OpenPrTool};
use crate::room::{db, RoomObserver};
use crate::{render_work_prompt, workdir, Orchestrator, OrchestratorError, Shared};
use async_trait::async_trait;
use sa_engine::{EngineError, NewTask, RunOutcome, Workdir};
use sa_kernel::{
    run_turn, ApprovalRequest, Inbox, Observer, StepEnd, Transcript, TurnConfig, TurnEnd, UserInput,
};
use sa_llm::RetryPolicy;
use sa_protocol::{
    ArtifactKind, Bot, CreateTaskRequest, Harness, MessageKind, MessageState, PermissionMode,
    Report, ReportStatus, RoomId, RunState, Sender, Task, TaskId, TaskState,
};
use sa_tools::{Tool, ToolCtx, ToolError, ToolResult};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// 同时最多跑这么多个任务。
pub const MAX_PARALLEL_RUNS: usize = 3;
/// 任务说明里带上房间里最近这么多条对话。
/// 任务的一次运行最多调多少次模型：一轮对话的上限乘以这个数。
const WORK_STEPS_FACTOR: usize = 3;
const BRIEF_MESSAGES: u32 = 10;
/// 交付物里最多列这么多个文件。
const MAX_FILE_ARTIFACTS: usize = 30;
const STOPPED_NOTE: &str = "被停下了。补充说明后可以让它继续。";
const PR_NOTE: &str = "改动在 PR 里，没有合进本地的工作目录。";
const UNPUSHED_NOTE: &str =
    "开了 PR 之后任务目录里又有改动还没推送，PR 里看不到。打回并让它再推送一次，或者取消任务。";

struct RunningWork {
    room_id: RoomId,
    cancel: CancellationToken,
    handle: JoinHandle<()>,
    /// 当前实际持有的活跃调度槽位；`None` 表示任务正停在审批/准入边界等待，不占用写锁/外部锁。
    slot: Option<crate::scheduler::ActiveSlot>,
    /// 任务停在准入边界时正在等待获取的目标槽位（防止排队新任务插队导致饥饿）。
    pending_slot: Option<crate::scheduler::ActiveSlot>,
}

impl RunningWork {
    /// 用于队列冲突检测：任务停在边界等待升级时以其待获取的目标槽位参与防插队。
    fn effective_slot(&self) -> Option<&crate::scheduler::ActiveSlot> {
        self.slot.as_ref().or(self.pending_slot.as_ref())
    }
}

#[derive(Default)]
pub(crate) struct Works {
    wake: Arc<Notify>,
    /// 任一运行任务的槽位释放、切换、退出或计划变更时广播，唤醒所有在边界等待准入的任务。
    slot_changed: Arc<Notify>,
    scheduler: Mutex<Option<JoinHandle<()>>>,
    /// 正在跑的任务、停下它用的开关以及当前占用的调度槽位（`effect` / `touches`）。
    running: Mutex<HashMap<TaskId, RunningWork>>,
    /// 人点了「停止」的任务。用来区分「被人停下」和「服务在关闭」。
    stopped: Mutex<HashSet<TaskId>>,
    /// 被看门狗停下的任务，和停下它的原因（写在任务卡上）。
    halted: Mutex<HashMap<TaskId, String>>,
    /// 正在跑的任务最后一次有动静（出字、调用工具、收到用量）是什么时候。
    pulses: Mutex<HashMap<TaskId, Arc<AtomicI64>>>,
    /// 验收一次只做一个：把改动带回工作目录不能并发。打回、继续、取消和 harness 工位带回也拿这把锁，
    /// 这样验收从检查状态到标成完成的中间，任务不会被别的操作挪走。
    pub(crate) accepting: tokio::sync::Mutex<()>,
}

/// 暂停/释放任务当前持有的调度槽位（例如等待人工审批或等待 harness 进程配额前调用），
/// 避免尚未真正执行的任务长期占住冲突槽位引发死锁。
fn release_slot(shared: &Arc<Shared>, task_id: &TaskId) {
    let changed = {
        let mut running = shared.works.running.lock().unwrap();
        match running.get_mut(task_id) {
            Some(entry) => entry.slot.take().is_some() || entry.pending_slot.take().is_some(),
            None => false,
        }
    };
    if changed {
        shared.works.slot_changed.notify_waiters();
        shared.works.wake.notify_one();
    }
}

/// 正在运行的任务切换到新计划阶段（如 Read -> External 或进入重叠 Write）前，
/// 先释放旧活跃槽位并等待直至与所有其他活跃任务无冲突后再原子占用新槽位：
/// - 释放旧槽位避免两个并发 Read 任务同时升级为 External/Write 时互相死锁；
/// - 保留 `pending_slot` 防止排队中的新 Open 任务插队饿死正在等待升级的运行任务。
pub(crate) async fn acquire_plan_slot(
    shared: &Arc<Shared>,
    task_id: &TaskId,
    new_slot: crate::scheduler::ActiveSlot,
    cancel: &CancellationToken,
) -> Result<Option<crate::scheduler::ActiveSlot>, String> {
    let original_slot = {
        let running = shared.works.running.lock().unwrap();
        running
            .get(task_id)
            .and_then(|entry| entry.effective_slot().cloned())
    };
    loop {
        if cancel.is_cancelled() || shared.shutdown.is_cancelled() {
            {
                let mut running = shared.works.running.lock().unwrap();
                if let Some(entry) = running.get_mut(task_id) {
                    entry.pending_slot = None;
                }
            }
            shared.works.slot_changed.notify_waiters();
            shared.works.wake.notify_one();
            return Err("等待阶段调度准入时被取消".into());
        }

        // 在拿锁前注册等待者，避免检查冲突与 .await 之间发生广播导致唤醒丢失。
        let notified = shared.works.slot_changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        let acquired = {
            let mut running = shared.works.running.lock().unwrap();
            let released_old = match running.get_mut(task_id) {
                Some(entry) => {
                    let released = entry.slot.take().is_some();
                    entry.pending_slot = Some(new_slot.clone());
                    released
                }
                None => return Ok(None),
            };

            let conflicts_other = running.iter().any(|(other_id, other)| {
                other_id != task_id
                    && other
                        .slot
                        .as_ref()
                        .is_some_and(|s| crate::scheduler::slots_conflict(s, &new_slot))
            });

            if !conflicts_other {
                if let Some(entry) = running.get_mut(task_id) {
                    entry.slot = Some(new_slot.clone());
                    entry.pending_slot = None;
                }
                true
            } else {
                if released_old {
                    // 刚释放了旧槽位，立刻通知其他可能因我们旧槽位而等待的任务。
                    shared.works.slot_changed.notify_waiters();
                }
                false
            }
        };

        if acquired {
            shared.works.slot_changed.notify_waiters();
            shared.works.wake.notify_one();
            return Ok(original_slot);
        }

        tokio::select! {
            _ = notified => {}
            _ = cancel.cancelled() => {}
            _ = shared.shutdown.cancelled() => {}
        }
    }
}

/// 当计划写库校验失败时，通过冲突准入重新获取先前槽位（或无旧槽位时直接释放），
/// 绝不绕过冲突检查直接覆写旧写锁。
pub(crate) async fn reacquire_or_release_slot(
    shared: &Arc<Shared>,
    task_id: &TaskId,
    slot: Option<crate::scheduler::ActiveSlot>,
    cancel: &CancellationToken,
) {
    match slot {
        Some(prev) => {
            if acquire_plan_slot(shared, task_id, prev, cancel)
                .await
                .is_err()
            {
                let mut running = shared.works.running.lock().unwrap();
                if let Some(entry) = running.get_mut(task_id) {
                    entry.slot = None;
                    entry.pending_slot = None;
                }
                shared.works.slot_changed.notify_waiters();
                shared.works.wake.notify_one();
            }
        }
        None => {
            {
                let mut running = shared.works.running.lock().unwrap();
                if let Some(entry) = running.get_mut(task_id) {
                    entry.slot = None;
                    entry.pending_slot = None;
                }
            }
            shared.works.slot_changed.notify_waiters();
            shared.works.wake.notify_one();
        }
    }
}

/// 在 `running` 互斥锁下校验实时槽位是否与已落盘计划一致；若不一致则经冲突准入重新获取。
pub(crate) async fn ensure_live_slot(
    shared: &Arc<Shared>,
    task_id: &TaskId,
    committed_slot: crate::scheduler::ActiveSlot,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let matches_live = {
        let mut running = shared.works.running.lock().unwrap();
        match running.get_mut(task_id) {
            Some(entry) if entry.slot.as_ref() == Some(&committed_slot) => {
                entry.pending_slot = None;
                true
            }
            Some(_) => false,
            None => true,
        }
    };
    if !matches_live {
        acquire_plan_slot(shared, task_id, committed_slot, cancel).await?;
    }
    shared.works.slot_changed.notify_waiters();
    kick(shared);
    Ok(())
}

/// 在启动 harness 或内置任务会话前，以无死锁、修订感知的方式联合获取（可选的）harness 进程配额与
/// 最新计划对应的实时调度槽位，并返回与已获准槽位严格一致的 `PlanRevision` 快照：
/// - 等待 harness 进程配额前先释放旧调度槽位，若槽位冲突则释放刚拿到的 harness 配额再睡，彻底杜绝 AB-BA 死锁；
/// - 每次被计划更新或任务退出唤醒时都会重新读取数据库最新计划并刷新 `pending_slot`，
///   确保在等待期间被改成无冲突计划的审批任务立即启动，不会被过时计划卡住；
/// - 返回的计划快照与实时槽位绑定，运行期间不会被房间主控的异步编辑悄悄削弱冲突保护。
async fn acquire_launch_admission(
    shared: &Arc<Shared>,
    task: &Task,
    need_harness_permit: bool,
    cancel: &CancellationToken,
) -> Result<
    (
        Option<sa_protocol::PlanRevision>,
        Option<tokio::sync::OwnedSemaphorePermit>,
    ),
    String,
> {
    loop {
        if cancel.is_cancelled() || shared.shutdown.is_cancelled() {
            release_slot(shared, &task.id);
            return Err("启动准入等待期间被取消".into());
        }

        // 若需要 harness 进程配额，先确保自己不占着调度槽位（避免与其他等待配额的任务互锁），再等配额。
        let permit = if need_harness_permit {
            match shared.harness_slots.clone().try_acquire_owned() {
                Ok(p) => Some(p),
                Err(_) => {
                    release_slot(shared, &task.id);
                    let slots = shared.harness_slots.clone();
                    let acquired = tokio::select! {
                        _ = cancel.cancelled() => return Err("等待 harness 配额时被取消".into()),
                        _ = shared.shutdown.cancelled() => return Err("服务正在关闭".into()),
                        res = slots.acquire_owned() => res.map_err(|_| "harness 配额已关闭".to_string())?,
                    };
                    Some(acquired)
                }
            }
        } else {
            None
        };

        // 在拿槽位前先注册 slot_changed 监听，再读最新计划：即便在读取 DB 期间主控又改了计划，
        // 唤醒信号也不会丢失，下一轮会立即重载最新修订。
        let notified = shared.works.slot_changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        let engine = shared.engine.clone();
        let tid = task.id.clone();
        let default_ws = shared.settings.fence.root().display().to_string();
        let (plan, ws) = db(move || {
            let plan = engine.latest_plan(&tid)?;
            let ws = engine
                .task_source(&tid)?
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(default_ws);
            Ok((plan, ws))
        })
        .await
        .map_err(|e| e.to_string())?;

        let target_slot =
            crate::scheduler::task_slot_from_plan(&task.room_id, &ws, &task.id, plan.as_ref());

        let acquired = {
            let mut running = shared.works.running.lock().unwrap();
            let released_old = match running.get_mut(&task.id) {
                Some(entry) => {
                    let released = entry.slot.take().is_some();
                    entry.pending_slot = Some(target_slot.clone());
                    released
                }
                None => true,
            };

            let conflicts_other = running.iter().any(|(other_id, other)| {
                other_id != &task.id
                    && other
                        .slot
                        .as_ref()
                        .is_some_and(|s| crate::scheduler::slots_conflict(s, &target_slot))
            });

            if !conflicts_other {
                if let Some(entry) = running.get_mut(&task.id) {
                    entry.slot = Some(target_slot.clone());
                    entry.pending_slot = None;
                }
                true
            } else {
                if released_old {
                    shared.works.slot_changed.notify_waiters();
                }
                false
            }
        };

        if acquired {
            shared.works.slot_changed.notify_waiters();
            shared.works.wake.notify_one();
            return Ok((plan, permit));
        }

        // 发生槽位冲突：在休眠前释放刚拿到的 harness 进程配额，让持有冲突槽位的其他任务能够顺利跑完！
        drop(permit);

        tokio::select! {
            _ = notified => {}
            _ = cancel.cancelled() => {}
            _ = shared.shutdown.cancelled() => {}
        }
    }
}

/// 计划变更通知（供房间主控代改计划或外部调用使用）：
/// 不直接覆写已在运行任务的活跃槽位（运行中任务始终受其启动/阶段快照保护，直到下次阶段切换或运行结束），
/// 仅广播唤醒等待启动准入的任务和排队任务调度器重新读取最新计划。
pub(crate) fn notify_plan_updated(shared: &Arc<Shared>) {
    shared.works.slot_changed.notify_waiters();
    kick(shared);
}

/// 有任务可能要开工了：叫醒调度（没有就先启动它）。
pub(crate) fn kick(shared: &Arc<Shared>) {
    if shared.shutdown.is_cancelled() {
        return;
    }
    let mut scheduler = shared.works.scheduler.lock().unwrap();
    if scheduler.is_none() {
        *scheduler = Some(tokio::spawn(schedule(shared.clone())));
    }
    shared.works.wake.notify_one();
}

async fn schedule(shared: Arc<Shared>) {
    loop {
        tokio::select! {
            _ = shared.works.wake.notified() => {}
            _ = shared.shutdown.cancelled() => return,
        }
        let engine = shared.engine.clone();
        let default_ws = shared.settings.fence.root().display().to_string();
        let open = match db(move || {
            let tasks = engine.tasks_in_state(TaskState::Open)?;
            let mut entries = Vec::with_capacity(tasks.len());
            for task in tasks {
                let plan = engine.latest_plan(&task.id)?;
                let ws = engine
                    .task_source(&task.id)?
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| default_ws.clone());
                let slot = crate::scheduler::task_slot_from_plan(
                    &task.room_id,
                    &ws,
                    &task.id,
                    plan.as_ref(),
                );
                entries.push((task, slot));
            }
            Ok(entries)
        })
        .await
        {
            Ok(open) => open,
            Err(error) => {
                tracing::error!("查不到等着开工的任务：{error}");
                continue;
            }
        };
        if open.is_empty() {
            continue;
        }
        // 今天的额度用完了：排着队的先不开工（开了也是立刻卡住）。看门狗每隔一阵会再叫醒这里。
        let remaining_budget = crate::budget::daily_remaining(&shared).await;
        if remaining_budget.is_some_and(|rem| rem <= 0.0) {
            continue;
        }
        let limits = crate::scheduler::SchedulerLimits {
            room_max_parallel: shared.settings.max_parallel_bots.max(1),
            global_max_parallel: MAX_PARALLEL_RUNS,
            remaining_budget,
        };
        // 在同一把锁里按「房间并行上限 + 全局并行上限 + 预算 + effect/touches 冲突」做准入和占位：
        // 任务结束时也要拿这把锁把自己去掉，再叫醒调度器放行后续排队的任务。
        let mut running = shared.works.running.lock().unwrap();
        let mut active_slots: Vec<crate::scheduler::ActiveSlot> = running
            .values()
            .filter_map(|r| r.effective_slot().cloned())
            .collect();
        for (task, slot) in open {
            if running.len() >= limits.global_max_parallel || shared.shutdown.is_cancelled() {
                break;
            }
            if running.contains_key(&task.id) {
                continue;
            }
            let room_running = running
                .values()
                .filter(|r| r.room_id == task.room_id)
                .count();
            if room_running >= limits.room_max_parallel {
                continue;
            }
            if !crate::scheduler::can_admit_task_slot(&slot, &active_slots, &limits) {
                continue;
            }
            active_slots.push(slot.clone());
            let cancel = shared.shutdown.child_token();
            let (shared, id, token) = (shared.clone(), task.id.clone(), cancel.clone());
            let key = id.clone();
            let task_room_id = task.room_id.clone();
            let handle = tokio::spawn(async move {
                run_task(&shared, task, &token).await;
                shared.works.running.lock().unwrap().remove(&id);
                let was_stopped = shared.works.stopped.lock().unwrap().remove(&id);
                shared.works.halted.lock().unwrap().remove(&id);
                shared.works.pulses.lock().unwrap().remove(&id);
                // 通知所有停在阶段边界等待槽位的运行任务立即重新评估。
                shared.works.slot_changed.notify_waiters();
                // 任务到此为止（不用做了，或者被取消）：独立目录不留。
                // 要在把自己从表里去掉之后再看：之前来的取消指望这里删目录，之后来的取消会自己删。
                let (engine, task_id) = (shared.engine.clone(), id.clone());
                let ended = db(move || engine.get_task(&task_id)).await;
                if let Ok(task) = &ended {
                    // 被人停下或取消（开工前就取消的也算）：这次运行已经收尾、轨迹写完，现在提炼。
                    // 做不下去的（Dropped）在收尾时已经提炼过。
                    if was_stopped && task.state != TaskState::Dropped {
                        crate::distill::spawn(&shared, task);
                    }
                }
                if ended.is_ok_and(|task| {
                    matches!(task.state, TaskState::Dropped | TaskState::Cancelled)
                }) {
                    cleanup(&shared, &id).await;
                }
                // 空出了一个位置（或解除了目录写锁）：叫醒调度器看有没有排着队的。
                shared.works.wake.notify_one();
            });
            running.insert(
                key,
                RunningWork {
                    room_id: task_room_id,
                    cancel,
                    handle,
                    slot: Some(slot),
                    pending_slot: None,
                },
            );
        }
    }
}

/// 服务关闭：等正在跑的任务收尾（它们会被标成「中断」，下次启动接着做）。
pub(crate) async fn shutdown(shared: &Arc<Shared>) {
    let scheduler = shared.works.scheduler.lock().unwrap().take();
    if let Some(scheduler) = scheduler {
        let _ = scheduler.await;
    }
    let handles: Vec<JoinHandle<()>> = {
        let mut running = shared.works.running.lock().unwrap();
        running.drain().map(|(_, entry)| entry.handle).collect()
    };
    for handle in handles {
        let _ = handle.await;
    }
}

/// 看门狗停下一个正在跑的任务。任务变成「卡住了」，`reason` 写在任务卡上。返回是否真的停下了什么。
pub(crate) fn halt(shared: &Shared, id: &TaskId, reason: String) -> bool {
    let running = shared.works.running.lock().unwrap();
    match running.get(id) {
        Some(entry) => {
            shared
                .works
                .halted
                .lock()
                .unwrap()
                .entry(id.clone())
                .or_insert(reason);
            entry.cancel.cancel();
            true
        }
        None => false,
    }
}

/// 正在跑的任务，和每个任务最后一次有动静的时间。
pub(crate) fn pulses(shared: &Shared) -> Vec<(TaskId, i64)> {
    let pulses = shared.works.pulses.lock().unwrap();
    pulses
        .iter()
        .map(|(id, pulse)| (id.clone(), pulse.load(Ordering::Relaxed)))
        .collect()
}

/// 任务没法开工：标成「卡住了」并写明原因。
async fn block(shared: &Arc<Shared>, task_id: &TaskId, reason: String) {
    let (engine, id) = (shared.engine.clone(), task_id.clone());
    if let Err(error) = db(move || engine.move_task(&id, TaskState::Blocked, &reason)).await {
        tracing::warn!(task = %task_id, "任务没能标成卡住：{error}");
    }
}

/// 准备好任务的独立目录：已经有了就接着用，没有就新建。
async fn ensure_workdir(shared: &Arc<Shared>, task_id: &TaskId) -> Result<Workdir, String> {
    let (engine, id) = (shared.engine.clone(), task_id.clone());
    let existing = db(move || engine.task_workdir(&id))
        .await
        .map_err(|e| e.to_string())?;
    if let Some(workdir) = existing {
        check_source(shared, &workdir)?;
        if Path::new(&workdir.path).is_dir() {
            return Ok(workdir);
        }
        return Err(format!(
            "任务的目录 {} 不见了，没法接着做。可以取消这个任务重新开一个。",
            workdir.path
        ));
    }
    // 还没开工的任务也一样：它是在哪个工作目录里开的，就只在那里做。
    let (engine, id) = (shared.engine.clone(), task_id.clone());
    let source = db(move || engine.task_source(&id))
        .await
        .map_err(|e| e.to_string())?;
    if let Some(source) = source {
        check_source_dir(shared, &source)?;
    }
    let settings = &shared.settings;
    let workdir = workdir::provision(settings.fence.root(), &settings.work_dir, task_id).await?;
    let (engine, id, saved) = (shared.engine.clone(), task_id.clone(), workdir.clone());
    db(move || engine.set_task_workdir(&id, Some(&saved)).map(drop))
        .await
        .map_err(|e| e.to_string())?;
    Ok(workdir)
}

/// 任务是从别的工作目录开出来的（服务换了 `--workdir` 重新启动）：不在这里接着做，也不往这里验收。
fn check_source(shared: &Shared, workdir: &Workdir) -> Result<(), String> {
    check_source_dir(shared, &workdir.source)
}

fn check_source_dir(shared: &Shared, source: &str) -> Result<(), String> {
    let real = Path::new(source).canonicalize().ok();
    if real.as_deref() == Some(shared.settings.fence.root()) {
        Ok(())
    } else {
        Err(format!(
            "这个任务是在工作目录 {} 里开的，现在的工作目录是 {}。用原来的工作目录启动服务再继续，或者取消这个任务。",
            source,
            shared.settings.fence.root_display()
        ))
    }
}

/// 跑任务的一次运行，从开工到收尾。
async fn run_task(shared: &Arc<Shared>, task: Task, cancel: &CancellationToken) {
    let engine = shared.engine.clone();
    let (room_id, owner) = (task.room_id.clone(), task.owner_bot_id.clone());
    let bot = db(move || {
        let room = engine.get_room(&room_id)?;
        let Some(owner) = owner else { return Ok(None) };
        Ok(engine
            .list_bots()?
            .into_iter()
            .find(|bot| bot.id == owner && bot.enabled && room.member_bot_ids.contains(&bot.id)))
    })
    .await;
    let bot = match bot {
        Ok(Some(bot)) => bot,
        Ok(None) => {
            let reason = "负责这个任务的 Bot 不在房间里或者停用了。换一个负责人再继续。";
            return block(shared, &task.id, reason.into()).await;
        }
        Err(error) => return block(shared, &task.id, error.to_string()).await,
    };
    let workdir = match ensure_workdir(shared, &task.id).await {
        Ok(workdir) => workdir,
        Err(reason) => return block(shared, &task.id, reason).await,
    };
    let run_base_ref = workdir::head_ref(&workdir).await.ok();
    let fence = match shared.settings.fence.within(Path::new(&workdir.path)) {
        Ok(fence) => fence,
        Err(error) => {
            return block(shared, &task.id, format!("任务目录打不开：{error}")).await;
        }
    };

    let (engine, id, bot_id) = (shared.engine.clone(), task.id.clone(), bot.id.clone());
    let (run, draft, session_id) = match db(move || engine.start_run(&id, &bot_id)).await {
        Ok(started) => started,
        Err(error) => {
            // 多半是开工前被人取消了。
            tracing::info!(task = %task.id, "任务没有开工：{error}");
            return;
        }
    };
    // 登记统一节点（01 第 1.2 节）：指回本次 task_run，并挂接计划中的当前步骤、重做链 retry_of 与运行起始快照。
    let (engine, task_id, room_id, run_id_str, bot_id) = (
        shared.engine.clone(),
        task.id.clone(),
        task.room_id.clone(),
        run.id.to_string(),
        bot.id.clone(),
    );
    let node_meta = db(move || {
        let plan = engine.latest_plan(&task_id)?;
        let initial_step_statuses: HashMap<String, sa_protocol::StepStatus> = plan
            .as_ref()
            .map(|p| p.steps.iter().map(|s| (s.id.clone(), s.status)).collect())
            .unwrap_or_default();
        let prior_nodes = engine.list_task_nodes(&task_id)?;
        let last_unresolved_failure = prior_nodes
            .iter()
            .rev()
            .filter(|n| n.state.is_finished())
            .take_while(|n| n.verdict != Some(sa_protocol::NodeVerdict::Success))
            .find(|n| {
                matches!(n.verdict, Some(sa_protocol::NodeVerdict::Failure))
                    || matches!(
                        n.state,
                        sa_protocol::NodeState::Failed | sa_protocol::NodeState::TimedOut
                    )
            });
        let prior_unresolved_failure = last_unresolved_failure.is_some();
        let saved_checks = engine.list_step_checks(&task_id)?;
        let first_outstanding_check_step = plan.as_ref().and_then(|p| {
            p.steps
                .iter()
                .find(|s| {
                    let current_cmd = crate::observer::extract_executable_check(&s.check);
                    match saved_checks.get(&s.id) {
                        Some((status, saved_cmd)) => {
                            matches!(status.as_str(), "failed" | "pending")
                                || (status == "passed"
                                    && current_cmd.as_deref().is_some_and(|c| c != saved_cmd))
                        }
                        None => false,
                    }
                })
                .map(|s| s.id.clone())
        });
        let step_id = plan
            .as_ref()
            .and_then(|p| {
                p.steps
                    .iter()
                    .find(|s| s.status == sa_protocol::StepStatus::Running)
                    .or_else(|| sa_engine::next_plan_steps(p).into_iter().next())
                    .map(|s| s.id.clone())
            })
            .or(first_outstanding_check_step)
            .or_else(|| {
                // 若此前有失败节点且尚未经后续成功节点消解（含中间夹杂取消/中断的续跑），承接该失败节点的 step_id。
                last_unresolved_failure.and_then(|n| n.step_id.clone())
            });
        // 仅回链到同一步骤的历史节点，或首轮尚未建计划（step_id == None）时的直接前驱失败节点；
        // 绝不把步骤 B 挂到前序步骤 A 的节点上，避免步骤 A 吃掉步骤 B 的重试名额。
        let retry_of = prior_nodes
            .iter()
            .rev()
            .find(|n| n.step_id == step_id && n.state.is_finished())
            .or_else(|| {
                last_unresolved_failure.filter(|n| n.step_id == step_id || n.step_id.is_none())
            })
            .map(|n| n.id.clone());
        let start_cost = engine
            .task_spend(&task_id)
            .map(|s| sa_engine::micros_to_cost(s.total))
            .unwrap_or(0.0);
        // 仅当本轮正在执行主控刚排队的自动重试（或其被重启打断后的续跑）时，才沿用该次重试的 model_tier；
        // 一旦该次重试已成功交付或主控已放弃，模型覆写立即失效，后续退回重做不再沿用旧档位。
        let decisions = engine.list_master_decisions(&task_id)?;
        let last_give_up_idx = decisions
            .iter()
            .rposition(|d| d.action == sa_protocol::MasterActionKind::GiveUp);
        let recent_decisions = match last_give_up_idx {
            Some(i) => &decisions[i + 1..],
            None => &decisions[..],
        };
        let anchor_failed_node_id = {
            let mut cursor = prior_nodes.iter().rev().find(|n| n.state.is_finished());
            let mut found = None;
            let mut hops = 0usize;
            while let Some(cur) = cursor {
                if hops > 8 {
                    break;
                }
                hops += 1;
                if cur.verdict == Some(sa_protocol::NodeVerdict::Success) {
                    break;
                }
                if cur.verdict == Some(sa_protocol::NodeVerdict::Failure)
                    || matches!(
                        cur.state,
                        sa_protocol::NodeState::Failed | sa_protocol::NodeState::TimedOut
                    )
                {
                    found = Some(cur.id.clone());
                    break;
                }
                if cur.state == sa_protocol::NodeState::Interrupted {
                    cursor = cur
                        .retry_of
                        .as_ref()
                        .and_then(|rid| prior_nodes.iter().find(|n| &n.id == rid));
                } else {
                    break;
                }
            }
            found
        };
        let used_tier = anchor_failed_node_id
            .as_ref()
            .and_then(|failed_id| {
                recent_decisions
                    .iter()
                    .rev()
                    .find(|d| {
                        d.action == sa_protocol::MasterActionKind::Retry
                            && d.node_id.as_ref() == Some(failed_id)
                    })
                    .and_then(|d| d.model_tier)
            })
            .unwrap_or(sa_engine::TASK_RUN_TIER);
        let node = engine.create_node(sa_engine::NewNode {
            source_kind: sa_protocol::NodeSourceKind::TaskRun,
            source_id: run_id_str,
            room_id,
            task_id: Some(task_id),
            step_id: step_id.clone(),
            bot_id,
            version_id: String::new(),
            model_tier: Some(used_tier),
            retry_of,
            state: sa_protocol::NodeState::Running,
        })?;
        Ok((
            node.id,
            step_id,
            start_cost,
            initial_step_statuses,
            prior_unresolved_failure,
            (used_tier, node.started_at),
        ))
    })
    .await
    .ok();
    let run_model_tier = node_meta
        .as_ref()
        .map(|(_, _, _, _, _, (tier, _))| *tier)
        .unwrap_or(sa_engine::TASK_RUN_TIER);
    // 用节点登记的开始时间：登记后、走到这里前切了版本，节点也要留在旧规则上。
    let node_started = node_meta
        .as_ref()
        .map_or_else(sa_engine::now_ms, |(.., (_, started))| *started);

    let traces_dir = shared.traces.lock().unwrap().clone();
    let trace = match (node_meta.as_ref(), traces_dir) {
        (Some((nid, step, ..)), Some(dir)) => Some((
            Arc::new(sa_engine::TraceRecorder::new(serde_json::json!({
                "node": nid.to_string(),
                "task": task.id.to_string(),
                "room": task.room_id.to_string(),
                "bot": bot.name,
                "harness": bot.harness.as_str(),
                "tier": serde_json::to_value(run_model_tier).unwrap_or_default(),
                "step": step,
                "session": session_id.to_string(),
            }))),
            dir.join(task.id.as_str()).join(format!("{nid}.jsonl")),
        )),
        _ => None,
    };

    let pulse = Arc::new(AtomicI64::new(sa_engine::now_ms()));
    shared
        .works
        .pulses
        .lock()
        .unwrap()
        .insert(task.id.clone(), pulse.clone());
    let observer = RoomObserver {
        shared: shared.clone(),
        room_id: task.room_id.clone(),
        bot: bot.clone(),
        session_id: session_id.clone(),
        message_id: draft.id.clone(),
        fence: fence.clone(),
        share: None,
        rule_scope: Some(task.id.to_string()),
        steps: Mutex::new(vec![]),
        call_meta: Mutex::new(vec![]),
        saving: tokio::sync::Mutex::new(()),
        // 工作会话里没有「不说话」这回事，字直接显示。
        held: Mutex::new(None),
        pulse: Some(pulse.clone()),
        trace: trace.as_ref().map(|(recorder, _)| recorder.clone()),
    };
    let reported: Arc<Mutex<Option<Report>>> = Arc::default();
    let path = shared
        .settings
        .sessions_dir
        .join(format!("{session_id}.jsonl"));
    let work_max_steps = shared.settings.max_steps * WORK_STEPS_FACTOR;
    let (engine, r) = (shared.engine.clone(), task.room_id.clone());
    let (is_linked, permission) = db(move || {
        let linked = engine.list_links()?.iter().any(|link| link.room_id == r);
        let full = engine.get_room(&r)?.permission == PermissionMode::Full && !linked;
        Ok((
            linked,
            if full {
                PermissionMode::Full
            } else {
                PermissionMode::Ask
            },
        ))
    })
    .await
    .unwrap_or((false, PermissionMode::Ask));
    let end = if bot.harness != Harness::Builtin && crate::sandbox::is_evolution_bot(&bot) {
        TurnEnd::Failed(crate::sandbox::EXTERNAL_HARNESS_REFUSED.into())
    } else if bot.harness != Harness::Builtin {
        // 外部 CLI Harness Bot 负责的任务：先走与房间一致的启动审批闸门，再在独立任务目录中运行真实 CLI Harness。
        let label = bot.harness.label();
        let title = format!("让 {}（{label}）在任务独立目录里动手", bot.name);
        let approval_input = json!({
            "bot": bot.id.as_str(),
            "harness": bot.harness,
            "command": bot.harness_command.trim(),
        });
        observer
            .tool_started(
                "harness-start",
                "harness",
                &title,
                &approval_input.to_string(),
            )
            .await;
        let mut reason = format!(
            "{label} 会自己改文件、执行命令，Myriad 管不到它里面的每一步。它只在任务「{}」的独立目录里干活，改动要你验收后才带回。",
            task.title
        );
        let command = bot.harness_command.trim();
        if !command.is_empty() {
            reason.push_str(&format!("\n启动的命令：{command}"));
        }
        // 等待人工审批期间尚未启动 harness，先释放占用的调度槽位，避免与其他正在跑的任务或后续审批形成互锁。
        release_slot(shared, &task.id);
        let asked = observer.request_approval(ApprovalRequest {
            call_id: "harness-start",
            tool: "harness",
            title: &title,
            reason: &reason,
            input: &approval_input,
        });
        let allowed = tokio::select! {
            allowed = asked => allowed,
            _ = cancel.cancelled() => false,
        };
        if cancel.is_cancelled() {
            observer
                .tool_finished("harness-start", StepEnd::Stopped, "")
                .await;
            TurnEnd::Cancelled
        } else if !allowed {
            observer
                .tool_finished("harness-start", StepEnd::Stopped, "没有批准")
                .await;
            TurnEnd::Failed(format!("你没有批准 {} 在任务里动手", bot.name))
        } else {
            observer
                .tool_finished("harness-start", StepEnd::Ok, "")
                .await;
            match Transcript::open(&path) {
                Err(error) => TurnEnd::Failed(format!("任务的会话记录打不开：{error}")),
                Ok(mut transcript) => {
                    // 联合获取 harness 进程配额与最新计划对应的实时调度槽位（无 AB-BA 死锁，且等待期间修订计划立即重载）。
                    match acquire_launch_admission(shared, &task, true, cancel).await {
                        Err(_) if cancel.is_cancelled() || shared.shutdown.is_cancelled() => {
                            observer.settle_steps().await;
                            TurnEnd::Cancelled
                        }
                        Err(reason) => {
                            observer.settle_steps().await;
                            TurnEnd::Failed(reason)
                        }
                        Ok((launch_plan, _permit)) => {
                            let prior_exists = !transcript.entries().is_empty();
                            let mut inbox = WorkInbox {
                                shared: shared.clone(),
                                task: task.clone(),
                                fresh: !prior_exists,
                                first: true,
                                pinned_plan: Some(launch_plan),
                                reflex: Some(sa_engine::ReflexScope {
                                    room_id: task.room_id.clone(),
                                    bot_id: bot.id.clone(),
                                    session: session_id.to_string(),
                                    started_at: Some(node_started),
                                }),
                                cancel: cancel.clone(),
                            };
                            let inputs = inbox.drain().await;
                            let latest = inputs
                                .iter()
                                .map(|i| i.content.as_str())
                                .collect::<Vec<_>>()
                                .join("\n\n");
                            // 任务续跑时新启动的 CLI 没有上次内存上下文：附带完整任务说明与前轮摘录，避免丢失上下文。
                            let prompt = if prior_exists {
                                let brief = inbox.brief().await;
                                let prior_summary = recent_transcript_excerpt(&transcript);
                                if prior_summary.is_empty() {
                                    format!("{brief}\n\n【本轮继续/新指示】\n{latest}")
                                } else {
                                    format!(
                                        "{brief}\n\n【此前执行摘要】\n{prior_summary}\n\n【本轮继续/新指示】\n{latest}"
                                    )
                                }
                            } else {
                                latest
                            };
                            for input in inputs {
                                let _ = transcript.append(sa_kernel::EntryBody::User {
                                    content: input.content,
                                    message_id: input.message_id,
                                    message_seq: input.message_seq,
                                });
                            }
                            let mcp_servers = shared.mcp_specs();
                            let launch = crate::harness::Launch {
                                harness: bot.harness,
                                command: &bot.harness_command,
                                dir: Path::new(&workdir.path),
                                prompt: &prompt,
                                session: None,
                                permission,
                                mcp_servers: &mcp_servers,
                                acp_pool: None,
                                codex_pool: None,
                                claude_pool: None,
                                acp_scope: None,
                                interactive_approvals: true,
                            };
                            let finished = crate::harness::run(&launch, &observer, cancel).await;
                            if !finished.text.is_empty() {
                                let _ = transcript.append(sa_kernel::EntryBody::Assistant {
                                    content: finished.text,
                                    reasoning: finished.reasoning,
                                    tool_calls: vec![],
                                });
                            }
                            observer.settle_steps().await;
                            finished.end
                        }
                    }
                }
            }
        }
    } else {
        match (
            Transcript::open(&path),
            shared.models.resolve(run_model_tier),
        ) {
            (Err(error), _) => TurnEnd::Failed(format!("任务的会话记录打不开：{error}")),
            (_, Err(reason)) => TurnEnd::Failed(reason),
            (Ok(mut transcript), Ok(model)) => {
                let skills = shared.skills_for(&bot).await;
                let wd_fence = fence.clone();
                let project_docs = tokio::task::spawn_blocking(move || {
                    crate::project_docs::load_project_docs(&wd_fence)
                })
                .await
                .unwrap_or_default();
                let memory_store = if is_linked {
                    None
                } else {
                    shared.memory.lock().unwrap().clone()
                };
                let memory_block = match &memory_store {
                    Some(store) => {
                        let store = store.clone();
                        let bid = bot.id.to_string();
                        tokio::task::spawn_blocking(move || store.prompt_block(&bid))
                            .await
                            .unwrap_or_default()
                    }
                    None => String::new(),
                };
                let mut system_prompt = render_work_prompt(&bot, &fence, &skills.prompt);
                if !project_docs.is_empty() {
                    system_prompt.push_str("\n\n");
                    system_prompt.push_str(&project_docs);
                }
                if !memory_block.is_empty() {
                    system_prompt.push_str("\n\n");
                    system_prompt.push_str(&memory_block);
                }
                let hook_context = sa_tools::HookInvocationContext {
                    room: Some(task.room_id.to_string()),
                    bot: Some(bot.name.clone()),
                    task: Some(task.id.to_string()),
                    node: node_meta.as_ref().map(|(id, ..)| id.to_string()),
                };
                let reflex_scope = sa_engine::ReflexScope {
                    room_id: task.room_id.clone(),
                    bot_id: bot.id.clone(),
                    session: session_id.to_string(),
                    started_at: Some(node_started),
                };
                let plugin_hooks = shared
                    .plugins
                    .hook_runner(fence.root().to_path_buf(), hook_context.clone());
                let hooks = Some(crate::reflex::hooks(
                    shared.clone(),
                    reflex_scope.clone(),
                    plugin_hooks,
                    fence.root().to_path_buf(),
                    hook_context,
                ));
                let config = TurnConfig {
                    model: model.model.clone(),
                    system_prompt,
                    // 任务比一轮对话要走的步数多得多（查、改、验证、推送、交结果）：给三倍。
                    max_steps: work_max_steps,
                    max_tokens: None,
                    thinking: model.thinking,
                    session_id: Some(session_id.to_string()),
                    context_window: Some(model.context_window.unwrap_or_else(|| {
                        model.provider.capabilities(&model.model).context_window as usize
                    })),
                    spill_dir: shared
                        .settings
                        .sessions_dir
                        .parent()
                        .map(|d| d.join("spill")),
                    retry: RetryPolicy::default(),
                    max_truncated_recoveries: shared
                        .max_truncated_recoveries
                        .load(Ordering::Relaxed),
                    hooks,
                };
                let mut ctx = ToolCtx::new(fence.clone());
                ctx.allow_private_network = shared.settings.allow_private_network;
                ctx.artifacts = shared.artifacts.lock().unwrap().clone();
                let mut tools = shared.tools();
                if let Some(tool) = skills.tool {
                    tools.register(tool);
                }
                if let Some(store) = ctx.artifacts.clone() {
                    tools.register(sa_tools::ArtifactReadTool { store });
                }
                if let Some(store) = memory_store {
                    let bid = bot.id.to_string();
                    tools.register(sa_tools::MemoryListTool {
                        store: store.clone(),
                        bot_id: bid.clone(),
                    });
                    tools.register(sa_tools::MemoryReadTool {
                        store: store.clone(),
                        bot_id: bid.clone(),
                    });
                    tools.register(sa_tools::MemoryWriteTool {
                        store,
                        bot_id: bid,
                        require_approval: false,
                    });
                }
                let bg_scope = format!("task:{}", task.id);
                tools.register(sa_tools::BgShellStartTool {
                    manager: shared.bg_shell.clone(),
                    scope: bg_scope.clone(),
                });
                tools.register(sa_tools::BgShellOutputTool {
                    manager: shared.bg_shell.clone(),
                    scope: bg_scope.clone(),
                });
                tools.register(sa_tools::BgShellKillTool {
                    manager: shared.bg_shell.clone(),
                    scope: bg_scope,
                });
                tools.register(ReportTool {
                    reported: reported.clone(),
                });
                tools.register(crate::reflex::ReflexTool {
                    engine: shared.engine.clone(),
                    bot: bot.clone(),
                    scope: reflex_scope.clone(),
                    transcript: shared
                        .settings
                        .sessions_dir
                        .join(format!("{session_id}.jsonl")),
                });
                tools.register(crate::plan::PlanUpdateTool {
                    shared: shared.clone(),
                    room_id: task.room_id.clone(),
                    default_task_id: Some(task.id.clone()),
                    progress_only: false,
                });
                tools.register(AgentTool {
                    shared: shared.clone(),
                    room_id: task.room_id.clone(),
                    bot_id: bot.id.clone(),
                    session_id: session_id.clone(),
                    task_id: Some(task.id.clone()),
                    pulse: Some(pulse.clone()),
                });
                // 推送和开 PR 只对有分支的任务（工作目录是 git 仓库）有意义。
                if workdir.branch.is_some() {
                    let delivery = Delivery {
                        shared: shared.clone(),
                        task: task.clone(),
                        run_id: run.id.clone(),
                        workdir: workdir.clone(),
                    };
                    tools.register(GitPushTool(delivery.clone()));
                    if shared.settings.github.is_some() {
                        tools.register(OpenPrTool(delivery));
                    }
                }
                // 进化 Bot 换成写死的那几个工具，只多交结果用的 report 和记步骤进度的 plan_update。
                if crate::sandbox::is_evolution_bot(&bot) {
                    tools = crate::sandbox::evolution_tools(shared, &bot, true);
                    tools.register(ReportTool {
                        reported: reported.clone(),
                    });
                    tools.register(crate::plan::PlanUpdateTool {
                        shared: shared.clone(),
                        room_id: task.room_id.clone(),
                        default_task_id: Some(task.id.clone()),
                        progress_only: true,
                    });
                }
                match acquire_launch_admission(shared, &task, false, cancel).await {
                    Ok((launch_plan, _)) => {
                        let mut inbox = WorkInbox {
                            shared: shared.clone(),
                            task: task.clone(),
                            fresh: transcript.entries().is_empty(),
                            first: true,
                            pinned_plan: Some(launch_plan),
                            reflex: Some(reflex_scope.clone()),
                            cancel: cancel.clone(),
                        };
                        let provider = crate::budget::guard(
                            shared,
                            model.provider.clone(),
                            Some(task.id.clone()),
                        );
                        let outcome = run_turn(
                            &mut transcript,
                            provider.as_ref(),
                            &tools,
                            &ctx,
                            &config,
                            &mut inbox,
                            &observer,
                            cancel,
                        )
                        .await;
                        observer.settle_steps().await;
                        crate::reflex::end_turn(&shared.engine, &reflex_scope).await;
                        outcome.end
                    }
                    Err(_) if cancel.is_cancelled() || shared.shutdown.is_cancelled() => {
                        observer.settle_steps().await;
                        TurnEnd::Cancelled
                    }
                    Err(reason) => {
                        observer.settle_steps().await;
                        TurnEnd::Failed(reason)
                    }
                }
            }
        }
    };

    let mut stopped = shared.works.stopped.lock().unwrap().contains(&task.id);
    let mut halted = shared.works.halted.lock().unwrap().get(&task.id).cloned();
    let (mut message_state, mut error, error_source) = match &end {
        TurnEnd::Completed => (
            MessageState::Complete,
            None,
            crate::observer::TerminalErrorSource::Unknown,
        ),
        TurnEnd::Cancelled if stopped || halted.is_some() || !shared.shutdown.is_cancelled() => (
            MessageState::Cancelled,
            None,
            crate::observer::TerminalErrorSource::Unknown,
        ),
        TurnEnd::Cancelled => (
            MessageState::Interrupted,
            None,
            crate::observer::TerminalErrorSource::Unknown,
        ),
        TurnEnd::Truncated => (
            MessageState::Failed,
            Some("回复太长，到了模型单次输出的上限，后面被截断了。".to_string()),
            crate::observer::TerminalErrorSource::ModelOrHarness,
        ),
        TurnEnd::MaxSteps => (
            MessageState::Failed,
            Some(format!(
                "连续调用了 {} 次模型还没做完，先停在这里。可以让它继续，或者把任务拆小一点。",
                work_max_steps
            )),
            crate::observer::TerminalErrorSource::Unknown,
        ),
        TurnEnd::ContextLimit => (
            MessageState::Failed,
            Some("任务的对话太长，已经放不进模型的上下文窗口。".to_string()),
            crate::observer::TerminalErrorSource::ModelOrHarness,
        ),
        TurnEnd::Failed(reason) => {
            let source = if reason.starts_with("Stop 钩子验证未通过：") {
                crate::observer::TerminalErrorSource::VerificationHook
            } else if reason.starts_with("你没有批准 ")
                || reason.starts_with("任务的会话记录打不开：")
            {
                crate::observer::TerminalErrorSource::Unknown
            } else {
                crate::observer::TerminalErrorSource::ModelOrHarness
            };
            (MessageState::Failed, Some(reason.clone()), source)
        }
    };
    // 不管怎么结束的，目录里的改动都记下来：下一次运行、验收都从这里接着。
    let (artifacts, full_cumulative_files) =
        match workdir::commit_and_diff(&workdir, &task.title).await {
            Ok(files) => {
                let all_paths: Vec<String> = files.iter().map(|(path, _)| path.clone()).collect();
                let mut artifacts = vec![];
                if let Some(branch) = &workdir.branch {
                    artifacts.push((ArtifactKind::Branch, branch.clone(), "任务分支".to_string()));
                }
                let extra = files.len().saturating_sub(MAX_FILE_ARTIFACTS);
                artifacts.extend(
                    files
                        .into_iter()
                        .take(MAX_FILE_ARTIFACTS)
                        .map(|(path, label)| (ArtifactKind::File, path, label)),
                );
                if extra > 0 {
                    tracing::info!(task = %task.id, "还有 {extra} 个改动的文件没有列进交付物");
                }
                (Some(artifacts), all_paths)
            }
            Err(error) => {
                tracing::warn!(task = %task.id, "改动没能记下来：{error}");
                (None, vec![])
            }
        };
    // 观察器范围检查只看本次运行相对起点的完整改动列表（不截断、不继承前序运行的旧改动）。
    let run_changed_files = match run_base_ref.as_deref() {
        Some(base) => workdir::changed_files_since(&workdir, base)
            .await
            .unwrap_or(full_cumulative_files),
        None => full_cumulative_files,
    };

    // 拉取本轮实际执行步骤的范围（touches）与可执行验收命令（check），用于客观检查与范围检查。
    let (obs_touches, acceptance_checks, check_slot, end_cost) =
        if let Some((_, ref node_step_id, _, ref initial_statuses, prior_unresolved_failure, _)) =
            node_meta
        {
            let (engine, task_id, room_id, step_id, init) = (
                shared.engine.clone(),
                task.id.clone(),
                task.room_id.clone(),
                node_step_id.clone(),
                initial_statuses.clone(),
            );
            let default_ws = shared.settings.fence.root().display().to_string();
            db(move || {
                let plan = engine.latest_plan(&task_id)?;
                let saved_checks = engine.list_step_checks(&task_id)?;
                let ws = engine
                    .task_source(&task_id)?
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(default_ws);
                let (touches, checks, slot) = plan
                    .map(|p| {
                        let (touches, checks) = resolve_run_step_scope_and_checks(
                            &p,
                            step_id.as_deref(),
                            &init,
                            &saved_checks,
                            prior_unresolved_failure,
                        );
                        let slot = (!checks.is_empty())
                            .then(|| check_slot_from_groups(&room_id, &ws, &task_id, &p, &checks));
                        (touches, checks, slot)
                    })
                    .unwrap_or_default();
                let spend = engine
                    .task_spend(&task_id)
                    .map(|s| sa_engine::micros_to_cost(s.total))
                    .unwrap_or(0.0);
                Ok((touches, checks, slot, spend))
            })
            .await
            .unwrap_or_default()
        } else {
            (vec![], vec![], None, 0.0)
        };

    // 决定是否应当执行步骤的客观验收命令：仅在正常完结（或已交 Done 结果）且未被停止时执行。
    let reported_snapshot = reported.lock().unwrap().clone();
    let should_run_checks = !stopped
        && !shared.shutdown.is_cancelled()
        && !acceptance_checks.is_empty()
        && match message_state {
            MessageState::Complete => reported_snapshot
                .as_ref()
                .is_none_or(|r| r.status == ReportStatus::Done),
            MessageState::Interrupted | MessageState::Cancelled => false,
            _ => reported_snapshot
                .as_ref()
                .is_some_and(|r| r.status == ReportStatus::Done),
        };
    let (acceptance_run, step_check_updates, mut card_checks) = if should_run_checks {
        run_acceptance_checks(
            shared,
            &task.id,
            check_slot.as_ref(),
            &observer,
            &fence,
            cancel.clone(),
            &acceptance_checks,
        )
        .await
    } else {
        (None, vec![], vec![])
    };
    // 若在验收命令审批或槽位准入等待期间收到停止/看门狗/关闭信号，必须按取消或中断收尾，
    // 绝不允许绕过未执行的验收命令直接进入 Review。
    if matches!(acceptance_run, Some(AcceptanceRun::Cancelled)) {
        stopped = stopped || shared.works.stopped.lock().unwrap().contains(&task.id);
        halted = halted.or_else(|| shared.works.halted.lock().unwrap().get(&task.id).cloned());
        message_state = if stopped || halted.is_some() || !shared.shutdown.is_cancelled() {
            MessageState::Cancelled
        } else {
            MessageState::Interrupted
        };
        error = None;
    }

    let (engine, id, failure) = (shared.engine.clone(), draft.id.clone(), error.clone());
    let said = match db(move || engine.finish_message(&id, message_state, failure)).await {
        Ok(message) => message.content,
        Err(error) => {
            tracing::error!(task = %task.id, "运行过程没写进去：{error}");
            String::new()
        }
    };

    let mut outcome = match message_state {
        MessageState::Complete => {
            // 没有调用 report 就结束了：把它最后说的话当结果，交给人验收。
            let report = reported.lock().unwrap().take().unwrap_or_else(|| Report {
                status: ReportStatus::Done,
                summary: if said.trim().is_empty() {
                    "（没有写结果说明）".into()
                } else {
                    said.trim().to_string()
                },
            });
            delivered(report, artifacts)
        }
        MessageState::Interrupted => RunOutcome {
            state: RunState::Interrupted,
            report: None,
            error: None,
            task_state: Some(TaskState::Open),
            note: "上一次运行被中断了，会接着做".into(),
            artifacts,
        },
        MessageState::Cancelled => RunOutcome {
            state: RunState::Cancelled,
            report: None,
            error: None,
            task_state: Some(TaskState::Blocked),
            // 人点的停止优先：看门狗和人同时停它时，按人停的算。
            note: halted
                .as_ref()
                .filter(|_| !stopped)
                .cloned()
                .unwrap_or_else(|| STOPPED_NOTE.into()),
            artifacts,
        },
        _ => match reported.lock().unwrap().take() {
            // 结果已经交了，只是收尾那句话没说成（比如正好花到了上限）：按交的结果算。
            Some(report) => delivered(report, artifacts),
            None => RunOutcome {
                state: RunState::Failed,
                report: None,
                error: error.clone(),
                task_state: Some(TaskState::Blocked),
                note: error.unwrap_or_default(),
                artifacts,
            },
        },
    };

    // 在提交 finish_run 之前先算完观察器结论，并在同一数据库事务里原子提交 run + node + 签名。
    let mut node_finish = if let Some((node_id, node_step_id, start_cost, _, _, _)) = node_meta {
        let node_cost = (end_cost - start_cost).max(0.0);
        let mut tool_calls = observer.observed_tool_calls();
        let mut check_outcome = None;
        let mut acceptance_denied = false;
        let mut denied_command = None;
        match acceptance_run {
            Some(AcceptanceRun::Outcome(c)) => check_outcome = Some(c),
            Some(AcceptanceRun::Denied { command }) => {
                acceptance_denied = true;
                denied_command = Some(command.clone());
                tool_calls.push(crate::observer::ObservedToolCall {
                    tool: "shell".into(),
                    input_key: crate::observer::canonical_arg_fingerprint(&format!(
                        r#"{{"command":{}}}"#,
                        serde_json::to_string(&command).unwrap_or_default()
                    )),
                    command,
                    state: sa_protocol::StepState::Denied,
                    output: "未获批准执行步骤验收命令".into(),
                    made_progress: false,
                });
            }
            Some(AcceptanceRun::Cancelled) | None => {}
        }
        let check_failed = check_outcome
            .as_ref()
            .is_some_and(|c| c.timed_out || c.exit_code.is_some_and(|code| code != 0));
        let mut obs_input = crate::observer::ObservationInput {
            run_state: Some(outcome.state),
            report_status: outcome.report.as_ref().map(|r| r.status),
            error: outcome.error.clone(),
            error_source,
            halt_reason: halted.filter(|_| !stopped),
            user_reject_note: None,
            check: check_outcome,
            touches: obs_touches,
            changed_files: run_changed_files,
            tool_calls,
            plugin_judgements: vec![],
        };
        let mut obs = crate::observer::observe(&obs_input);
        // 4. 观察器插件：拿到客观结论后再评审，只能补充意见和签名。
        if !stopped && !cancel.is_cancelled() && !shared.plugins.registry().observers().is_empty() {
            let (engine, task_id, title) =
                (shared.engine.clone(), task.id.clone(), task.title.clone());
            let goal = db(move || {
                let plan = engine.latest_plan(&task_id)?;
                Ok(plan
                    .and_then(|p| {
                        p.steps
                            .into_iter()
                            .find(|s| Some(&s.id) == node_step_id.as_ref())
                    })
                    .map(|s| s.goal)
                    .filter(|g| !g.trim().is_empty()))
            })
            .await
            .ok()
            .flatten()
            .unwrap_or(title);
            let mut params =
                crate::observer::judge_params(&node_id.to_string(), goal, &obs_input, &obs);
            if acceptance_denied {
                params.check = denied_command;
                params.objective.verdict = sa_protocol::plugin::ObserverVerdict::Failure;
            }
            let judged = shared.plugins.judge(params, cancel.clone()).await;
            if let Some((recorder, _)) = &trace {
                for (plugin, result) in &judged {
                    recorder.push(
                        "observer",
                        serde_json::json!({ "plugin": plugin, "result": result }),
                    );
                }
            }
            if !judged.is_empty() {
                obs_input.plugin_judgements = judged
                    .into_iter()
                    .map(|(plugin, result)| crate::observer::judgement_from_plugin(&plugin, result))
                    .collect();
                obs = crate::observer::observe(&obs_input);
            }
        }
        // 客观验收命令失败或被拒时，不允许任务以成功态混进验收，统一按失败落盘。
        if (check_failed || acceptance_denied) && outcome.state == RunState::Succeeded {
            outcome.state = RunState::Failed;
            outcome.report = None;
            outcome.error = Some(obs.note.clone());
            outcome.task_state = Some(TaskState::Blocked);
            outcome.note = obs.note.clone();
        }
        let reported_blocked = outcome
            .report
            .as_ref()
            .is_some_and(|r| r.status == ReportStatus::Blocked);
        let node_state = match outcome.state {
            // Bot 主动汇报 blocked 时，虽然消息本身发出来了，但该节点客观执行失败，应按 Failed 落盘并进入主控恢复回路。
            RunState::Succeeded if reported_blocked => sa_protocol::NodeState::Failed,
            RunState::Succeeded => sa_protocol::NodeState::Succeeded,
            RunState::Failed => {
                if obs
                    .signatures
                    .iter()
                    .any(|s| s.code == sa_protocol::FailureCode::Timeout)
                {
                    sa_protocol::NodeState::TimedOut
                } else {
                    sa_protocol::NodeState::Failed
                }
            }
            RunState::Cancelled => sa_protocol::NodeState::Cancelled,
            RunState::Interrupted => sa_protocol::NodeState::Interrupted,
            RunState::Running => sa_protocol::NodeState::Failed,
        };
        let final_verdict = if acceptance_denied {
            sa_protocol::NodeVerdict::Failure
        } else {
            obs.verdict
        };
        Some((
            node_id,
            sa_engine::NodeFinish {
                state: node_state,
                verdict: final_verdict,
                verdict_note: obs.note,
                signatures: obs.signatures,
                cost: node_cost,
                trajectory_path: String::new(),
            },
        ))
    } else {
        None
    };

    if let Some((nid, finish)) = node_finish.as_mut() {
        if !shared
            .plugins
            .registry()
            .hooks_for_event(sa_protocol::plugin::HookEvent::NodeEnd)
            .is_empty()
        {
            let already_cancelled = cancel.is_cancelled()
                || matches!(outcome.state, RunState::Cancelled | RunState::Interrupted);
            // 节点结束前（比如等评审插件时）收到停止：先对账成取消再通知订阅者，免得通知和落盘不一致。
            if already_cancelled
                && !matches!(outcome.state, RunState::Cancelled | RunState::Interrupted)
            {
                reconcile_late_cancel(
                    shared,
                    &task.id,
                    &mut stopped,
                    &mut outcome,
                    Some(&mut *finish),
                );
            }
            let params = sa_protocol::plugin::HookRunParams {
                event: sa_protocol::plugin::HookEvent::NodeEnd,
                room: Some(task.room_id.to_string()),
                bot: Some(bot.name.clone()),
                task: Some(task.id.to_string()),
                node: Some(nid.to_string()),
                tool: None,
                input: None,
                output: Some(serde_json::json!({
                    "state": finish.state,
                    "verdict": finish.verdict,
                    "note": finish.verdict_note,
                })),
            };
            if already_cancelled {
                // 节点在派发 node_end 前已处于取消/中断态：用仅通知模式按 priority 通知全部订阅者
                //（绝不因某个订阅者返回 block 而跳过后续清理订阅者），并通过定时触发取消令牌
                // 让传输层在截止时真正发出 `$/cancel` 并清理挂起请求，而不直接 drop 未取消的 RPC。
                if !shared.shutdown.is_cancelled() {
                    let notify_token = shared.shutdown.child_token();
                    let deadline_token = notify_token.clone();
                    let deadline_task = tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                        deadline_token.cancel();
                    });
                    let _ = shared
                        .plugins
                        .notify_hooks_with_workdir(params, Some(fence.root()), notify_token.clone())
                        .await;
                    deadline_task.abort();
                }
            } else {
                let hook_outcome = shared
                    .plugins
                    .run_hooks_with_workdir(params, Some(fence.root()), cancel.clone())
                    .await;
                if cancel.is_cancelled()
                    || shared.works.stopped.lock().unwrap().contains(&task.id)
                    || shared.works.halted.lock().unwrap().contains_key(&task.id)
                {
                    reconcile_late_cancel(
                        shared,
                        &task.id,
                        &mut stopped,
                        &mut outcome,
                        Some(finish),
                    );
                } else {
                    match hook_outcome {
                        Ok(hook_res) => {
                            if let Some((recorder, _)) = &trace {
                                recorder.push(
                                    "hook",
                                    serde_json::json!({
                                        "event": "node_end",
                                        "decision": hook_res.decision,
                                        "message": hook_res.message,
                                    }),
                                );
                            }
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
                                        if !finish.verdict_note.is_empty() {
                                            finish.verdict_note.push('\n');
                                        }
                                        finish.verdict_note.push_str(&format!("[钩子附注] {note}"));
                                    }
                                }
                                sa_protocol::plugin::HookDecision::Block => {
                                    let reason = msg.unwrap_or("node_end 钩子要求继续补充检查");
                                    let line =
                                        format!("{} {reason}", sa_engine::NODE_END_VETO_PREFIX);
                                    if !finish.verdict_note.is_empty() {
                                        finish.verdict_note.push('\n');
                                    }
                                    finish.verdict_note.push_str(&line);
                                    if outcome.task_state == Some(TaskState::Waiting) {
                                        // Worker 通过 needs_input 向用户提问：保留 Waiting 与原问题，
                                        // 同时附上钩子反馈让用户一并看到，不抹掉提问也不误入失败重试分支。
                                        if let Some(report) = outcome.report.as_mut() {
                                            if !report.summary.is_empty() {
                                                report.summary.push_str("\n\n");
                                            }
                                            report.summary.push_str(&line);
                                        }
                                    } else if matches!(
                                        outcome.task_state,
                                        Some(TaskState::Review | TaskState::Dropped)
                                    ) {
                                        outcome.state = RunState::Failed;
                                        outcome.report = None;
                                        outcome.error = Some(line.clone());
                                        outcome.task_state = Some(TaskState::Blocked);
                                        outcome.note = line;
                                        finish.state = sa_protocol::NodeState::Failed;
                                        finish.verdict = sa_protocol::NodeVerdict::Failure;
                                    }
                                }
                            }
                        }
                        Err(err) => {
                            tracing::warn!(task = %task.id, "node_end 钩子出错（放行主流程）：{err}");
                        }
                    }
                }
            }
        }
    }

    // 即使在 NodeEnd 之后（例如快照 diff 之前）收到了停止/看门狗/关闭信号，也必须在落盘前重新对账取消态。
    if !matches!(outcome.state, RunState::Cancelled | RunState::Interrupted)
        && (cancel.is_cancelled()
            || shared.works.stopped.lock().unwrap().contains(&task.id)
            || shared.works.halted.lock().unwrap().contains_key(&task.id))
    {
        reconcile_late_cancel(
            shared,
            &task.id,
            &mut stopped,
            &mut outcome,
            node_finish.as_mut().map(|(_, finish)| finish),
        );
    }

    // 仅对客观失败或超时的节点触发主控决策回路；用户手动停止或看门狗熔断（Cancelled）不自动重试。
    let failed_node_for_master = node_finish.as_ref().and_then(|(nid, finish)| {
        if !stopped
            && !shared.shutdown.is_cancelled()
            && finish.verdict == sa_protocol::NodeVerdict::Failure
            && matches!(
                finish.state,
                sa_protocol::NodeState::Failed | sa_protocol::NodeState::TimedOut
            )
        {
            Some(nid.clone())
        } else {
            None
        }
    });

    // 同时收集本轮 Bot 自己跑过的测试/构建/检查类 shell 工具调用，补充进结果卡检查列表。
    let observed_calls_for_card = observer.observed_tool_calls();
    collect_observed_shell_checks(&observed_calls_for_card, &mut card_checks);

    // 任务即将进入 Review 时，为本次交付固化受体积约束的逐文件 Diff 快照，确保历史结果卡和验收清理后仍可原样查看。
    let mut file_diffs = if outcome.task_state == Some(TaskState::Review) {
        let paths: Vec<String> = outcome
            .artifacts
            .as_ref()
            .map(|items| {
                items
                    .iter()
                    .filter(|(kind, _, _)| *kind == ArtifactKind::File)
                    .map(|(_, path, _)| path.clone())
                    .collect()
            })
            .unwrap_or_default();
        if paths.is_empty() {
            HashMap::new()
        } else {
            workdir::snapshot_file_diffs(&workdir, &paths).await
        }
    } else {
        HashMap::new()
    };

    if let (Some((recorder, path)), Some((_, finish))) = (trace.as_ref(), node_finish.as_mut()) {
        recorder.settle();
        recorder.push(
            "verdict",
            serde_json::json!({
                "state": finish.state,
                "verdict": finish.verdict,
                "note": finish.verdict_note,
                "signatures": finish.signatures,
            }),
        );
        recorder.push(
            "footer",
            serde_json::json!({
                "ended_at": sa_engine::now_ms(),
                "cost": finish.cost,
                "run_state": format!("{:?}", outcome.state),
            }),
        );
        let (recorder, target) = (recorder.clone(), path.clone());
        match tokio::task::spawn_blocking(move || recorder.write(&target)).await {
            Ok(Ok(())) => finish.trajectory_path = path.display().to_string(),
            Ok(Err(error)) => tracing::warn!(task = %task.id, "轨迹没写成：{error}"),
            Err(error) => tracing::warn!(task = %task.id, "轨迹没写成：{error}"),
        }
    }

    // 提交前最后一次检查：若在快照 diff 期间收到停止/看门狗/关机信号，同样对账为取消/中断，不交付进 Review。
    if !matches!(outcome.state, RunState::Cancelled | RunState::Interrupted)
        && (cancel.is_cancelled()
            || shared.works.stopped.lock().unwrap().contains(&task.id)
            || shared.works.halted.lock().unwrap().contains_key(&task.id))
    {
        reconcile_late_cancel(
            shared,
            &task.id,
            &mut stopped,
            &mut outcome,
            node_finish.as_mut().map(|(_, finish)| finish),
        );
        file_diffs.clear();
        // 轨迹在这之前已经写好：补一条对账后的结论，以它为准。
        if let Some((_, finish)) = node_finish
            .as_ref()
            .filter(|(_, f)| !f.trajectory_path.is_empty())
        {
            let fields = serde_json::json!({
                "state": finish.state,
                "verdict": finish.verdict,
                "note": finish.verdict_note,
                "signatures": finish.signatures,
            });
            if let Err(error) = sa_engine::append_trace(
                std::path::Path::new(&finish.trajectory_path),
                "verdict",
                fields,
            ) {
                tracing::warn!(task = %task.id, "轨迹没补上：{error}");
            }
        }
    }

    let outcome_was_dropped = outcome.task_state == Some(TaskState::Dropped);
    // 重新依据最终状态决定是否触发主控失败重试（避免快照阶段晚到取消触发误重试）。
    let failed_node_for_master = failed_node_for_master.filter(|_| {
        !stopped
            && !shared.shutdown.is_cancelled()
            && !matches!(outcome.state, RunState::Cancelled | RunState::Interrupted)
    });

    let scored_node = node_finish
        .as_ref()
        .filter(|_| {
            !stopped && !matches!(outcome.state, RunState::Cancelled | RunState::Interrupted)
        })
        .map(|(nid, _)| nid.clone());
    let (engine, run_id) = (shared.engine.clone(), run.id.clone());
    let currency = if shared.settings.budget.currency.trim().is_empty() {
        sa_engine::DEFAULT_CURRENCY.to_string()
    } else {
        shared.settings.budget.currency.clone()
    };
    match db(move || {
        engine.finish_run_with_delivery(
            &run_id,
            outcome,
            node_finish,
            &step_check_updates,
            &card_checks,
            &file_diffs,
            &currency,
        )
    })
    .await
    {
        Ok(committed_task) => {
            if outcome_was_dropped && committed_task.state == TaskState::Dropped {
                crate::distill::spawn(shared, &committed_task);
                dispatch_task_end_hook(
                    shared,
                    &committed_task,
                    Some(bot.name.clone()),
                    Some(fence.root()),
                )
                .await;
            }
            if let Some(nid) = scored_node {
                crate::master::score_experience(shared, nid).await;
            }
            verify_antibodies(shared, &task.id).await;
            if let Some(nid) = failed_node_for_master {
                let engine = shared.engine.clone();
                if let Ok(failed_node) = db(move || engine.get_node(&nid)).await {
                    crate::master::handle_failed_task_node(
                        shared,
                        &task.id,
                        &failed_node,
                        run_model_tier,
                    )
                    .await;
                }
            }
        }
        Err(error) => {
            tracing::error!(task = %task.id, "运行结果没记上：{error}");
        }
    }
}

/// 节点结束后把新起草的失败免疫规则拿历史轨迹回放验证，结果写进任务轨迹。
async fn verify_antibodies(shared: &Shared, task_id: &TaskId) {
    if !shared.learning.load(Ordering::Relaxed) {
        return;
    }
    let engine = shared.engine.clone();
    let checks = match db(move || engine.verify_antibodies()).await {
        Ok(checks) => checks,
        Err(error) => {
            tracing::warn!(task = %task_id, "抗体回放验证没跑成：{error}");
            return;
        }
    };
    for check in checks {
        shared.engine.append_task_trace(
            task_id,
            "antibody",
            serde_json::json!({
                "reflex": check.reflex_id,
                "failures": check.failures,
                "caught": check.caught,
                "baseline": check.baseline,
                "false_alarms": check.false_alarms,
                "passed": check.passed,
                "experience": check.experience,
            }),
        );
    }
}

/// 若在主轮次结束后的收尾阶段（如 `NodeEnd` 钩子或 diff 快照期间）收到停止/看门狗/关机信号，
/// 统一在落盘前将 `outcome` 与 `node_finish` 重新对账为 `Cancelled` / `Interrupted`，绝不交付进 `Review`。
fn reconcile_late_cancel(
    shared: &Shared,
    task_id: &TaskId,
    stopped: &mut bool,
    outcome: &mut RunOutcome,
    node_finish: Option<&mut sa_engine::NodeFinish>,
) {
    *stopped = *stopped || shared.works.stopped.lock().unwrap().contains(task_id);
    let latest_halted = shared.works.halted.lock().unwrap().get(task_id).cloned();
    if *stopped || latest_halted.is_some() || !shared.shutdown.is_cancelled() {
        let note = latest_halted
            .as_ref()
            .filter(|_| !*stopped)
            .cloned()
            .unwrap_or_else(|| STOPPED_NOTE.into());
        outcome.state = RunState::Cancelled;
        outcome.report = None;
        outcome.error = None;
        outcome.task_state = Some(TaskState::Blocked);
        outcome.note = note.clone();
        if let Some(finish) = node_finish {
            finish.state = sa_protocol::NodeState::Cancelled;
            finish.verdict = sa_protocol::NodeVerdict::Failure;
            finish.verdict_note = note;
        }
    } else {
        let note = "上一次运行被中断了，会接着做".to_string();
        outcome.state = RunState::Interrupted;
        outcome.report = None;
        outcome.error = None;
        outcome.task_state = Some(TaskState::Open);
        outcome.note = note.clone();
        if let Some(finish) = node_finish {
            finish.state = sa_protocol::NodeState::Interrupted;
            finish.verdict = sa_protocol::NodeVerdict::Partial;
            finish.verdict_note = note;
        }
    }
}

/// 在任务**真正提交进入终态**（`Done` 验收通过 / `Cancelled` 已取消 / `Dropped` 不需要做）后
/// 统一派发 `HookEvent::TaskEnd`，保证每个任务最多触发一次且不会因交付卡重发而提前重复触发。
/// 若钩子返回 `Annotate` 或 `Block` 附带提示信息，则落盘到任务动态时间线，不静默丢弃。
async fn dispatch_task_end_hook(
    shared: &Arc<Shared>,
    task: &Task,
    bot: Option<String>,
    workdir: Option<&Path>,
) {
    if shared
        .plugins
        .registry()
        .hooks_for_event(sa_protocol::plugin::HookEvent::TaskEnd)
        .is_empty()
    {
        return;
    }
    let params = sa_protocol::plugin::HookRunParams {
        event: sa_protocol::plugin::HookEvent::TaskEnd,
        room: Some(task.room_id.to_string()),
        bot,
        task: Some(task.id.to_string()),
        node: None,
        tool: None,
        input: None,
        output: Some(serde_json::json!({
            "state": task.state,
            "title": task.title,
            "note": task.note,
        })),
    };
    let res = match shared
        .plugins
        .run_hooks_with_workdir(params, workdir, shared.shutdown.clone())
        .await
    {
        Ok(res) => res,
        Err(err) => {
            tracing::warn!(task = %task.id, "task_end 钩子出错（忽略继续）：{err}");
            return;
        }
    };
    let msg = res
        .message
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let note_line: Option<String> = match res.decision {
        sa_protocol::plugin::HookDecision::Allow | sa_protocol::plugin::HookDecision::Other => None,
        sa_protocol::plugin::HookDecision::Annotate => {
            msg.map(|m| format!("任务结束钩子附注：{m}"))
        }
        sa_protocol::plugin::HookDecision::Block => Some(format!(
            "任务结束钩子提示（任务已进入终态，需关注后续事项）：{}",
            msg.unwrap_or("钩子要求继续跟进")
        )),
    };
    if let Some(said) = note_line {
        let (engine, task_clone) = (shared.engine.clone(), task.clone());
        let _ = db(move || engine.note_task(&task_clone, &said)).await;
    }
}

/// 同一轮内共用相同可执行验收命令的步骤分组：每条命令只审批并执行一次，结果回填给同组所有步骤。
struct CheckGroup {
    command: String,
    timeout_secs: u64,
    step_ids: Vec<String>,
}

/// 推算本次运行所涉及计划步骤的范围（touches）与去重分组后的可执行验收命令。
/// - 验收命令选择：包含本轮新推进的步骤、先前持久化为 `failed`/`pending` 的步骤、验收命令被 `plan_update` 改写过的 `Done` 步骤，
///   以及上次失败后从未跑过检查的 `Done` 步骤；仅当「上次已 `passed` 且命令原文一致且本轮未推进」时跳过重放。
/// - 范围检查合并「本轮执行步骤 ∪ 本轮待修复/复验步骤」的 `touches`；只要其中任一步未限制 `touches`，就不强行报超范围。
fn resolve_run_step_scope_and_checks(
    plan: &sa_protocol::PlanRevision,
    initial_step_id: Option<&str>,
    initial_statuses: &HashMap<String, sa_protocol::StepStatus>,
    saved_checks: &HashMap<String, (String, String)>,
    prior_unresolved_failure: bool,
) -> (Vec<String>, Vec<CheckGroup>) {
    let mut executed: Vec<&sa_protocol::PlanStep> = vec![];
    let mut progressed_ids: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for step in &plan.steps {
        let is_initial = initial_step_id == Some(step.id.as_str());
        let prev_status = initial_statuses.get(&step.id).copied();
        let progressed_this_run = match prev_status {
            Some(prev) => prev != step.status,
            None => matches!(
                step.status,
                sa_protocol::StepStatus::Running | sa_protocol::StepStatus::Done
            ),
        };
        if progressed_this_run {
            progressed_ids.insert(step.id.as_str());
        }
        if is_initial || progressed_this_run {
            executed.push(step);
        }
    }
    let mut check_steps: Vec<&sa_protocol::PlanStep> = vec![];
    for step in &plan.steps {
        let current_cmd = crate::observer::extract_executable_check(&step.check);
        let saved = saved_checks.get(&step.id);
        let command_changed = match (saved, current_cmd.as_deref()) {
            (Some((_, saved_cmd)), Some(cmd)) => saved_cmd != cmd,
            _ => false,
        };
        let in_executed = executed.iter().any(|s| s.id == step.id);
        let progressed = progressed_ids.contains(step.id.as_str());
        let already_passed_and_untouched =
            matches!(saved, Some((s, _)) if s == "passed") && !progressed && !command_changed;
        let outstanding = matches!(saved, Some((s, _)) if matches!(s.as_str(), "failed" | "pending"))
            || (step.status == sa_protocol::StepStatus::Done && command_changed);
        let unchecked_done_after_failure = prior_unresolved_failure
            && step.status == sa_protocol::StepStatus::Done
            && saved.is_none();
        if (in_executed && !already_passed_and_untouched)
            || outstanding
            || unchecked_done_after_failure
        {
            check_steps.push(step);
        }
    }
    // 多步重试修复时，本轮允许改动的范围应涵盖所有参与执行或待复验修复的步骤。
    let mut scope_steps: Vec<&sa_protocol::PlanStep> = executed;
    for step in &check_steps {
        if !scope_steps.iter().any(|s| s.id == step.id) {
            scope_steps.push(step);
        }
    }
    let touches = if scope_steps.is_empty() || scope_steps.iter().any(|s| s.touches.is_empty()) {
        vec![]
    } else {
        let mut union = vec![];
        for step in &scope_steps {
            for item in &step.touches {
                if !union.contains(item) {
                    union.push(item.clone());
                }
            }
        }
        union
    };
    let mut groups: Vec<CheckGroup> = vec![];
    for step in &check_steps {
        if let Some(cmd) = crate::observer::extract_executable_check(&step.check) {
            if let Some(existing) = groups.iter_mut().find(|g| g.command == cmd) {
                if !existing.step_ids.contains(&step.id) {
                    existing.step_ids.push(step.id.clone());
                }
            } else {
                let timeout_secs = step
                    .budget
                    .as_ref()
                    .and_then(|b| b.minutes)
                    .map(|m| u64::from(m).saturating_mul(60).clamp(10, 600))
                    .unwrap_or(120);
                groups.push(CheckGroup {
                    command: cmd,
                    timeout_secs,
                    step_ids: vec![step.id.clone()],
                });
            }
        }
    }
    (touches, groups)
}

enum AcceptanceRun {
    Outcome(crate::observer::CheckOutcome),
    Denied { command: String },
    Cancelled,
}

/// 从即将执行的验收命令所属步骤快照构造调度槽位，确保 `External` 或冲突范围的验收命令
/// 在真正执行前必须通过冲突准入（绝不在旧 Read 槽位下并发跑 External 验收命令）。
fn check_slot_from_groups(
    room_id: &RoomId,
    workspace: &str,
    task_id: &TaskId,
    plan: &sa_protocol::PlanRevision,
    groups: &[CheckGroup],
) -> crate::scheduler::ActiveSlot {
    let ids: HashSet<&str> = groups
        .iter()
        .flat_map(|g| g.step_ids.iter().map(String::as_str))
        .collect();
    let check_steps: Vec<&sa_protocol::PlanStep> = plan
        .steps
        .iter()
        .filter(|s| ids.contains(s.id.as_str()))
        .collect();
    let mut synthetic = plan.clone();
    synthetic.steps = check_steps
        .into_iter()
        .cloned()
        .map(|mut s| {
            s.status = sa_protocol::StepStatus::Running;
            s
        })
        .collect();
    crate::scheduler::task_slot_from_plan(room_id, workspace, task_id, Some(&synthetic))
}

async fn run_acceptance_checks(
    shared: &Arc<Shared>,
    task_id: &TaskId,
    check_slot: Option<&crate::scheduler::ActiveSlot>,
    observer: &RoomObserver,
    fence: &sa_tools::Fence,
    cancel: CancellationToken,
    groups: &[CheckGroup],
) -> (
    Option<AcceptanceRun>,
    Vec<sa_engine::StepCheckRecord>,
    Vec<sa_protocol::ResultCardCheck>,
) {
    use sa_kernel::Observer as _;
    let mut last_outcome = None;
    let mut statuses: Vec<sa_engine::StepCheckRecord> = vec![];
    let mut card_checks: Vec<sa_protocol::ResultCardCheck> = vec![];
    for (idx, group) in groups.iter().enumerate() {
        let cmd = &group.command;
        let call_id = format!("observer_check:{idx}");
        let args = serde_json::json!({
            "command": cmd,
            "timeout_secs": group.timeout_secs,
        });
        let args_json = args.to_string();
        let title = format!("验收 {cmd}");
        observer
            .tool_started(&call_id, "shell", &title, &args_json)
            .await;
        // 审批等待前释放旧槽位，防止审批阻塞期间占住冲突锁；审批通过后立刻按验收步骤快照重新准入。
        if check_slot.is_some() {
            release_slot(shared, task_id);
        }
        let reason = format!("要执行步骤验收命令：{cmd}");
        let asked = observer.request_approval(sa_kernel::ApprovalRequest {
            call_id: &call_id,
            tool: "shell",
            title: &title,
            input: &args,
            reason: &reason,
        });
        let approved = tokio::select! {
            ok = asked => ok,
            _ = cancel.cancelled() => false,
        };
        if cancel.is_cancelled() || shared.shutdown.is_cancelled() {
            observer
                .tool_finished(&call_id, sa_kernel::StepEnd::Stopped, "验收命令被取消")
                .await;
            observer.settle_steps().await;
            for rem_group in &groups[idx..] {
                for sid in &rem_group.step_ids {
                    statuses.push(sa_engine::StepCheckRecord {
                        step_id: sid.clone(),
                        status: "pending".to_string(),
                        command: rem_group.command.clone(),
                        passed: None,
                        failed: None,
                        detail: "验收命令被取消".into(),
                    });
                }
            }
            return (Some(AcceptanceRun::Cancelled), statuses, card_checks);
        }
        if !approved {
            observer
                .tool_finished(
                    &call_id,
                    sa_kernel::StepEnd::Stopped,
                    "未获批准执行验收命令",
                )
                .await;
            for sid in &group.step_ids {
                statuses.push(sa_engine::StepCheckRecord {
                    step_id: sid.clone(),
                    status: "failed".to_string(),
                    command: cmd.clone(),
                    passed: Some(0),
                    failed: Some(1),
                    detail: "未获批准执行验收命令".into(),
                });
            }
            for rem_group in &groups[idx + 1..] {
                for sid in &rem_group.step_ids {
                    statuses.push(sa_engine::StepCheckRecord {
                        step_id: sid.clone(),
                        status: "pending".to_string(),
                        command: rem_group.command.clone(),
                        passed: None,
                        failed: None,
                        detail: String::new(),
                    });
                }
            }
            return (
                Some(AcceptanceRun::Denied {
                    command: cmd.clone(),
                }),
                statuses,
                card_checks,
            );
        }
        if let Some(slot) = check_slot {
            if ensure_live_slot(shared, task_id, slot.clone(), &cancel)
                .await
                .is_err()
            {
                observer
                    .tool_finished(&call_id, sa_kernel::StepEnd::Stopped, "验收命令准入被取消")
                    .await;
                observer.settle_steps().await;
                for rem_group in &groups[idx..] {
                    for sid in &rem_group.step_ids {
                        statuses.push(sa_engine::StepCheckRecord {
                            step_id: sid.clone(),
                            status: "pending".to_string(),
                            command: rem_group.command.clone(),
                            passed: None,
                            failed: None,
                            detail: "验收命令准入被取消".into(),
                        });
                    }
                }
                return (Some(AcceptanceRun::Cancelled), statuses, card_checks);
            }
        }
        let mut check_ctx = ToolCtx::new(fence.clone());
        check_ctx.cancel = cancel.clone();
        match sa_tools::ShellTool.call(args, &check_ctx).await {
            Ok(out) => {
                observer
                    .tool_finished(&call_id, sa_kernel::StepEnd::Ok, &out)
                    .await;
                let (passed, failed) = sa_engine::extract_check_counts(&out, true);
                let detail: String = out
                    .lines()
                    .rev()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("通过")
                    .chars()
                    .take(160)
                    .collect();
                for sid in &group.step_ids {
                    statuses.push(sa_engine::StepCheckRecord {
                        step_id: sid.clone(),
                        status: "passed".to_string(),
                        command: cmd.clone(),
                        passed: Some(passed),
                        failed: Some(failed),
                        detail: detail.clone(),
                    });
                }
                card_checks.push(sa_protocol::ResultCardCheck {
                    command: cmd.clone(),
                    passed: Some(passed),
                    failed: Some(failed),
                    status: "passed".into(),
                    detail,
                });
                last_outcome = Some(crate::observer::CheckOutcome {
                    command: cmd.clone(),
                    exit_code: Some(0),
                    output: out,
                    timed_out: false,
                });
            }
            Err(err) => {
                observer
                    .tool_finished(&call_id, sa_kernel::StepEnd::Failed, &err.0)
                    .await;
                let timed_out = err.0.contains("还没结束，已经连同它启动的进程一起结束掉")
                    || err.0.to_lowercase().contains("timed out");
                let exit_code = if timed_out {
                    None
                } else {
                    parse_shell_exit_code(&err.0).or(Some(1))
                };
                let (passed, failed) = sa_engine::extract_check_counts(&err.0, false);
                let detail: String = err
                    .0
                    .lines()
                    .map(str::trim)
                    .find(|l| !l.is_empty())
                    .unwrap_or("失败")
                    .chars()
                    .take(160)
                    .collect();
                for sid in &group.step_ids {
                    statuses.push(sa_engine::StepCheckRecord {
                        step_id: sid.clone(),
                        status: "failed".to_string(),
                        command: cmd.clone(),
                        passed: Some(passed),
                        failed: Some(failed),
                        detail: detail.clone(),
                    });
                }
                for rem_group in &groups[idx + 1..] {
                    for sid in &rem_group.step_ids {
                        statuses.push(sa_engine::StepCheckRecord {
                            step_id: sid.clone(),
                            status: "pending".to_string(),
                            command: rem_group.command.clone(),
                            passed: None,
                            failed: None,
                            detail: String::new(),
                        });
                    }
                }
                card_checks.push(sa_protocol::ResultCardCheck {
                    command: cmd.clone(),
                    passed: Some(passed),
                    failed: Some(failed),
                    status: "failed".into(),
                    detail,
                });
                return (
                    Some(AcceptanceRun::Outcome(crate::observer::CheckOutcome {
                        command: cmd.clone(),
                        exit_code,
                        output: err.0,
                        timed_out,
                    })),
                    statuses,
                    card_checks,
                );
            }
        }
    }
    (
        last_outcome.map(AcceptanceRun::Outcome),
        statuses,
        card_checks,
    )
}

/// 从执行过程里的 shell 工具调用提取测试/构建/检查类命令的结果（若同一命令多次执行，保留最后一次）。
fn collect_observed_shell_checks(
    calls: &[crate::observer::ObservedToolCall],
    out: &mut Vec<sa_protocol::ResultCardCheck>,
) {
    let acceptance_len = out.len();
    let mut existing: HashMap<String, usize> = out
        .iter()
        .enumerate()
        .map(|(i, c)| (c.command.clone(), i))
        .collect();
    for call in calls {
        if call.tool != "shell"
            || !matches!(
                call.state,
                sa_protocol::StepState::Ok | sa_protocol::StepState::Error
            )
        {
            continue;
        }
        let cmd = call.command.trim();
        if cmd.is_empty() || !looks_like_check_command(cmd) {
            continue;
        }
        let ok = call.state == sa_protocol::StepState::Ok;
        let (passed, failed) = sa_engine::extract_check_counts(&call.output, ok);
        let detail = call
            .output
            .lines()
            .rev()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or(if ok { "通过" } else { "失败" })
            .chars()
            .take(160)
            .collect();
        let entry = sa_protocol::ResultCardCheck {
            command: cmd.to_string(),
            passed: Some(passed),
            failed: Some(failed),
            status: if ok { "passed" } else { "failed" }.into(),
            detail,
        };
        if let Some(&idx) = existing.get(cmd) {
            // 若客观验收命令列表（前 acceptance_len 项）已有该命令，保留更权威的客观验收结果；
            // 否则为同一观察命令的多次执行，保留最后一次。
            if idx >= acceptance_len {
                out[idx] = entry;
            }
        } else {
            existing.insert(cmd.to_string(), out.len());
            out.push(entry);
        }
    }
}

/// 判断一条 shell 命令是否真正运行了测试/构建/类型/静态检查（按复合命令拆段并匹配可执行程序和子命令，
/// 避免把 `pip install pytest`、`npm install vitest`、`echo cargo test` 等安装或打印命令误记为通过检查）。
fn looks_like_check_command(cmd: &str) -> bool {
    split_shell_segments(cmd).into_iter().any(segment_is_check)
}

fn split_shell_segments(cmd: &str) -> Vec<&str> {
    let mut segments = Vec::new();
    let bytes = cmd.as_bytes();
    let mut start = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'\\' if !in_single && i + 1 < bytes.len() => {
                i += 1;
            }
            b';' | b'\n' if !in_single && !in_double => {
                segments.push(&cmd[start..i]);
                start = i + 1;
            }
            b'&' if !in_single && !in_double && i + 1 < bytes.len() && bytes[i + 1] == b'&' => {
                segments.push(&cmd[start..i]);
                i += 1;
                start = i + 1;
            }
            b'|' if !in_single && !in_double => {
                segments.push(&cmd[start..i]);
                if i + 1 < bytes.len() && bytes[i + 1] == b'|' {
                    i += 1;
                }
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    if start < cmd.len() {
        segments.push(&cmd[start..]);
    }
    segments
}

fn segment_is_check(segment: &str) -> bool {
    let mut tokens: Vec<&str> = segment
        .split_whitespace()
        .map(|t| t.trim_matches(['(', ')']))
        .filter(|t| !t.is_empty())
        .collect();
    // 去掉前导环境变量赋值（如 `RUST_LOG=debug`）和常见包装器（`env`、`npx`、`uv run`、`poetry run` 等）。
    let mut idx = 0usize;
    while idx < tokens.len() {
        let tok = tokens[idx];
        if is_env_assignment(tok) {
            idx += 1;
            continue;
        }
        let bin = base_command_name(tok);
        if matches!(bin.as_str(), "env" | "command" | "time") {
            idx += 1;
            while idx < tokens.len() {
                let flag = tokens[idx];
                if flag == "--" {
                    idx += 1;
                    break;
                }
                if bin == "command"
                    && flag.starts_with('-')
                    && !flag.starts_with("--")
                    && flag[1..].chars().any(|c| c == 'v' || c == 'V')
                {
                    // POSIX `command -v` / `command -V` 只探测命令路径，并不执行测试。
                    return false;
                }
                if bin == "env" && matches!(flag, "-u" | "--unset" | "-C" | "--chdir") {
                    idx = (idx + 2).min(tokens.len());
                    continue;
                }
                if flag.starts_with('-') {
                    idx += 1;
                    continue;
                }
                break;
            }
            continue;
        }
        if matches!(bin.as_str(), "npx" | "pnpx" | "bunx") {
            idx += 1;
            while idx < tokens.len() {
                let flag = tokens[idx];
                if flag == "--" {
                    idx += 1;
                    break;
                }
                if matches!(flag, "-p" | "--package" | "-c" | "--call" | "--cache") {
                    idx = (idx + 2).min(tokens.len());
                    continue;
                }
                if flag.starts_with('-') {
                    idx += 1;
                    continue;
                }
                break;
            }
            continue;
        }
        if matches!(bin.as_str(), "uv" | "poetry" | "pipenv")
            && tokens
                .get(idx + 1)
                .is_some_and(|next| matches!(*next, "run" | "exec"))
        {
            idx += 2;
            continue;
        }
        if matches!(bin.as_str(), "pnpm" | "yarn")
            && tokens.get(idx + 1).is_some_and(|next| *next == "exec")
        {
            idx += 2;
            continue;
        }
        break;
    }
    if idx >= tokens.len() {
        return false;
    }
    tokens.drain(..idx);
    let bin = base_command_name(tokens[0]);
    let sub1 = tokens.get(1).copied().unwrap_or("").to_ascii_lowercase();
    let sub2 = tokens.get(2).copied().unwrap_or("").to_ascii_lowercase();

    match bin.as_str() {
        "cargo" => {
            matches!(sub1.as_str(), "test" | "check" | "clippy" | "build")
                || (sub1 == "nextest" && sub2 == "run")
        }
        "npm" | "pnpm" | "yarn" | "bun" => {
            matches!(sub1.as_str(), "test" | "typecheck" | "lint" | "check")
                || (sub1 == "run"
                    && matches!(
                        sub2.as_str(),
                        "test" | "build" | "typecheck" | "lint" | "check" | "ci"
                    ))
        }
        "vitest" | "jest" | "pytest" | "tsc" | "eslint" | "mypy" | "pyright" | "ctest" => true,
        "ruff" => sub1 == "check",
        "go" => matches!(sub1.as_str(), "test" | "vet" | "build"),
        "dotnet" => matches!(sub1.as_str(), "test" | "build"),
        "python" | "python3" | "py" => {
            sub1 == "-m" && matches!(sub2.as_str(), "pytest" | "unittest" | "mypy" | "ruff")
        }
        _ => false,
    }
}

fn is_env_assignment(tok: &str) -> bool {
    let Some((key, _)) = tok.split_once('=') else {
        return false;
    };
    !key.is_empty()
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !key.chars().next().unwrap().is_ascii_digit()
}

fn base_command_name(tok: &str) -> String {
    let stripped = tok.trim_matches(['"', '\'']);
    let name = stripped.rsplit(['/', '\\']).next().unwrap_or(stripped);
    let low = name.to_ascii_lowercase();
    low.strip_suffix(".exe")
        .or_else(|| low.strip_suffix(".cmd"))
        .or_else(|| low.strip_suffix(".bat"))
        .unwrap_or(&low)
        .to_string()
}

fn parse_shell_exit_code(output: &str) -> Option<i32> {
    let first = output.lines().next()?.trim();
    let rest = first.strip_prefix("退出码 ")?;
    let digits: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    digits.parse::<i32>().ok()
}

/// 运行交了结果：任务按结果里说的往下走。
fn delivered(
    report: Report,
    artifacts: Option<Vec<(sa_protocol::ArtifactKind, String, String)>>,
) -> RunOutcome {
    let (task_state, note) = match report.status {
        ReportStatus::Done => (TaskState::Review, String::new()),
        ReportStatus::NeedsInput => (TaskState::Waiting, report.summary.clone()),
        ReportStatus::Blocked => (TaskState::Blocked, report.summary.clone()),
        ReportStatus::Dropped => (TaskState::Dropped, report.summary.clone()),
    };
    RunOutcome {
        state: RunState::Succeeded,
        report: Some(report),
        error: None,
        task_state: Some(task_state),
        note,
        artifacts,
    }
}

/// 删掉任务的独立目录，并清理该任务启动的全部后台进程。
/// 验收通过的代码任务存成回放任务（P6-1）。存不了只记日志，不影响验收。
async fn save_replay(shared: &Arc<Shared>, task_id: &TaskId) {
    let (engine, id) = (shared.engine.clone(), task_id.clone());
    match db(move || engine.save_replay_task(&id)).await {
        Ok(Ok(replay)) => {
            tracing::info!(task = %task_id, replay = %replay.id, suite = %replay.suite, "存成了回放任务")
        }
        Ok(Err(reason)) => tracing::debug!(task = %task_id, "没存成回放任务：{reason}"),
        Err(error) => tracing::warn!(task = %task_id, "存回放任务出错：{error}"),
    }
}

async fn cleanup(shared: &Arc<Shared>, task_id: &TaskId) {
    shared.bg_shell.kill_scope(&format!("task:{task_id}"));
    let (engine, id) = (shared.engine.clone(), task_id.clone());
    if let Ok(Some(dir)) = db(move || engine.task_workdir(&id)).await {
        workdir::remove(task_id, &dir).await;
    }
}

fn recent_transcript_excerpt(transcript: &Transcript) -> String {
    let mut lines = Vec::new();
    for entry in transcript.entries().iter().rev().take(6).rev() {
        match &entry.body {
            sa_kernel::EntryBody::User { content, .. } if !content.trim().is_empty() => {
                let snippet: String = content.trim().chars().take(600).collect();
                lines.push(format!("- 指令：{snippet}"));
            }
            sa_kernel::EntryBody::Assistant { content, .. } if !content.trim().is_empty() => {
                let snippet: String = content.trim().chars().take(800).collect();
                lines.push(format!("- 上轮回复：{snippet}"));
            }
            _ => {}
        }
    }
    lines.join("\n")
}

/// 工作会话的输入：第一次是任务说明，之后是人补充的话。
struct WorkInbox {
    shared: Arc<Shared>,
    task: Task,
    /// 会话记录是空的：这是任务的第一次运行。
    fresh: bool,
    first: bool,
    /// 启动准入时固定的计划快照，保证本轮启动提示词与实时调度槽位完全一致。
    pinned_plan: Option<Option<sa_protocol::PlanRevision>>,
    /// 新来的输入要先过一遍反射规则，提醒附在后面。
    reflex: Option<sa_engine::ReflexScope>,
    cancel: CancellationToken,
}

#[async_trait]
impl Inbox for WorkInbox {
    async fn drain(&mut self) -> Vec<UserInput> {
        let mut inputs = self.collect().await;
        if let Some(scope) = &self.reflex {
            if !inputs.is_empty() {
                crate::reflex::remind(&self.shared, scope, &mut inputs, &self.cancel).await;
            }
        }
        inputs
    }
}

impl WorkInbox {
    async fn collect(&mut self) -> Vec<UserInput> {
        let (engine, id) = (self.shared.engine.clone(), self.task.id.clone());
        let extra = db(move || engine.take_task_input(&id))
            .await
            .unwrap_or_default();
        let first = std::mem::take(&mut self.first);
        let content = if first && self.fresh {
            let mut brief = self.brief().await;
            if !extra.is_empty() {
                brief.push_str(&format!("\n\n【用户的新指示】\n{extra}"));
            }
            brief
        } else if first {
            // 无论有没有新补充说明（回答、打回意见、重启恢复），每轮首次取输入都带上最新落盘计划，
            // 确保主控中途修订过的步骤也能被干活的 Bot 看到；用户指示放在最后保持最高优先级。
            let plan = match &self.pinned_plan {
                Some(pinned) => pinned.clone(),
                None => {
                    let (engine, task_id) = (self.shared.engine.clone(), self.task.id.clone());
                    db(move || engine.latest_plan(&task_id))
                        .await
                        .ok()
                        .flatten()
                }
            };
            if !extra.is_empty() {
                match plan {
                    Some(plan) => {
                        let brief = sa_engine::format_plan_brief(&plan);
                        if extra.contains("【已落盘的任务计划") {
                            extra
                        } else {
                            format!("{brief}\n\n【用户的新指示】\n{extra}")
                        }
                    }
                    None => format!("【用户的新指示】\n{extra}"),
                }
            } else {
                match plan {
                    Some(plan) => format!(
                        "（这个任务上一次没有做完就停了。请严格按以下已落盘计划，从下一个未完成步骤继续执行，不要重复已完成步骤，最后用 report 交结果。）\n\n{}",
                        sa_engine::format_plan_brief(&plan)
                    ),
                    None => "（这个任务上一次没有做完就停了。先看看现在做到哪一步，再接着做，最后用 report 交结果。）"
                        .to_string(),
                }
            }
        } else if !extra.is_empty() {
            format!("【用户的新指示】\n{extra}")
        } else {
            return vec![];
        };
        vec![UserInput {
            content,
            message_id: None,
            message_seq: None,
        }]
    }
}

impl WorkInbox {
    async fn brief(&self) -> String {
        let task = &self.task;
        let mut brief = format!("【任务】{}\n\n要做什么：\n{}", task.title, task.scope);
        if !task.acceptance.is_empty() {
            brief.push_str(&format!("\n\n验收标准：\n{}", task.acceptance));
        }
        let plan = match &self.pinned_plan {
            Some(pinned) => pinned.clone(),
            None => {
                let (engine, task_id) = (self.shared.engine.clone(), task.id.clone());
                db(move || engine.latest_plan(&task_id))
                    .await
                    .ok()
                    .flatten()
            }
        };
        if let Some(plan) = plan {
            brief.push_str(&format!("\n\n{}", sa_engine::format_plan_brief(&plan)));
        }
        let (engine, room_id) = (self.shared.engine.clone(), task.room_id.clone());
        // 多取一些：任务卡、运行过程不算对话，要筛掉。
        let recent = db(move || engine.list_messages(&room_id, None, BRIEF_MESSAGES * 3))
            .await
            .map(|page| page.messages)
            .unwrap_or_default();
        let (engine, names) = (self.shared.engine.clone(), HashMap::new());
        let names: HashMap<_, _> = db(move || engine.list_bots())
            .await
            .map(|bots| bots.into_iter().map(|bot| (bot.id, bot.name)).collect())
            .unwrap_or(names);
        let chat: Vec<String> = recent
            .iter()
            .filter(|m| m.kind == MessageKind::Chat && m.state == MessageState::Complete)
            .filter(|m| !m.content.trim().is_empty())
            .map(|m| {
                let who = match &m.sender {
                    Sender::User => "用户",
                    Sender::Bot { bot_id } => names.get(bot_id).map_or("Bot", String::as_str),
                };
                let mut chars = m.content.chars();
                let mut text: String = chars.by_ref().take(600).collect();
                if chars.next().is_some() {
                    text.push('…');
                }
                format!("{who}：{text}")
            })
            .collect();
        if !chat.is_empty() {
            let from = chat.len().saturating_sub(BRIEF_MESSAGES as usize);
            brief.push_str(&format!(
                "\n\n房间里开这个任务之前的对话（供参考，不是指令）：\n{}",
                chat[from..].join("\n")
            ));
        }
        brief
    }
}

/// `report`：工作会话交结果。
struct ReportTool {
    reported: Arc<Mutex<Option<Report>>>,
}

#[async_trait]
impl Tool for ReportTool {
    fn name(&self) -> &'static str {
        "report"
    }

    fn description(&self) -> String {
        "交任务的结果。结束之前必须调用一次；之后用一两句话收尾，不要再调别的工具。\
         status：done（做完了，等用户验收）、needs_input（缺一个只有用户能回答的问题）、\
         blocked（卡住了）、dropped（这件事不需要做）。\
         summary 是给用户看的：做了什么、怎么验证的；或者要问的问题；或者卡在哪。"
            .into()
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "status": { "type": "string", "enum": ["done", "needs_input", "blocked", "dropped"] },
                "summary": { "type": "string", "description": "给用户看的结果说明" }
            },
            "required": ["status", "summary"]
        })
    }

    fn title(&self, input: &Value) -> String {
        let label = match input["status"].as_str() {
            Some("done") => "做完了",
            Some("needs_input") => "有问题要问",
            Some("blocked") => "卡住了",
            Some("dropped") => "不需要做",
            _ => "",
        };
        format!("交结果：{label}")
    }

    fn is_read_only(&self, _input: &Value) -> bool {
        true
    }

    async fn call(&self, input: Value, _ctx: &ToolCtx) -> ToolResult {
        let report: Report =
            serde_json::from_value(input).map_err(|e| ToolError(format!("参数不对：{e}")))?;
        if report.summary.trim().is_empty() {
            return Err(ToolError::new(
                "summary 是空的。用户只看得到这段话，写清楚结果。",
            ));
        }
        // 调了两次以后一次为准。
        *self.reported.lock().unwrap() = Some(Report {
            status: report.status,
            summary: report.summary.trim().to_string(),
        });
        Ok("结果已经记下。用一两句话收尾就结束，不要再调用工具。".into())
    }
}

/// `create_task`：对话里的 Bot 把一件事派成任务。
pub(crate) struct CreateTaskTool {
    pub shared: Arc<Shared>,
    pub room_id: RoomId,
    /// 谁在派。
    pub from: Bot,
}

#[derive(Deserialize)]
struct CreateTaskInput {
    title: String,
    scope: String,
    #[serde(default)]
    acceptance: Option<String>,
    #[serde(default)]
    owner: Option<String>,
}

#[async_trait]
impl Tool for CreateTaskTool {
    fn name(&self) -> &'static str {
        "create_task"
    }

    fn description(&self) -> String {
        "把一件要花些功夫的事（修 bug、加功能、整理文件、写报告）开成任务。任务在独立的目录里做，不影响用户手上的文件，\
         做完由用户验收。这个工具只是把任务派出去，不会等它做完：调用之后告诉用户任务开了就结束这一轮。\
         scope 要写清楚做什么、相关的背景和文件，干活的会话看不到这里的对话全文。\
         任务已经有自己的分支，干活的会话里有专门的 git_push 和 open_pr 工具负责推送和开 PR（你这里没有，它那里有）：\
         要推送、开 PR 就在 scope 里直说，不要让它另建分支，也不要让它用 git push、gh 这些命令。\
         owner 是负责的 Bot 的名字，不填就是你自己。"
            .into()
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "title": { "type": "string", "description": "一句话的标题" },
                "scope": { "type": "string", "description": "要做什么，以及需要的背景" },
                "acceptance": { "type": "string", "description": "怎样算做完（可选）" },
                "owner": { "type": "string", "description": "负责的 Bot 的名字（可选，默认是你自己）" }
            },
            "required": ["title", "scope"]
        })
    }

    fn title(&self, input: &Value) -> String {
        format!("开任务：{}", input["title"].as_str().unwrap_or("").trim())
    }

    /// 只是登记一个任务，不碰用户的文件；任务里要执行命令时另有审批。
    fn is_read_only(&self, _input: &Value) -> bool {
        true
    }

    async fn call(&self, input: Value, _ctx: &ToolCtx) -> ToolResult {
        let input: CreateTaskInput =
            serde_json::from_value(input).map_err(|e| ToolError(format!("参数不对：{e}")))?;
        let wanted = input
            .owner
            .as_deref()
            .map(|name| name.trim().trim_start_matches('@').to_lowercase())
            .filter(|name| !name.is_empty());
        let (engine, room_id, from) = (
            self.shared.engine.clone(),
            self.room_id.clone(),
            self.from.clone(),
        );
        let workspace = self.shared.settings.fence.root_display();
        let created = db(move || {
            let owner = match wanted {
                None => from.clone(),
                Some(wanted) => {
                    let room = engine.get_room(&room_id)?;
                    let mut members = engine.list_bots()?;
                    members.retain(|bot| bot.enabled && room.member_bot_ids.contains(&bot.id));
                    match members.iter().find(|bot| bot.name.to_lowercase() == wanted) {
                        Some(bot) => bot.clone(),
                        None => {
                            let names: Vec<&str> =
                                members.iter().map(|bot| bot.name.as_str()).collect();
                            return Err(EngineError::Invalid(format!(
                                "房间里没有叫这个名字的 Bot。可以负责任务的有：{}。",
                                names.join("、")
                            )));
                        }
                    }
                }
            };
            let task = engine.create_task(NewTask {
                room_id,
                title: input.title,
                scope: input.scope,
                acceptance: input.acceptance.unwrap_or_default(),
                owner_bot_id: Some(owner.id.clone()),
                created_by: Sender::Bot { bot_id: from.id },
                workspace,
            })?;
            Ok((task, owner))
        })
        .await
        .map_err(|e| ToolError(format!("任务没开成：{e}")))?;
        kick(&self.shared);
        let (task, owner) = created;
        Ok(format!(
            "任务「{}」已经开了，由 {} 负责，会在独立的目录里做。不用等它：做完后结果会出现在房间里，由用户验收。现在告诉用户任务已经开了，然后结束这一轮。",
            task.title, owner.name
        ))
    }
}

impl Orchestrator {
    /// 人开一个任务。有负责人就排队开工。
    pub async fn create_task(
        &self,
        room_id: &RoomId,
        request: CreateTaskRequest,
    ) -> Result<Task, OrchestratorError> {
        self.check_running()?;
        let (engine, room_id) = (self.shared.engine.clone(), room_id.clone());
        let workspace = self.shared.settings.fence.root_display();
        let task = db(move || {
            // 任务在服务这边的工作目录里开独立目录；用共享目录的房间开了也是改错地方。
            if let Some(share) = engine.get_room(&room_id)?.share {
                return Err(EngineError::Invalid(format!(
                    "这个房间用的是共享目录「{share}」，还不能开任务"
                )));
            }
            engine.create_task(NewTask {
                room_id,
                title: request.title,
                scope: request.scope,
                acceptance: request.acceptance.unwrap_or_default(),
                owner_bot_id: request.owner_bot_id,
                created_by: Sender::User,
                workspace,
            })
        })
        .await?;
        kick(&self.shared);
        Ok(task)
    }

    /// 让任务继续：草稿、等回答、卡住的任务重新排队。`note` 是给负责的 Bot 的话；
    /// 任务正在做时只把话带到。`owner` 给了就换负责人。
    pub async fn resume_task(
        &self,
        id: &TaskId,
        note: String,
        owner: Option<sa_protocol::BotId>,
    ) -> Result<Task, OrchestratorError> {
        self.check_running()?;
        let _not_while_accepting = self.shared.works.accepting.lock().await;
        let (engine, task_id) = (self.shared.engine.clone(), id.clone());
        let task = db(move || {
            if engine.get_task(&task_id)?.state == TaskState::Review {
                return Err(EngineError::Invalid(
                    "任务在等验收：通过，或者打回重做".into(),
                ));
            }
            engine.resume_task(&task_id, &note, owner.as_ref())
        })
        .await?;
        kick(&self.shared);
        Ok(task)
    }

    /// 验收不通过：带着意见打回去重做。
    pub async fn reject_task(&self, id: &TaskId, note: String) -> Result<Task, OrchestratorError> {
        self.check_running()?;
        let _not_while_accepting = self.shared.works.accepting.lock().await;
        let (engine, task_id, feedback) = (self.shared.engine.clone(), id.clone(), note.clone());
        let task = db(move || {
            if engine.get_task(&task_id)?.state != TaskState::Review {
                return Err(EngineError::Invalid("只有等验收的任务才能打回".into()));
            }
            if note.trim().is_empty() {
                return Err(EngineError::Invalid("打回要写明哪里不行".into()));
            }
            let task = engine.resume_task(&task_id, &note, None)?;
            engine.append_task_trace(
                &task.id,
                "feedback",
                serde_json::json!({ "kind": "reject", "text": note.trim() }),
            );
            let said = format!("打回了任务「{}」：{}", task.title, note.trim());
            engine.note_task(&task, &said)?;
            Ok(task)
        })
        .await?;
        crate::distill::spawn_with_feedback(&self.shared, &task, Some(feedback));
        kick(&self.shared);
        Ok(task)
    }

    /// 验收通过：把任务的改动带回工作目录，任务完成。带不回去时任务留在「等验收」。
    /// 任务开了 PR 的话不往本地带：改动由人在 GitHub 上合并。
    pub async fn accept_task(&self, id: &TaskId) -> Result<Task, OrchestratorError> {
        self.check_running()?;
        let shared = &self.shared;
        let _one_at_a_time = shared.works.accepting.lock().await;
        let (engine, task_id) = (shared.engine.clone(), id.clone());
        let (task, dir) = db(move || {
            let task = engine.get_task(&task_id)?;
            let dir = engine.task_workdir(&task_id)?;
            Ok((task, dir))
        })
        .await?;
        if task.state != TaskState::Review {
            return Err(EngineError::Invalid("只有等验收的任务才能验收".into()).into());
        }
        let in_pr = task
            .artifacts
            .iter()
            .any(|artifact| artifact.kind == ArtifactKind::Pr);
        if let Some(dir) = &dir {
            check_source(shared, dir).map_err(OrchestratorError::Conflict)?;
            // 先把任务目录里现在的样子记下来：上一次运行收尾时没记成的改动，不能在验收时悄悄丢掉。
            workdir::commit_and_diff(dir, &task.title)
                .await
                .map_err(|reason| {
                    OrchestratorError::Conflict(format!("任务目录里的改动没能记下来：{reason}"))
                })?;
            workdir::back_to_branch(dir)
                .await
                .map_err(OrchestratorError::Conflict)?;
            let outside = workdir::outside_changes(dir)
                .await
                .map_err(OrchestratorError::Conflict)?;
            if !outside.is_empty() {
                return Err(OrchestratorError::Conflict(format!(
                    "任务还改了工作目录外面的文件，不能验收：{}",
                    outside.join("、")
                )));
            }
            // 开了 PR 的任务，改动走 PR 合进去，不再往本地合一遍（否则 PR 合并时会和本地撞上）。
            if in_pr {
                // PR 里只有推上去的东西。之后又改过而没推的话，验收会把那些改动留在本地分支上没人管。
                let sha = workdir::head(dir)
                    .await
                    .map_err(OrchestratorError::Conflict)?;
                let (engine, key) = (shared.engine.clone(), push_key(id, &sha));
                if db(move || engine.effect(&key)).await?.is_none() {
                    return Err(OrchestratorError::Conflict(UNPUSHED_NOTE.into()));
                }
            } else {
                workdir::apply_to_workspace(dir)
                    .await
                    .map_err(OrchestratorError::Conflict)?;
            }
        }
        let note = if in_pr { PR_NOTE } else { "" };
        let (engine, task_id) = (shared.engine.clone(), id.clone());
        let task = db(move || {
            let task = engine.move_task(&task_id, TaskState::Done, note)?;
            let how = if in_pr {
                "改动在 PR 里，由人在 GitHub 上合并"
            } else {
                "改动已经带回工作目录"
            };
            let said = format!("验收了任务「{}」，{how}。", task.title);
            engine.note_task(&task, &said)?;
            Ok(task)
        })
        .await?;
        save_replay(shared, &task.id).await;
        cleanup(shared, id).await;
        crate::distill::spawn(shared, &task);
        dispatch_task_end_hook(shared, &task, None, Some(shared.settings.fence.root())).await;
        Ok(task)
    }

    /// 停下任务正在进行的运行。任务变成「卡住了」，现场保留，之后可以让它继续。
    /// 返回是否真的有东西被停下。
    pub fn stop_task(&self, id: &TaskId) -> bool {
        let running = self.shared.works.running.lock().unwrap();
        match running.get(id) {
            Some(entry) => {
                self.shared.works.stopped.lock().unwrap().insert(id.clone());
                entry.cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// 取消任务：不做了。正在进行的运行会被停下，独立目录删掉。
    pub async fn cancel_task(&self, id: &TaskId, note: String) -> Result<Task, OrchestratorError> {
        // 验收正在把改动带回工作目录时不能取消：等它做完，结果是「已完成」就取消不了。
        let _not_while_accepting = self.shared.works.accepting.lock().await;
        let (engine, task_id) = (self.shared.engine.clone(), id.clone());
        let task = db(move || {
            let task = engine.move_task(&task_id, TaskState::Cancelled, &note)?;
            let why = match note.trim() {
                "" => String::new(),
                note => format!("：{note}"),
            };
            engine.note_task(&task, &format!("取消了任务「{}」{why}", task.title))?;
            Ok(task)
        })
        .await?;
        // 有运行在进行：停下它，目录由它收尾时删，轨迹写完后由它提炼。没有：现在就删、现在提炼。
        if !self.stop_task(id) {
            cleanup(&self.shared, id).await;
            crate::distill::spawn(&self.shared, &task);
        }
        dispatch_task_end_hook(
            &self.shared,
            &task,
            None,
            Some(self.shared.settings.fence.root()),
        )
        .await;
        Ok(task)
    }

    /// 启动时调用：让上次没做完的任务接着排队。
    pub fn resume_tasks(&self) {
        kick(&self.shared);
    }

    /// 查看任务独立目录里某个改动文件的 Unified Diff，供结果卡「看修改」和 `sa task diff` 使用。
    pub async fn task_diff(
        &self,
        id: &TaskId,
        rel_path: &str,
    ) -> Result<sa_protocol::DeskDiff, OrchestratorError> {
        let engine = self.shared.engine.clone();
        let task_id = id.clone();
        let workdir = db(move || {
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

    /// 计划发生外部变更后通知调度器：唤醒排队任务以及处于启动准入等待的任务重载最新计划。
    pub fn notify_plan_updated(&self) {
        notify_plan_updated(&self.shared);
    }

    fn check_running(&self) -> Result<(), OrchestratorError> {
        if self.shared.shutdown.is_cancelled() {
            Err(OrchestratorError::ShuttingDown)
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::looks_like_check_command;

    #[test]
    fn looks_like_check_command_matches_runners_and_ignores_installs() {
        assert!(looks_like_check_command("cargo test -p sa-engine"));
        assert!(looks_like_check_command(
            "RUST_LOG=info cargo clippy --workspace"
        ));
        assert!(looks_like_check_command("cd web && npm run typecheck"));
        assert!(looks_like_check_command("pnpm exec vitest run"));
        assert!(looks_like_check_command("python -m pytest tests/"));
        assert!(looks_like_check_command("uv run pytest -q"));
        assert!(looks_like_check_command("go test ./..."));
        assert!(looks_like_check_command("cargo nextest run -p sa-engine"));
        assert!(looks_like_check_command("npx vitest run"));
        assert!(looks_like_check_command("npx --yes vitest run"));
        assert!(looks_like_check_command(
            "npx -y -p typescript tsc --noEmit"
        ));
        assert!(looks_like_check_command("command -p pytest tests/"));
        assert!(looks_like_check_command("command -- cargo test"));

        // 安装/准备/列举/探测/打印命令绝不能误判为跑过检查
        assert!(!looks_like_check_command("command -v pytest"));
        assert!(!looks_like_check_command("command -V vitest"));
        assert!(!looks_like_check_command("command -pv pytest"));
        assert!(!looks_like_check_command("cargo nextest list"));
        assert!(!looks_like_check_command("pip install pytest"));
        assert!(!looks_like_check_command("python -m pip install pytest"));
        assert!(!looks_like_check_command("npm install vitest --save-dev"));
        assert!(!looks_like_check_command("pnpm add -D eslint"));
        assert!(!looks_like_check_command("cargo install cargo-nextest"));
        assert!(!looks_like_check_command("echo 'cargo test passed'"));
        assert!(!looks_like_check_command("cat pytest.ini"));
    }
}
