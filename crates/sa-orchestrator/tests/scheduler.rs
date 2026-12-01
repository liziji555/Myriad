//! P1-5 调度端到端集成测试（01 主控与执行 第 2.1–2.2 节）：
//! - 两个读步骤真正并行执行（通过 Barrier 同步验证并发重叠）；
//! - 两个写同一目录（含父子目录交集）的步骤严格串行执行；
//! - 两个写互不相交目录的步骤可以并行，并各自获得独立任务目录和 git 分支；
//! - `external` 副作用一律串行；房间 `max_parallel_bots` 上限生效；
//! - 单任务多步骤 DAG 由 `PlanScheduler` 驱动，按 `needs` / `effect` / `touches` 并行读、串行同目录写、并行隔离异目录写。

use async_trait::async_trait;
use sa_engine::{Engine, NewTask};
use sa_llm::{ChatRequest, EventStream, LlmError, MockProvider, MockReply, ModelCaps, Provider};
use sa_orchestrator::scheduler::{cleanup_step_workdirs, PlanScheduler, SchedulerLimits};
use sa_orchestrator::{Budget, ModelRouter, Orchestrator, ResolvedModel, Settings};
use sa_protocol::{ModelTier, PlanStep, Sender, StepEffect, StepStatus, TaskId, TaskState};
use sa_store::Store;
use sa_tools::Fence;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Barrier;
use tokio_util::sync::CancellationToken;

/// 可观测并发度的测试模型：记录同时在飞请求数与执行时间区间，并支持用 Barrier 严格证明并行。
struct ProbeProvider {
    inner: Arc<MockProvider>,
    barrier: Option<Arc<Barrier>>,
    delay: Duration,
    active: Arc<AtomicUsize>,
    max_active: Arc<AtomicUsize>,
    intervals: Arc<Mutex<Vec<(Instant, Instant)>>>,
}

impl ProbeProvider {
    fn new(replies: Vec<MockReply>, barrier: Option<Arc<Barrier>>, delay: Duration) -> Self {
        Self {
            inner: Arc::new(MockProvider::scripted(replies)),
            barrier,
            delay,
            active: Arc::new(AtomicUsize::new(0)),
            max_active: Arc::new(AtomicUsize::new(0)),
            intervals: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

#[async_trait]
impl Provider for ProbeProvider {
    async fn stream(
        &self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<EventStream, LlmError> {
        let start = Instant::now();
        let now_active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_active.fetch_max(now_active, Ordering::SeqCst);

        if let Some(barrier) = &self.barrier {
            tokio::time::timeout(Duration::from_secs(5), barrier.wait())
                .await
                .map_err(|_| LlmError::Protocol("预期并行的任务未能同时进入执行".into()))?;
        }
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }

        let res = self.inner.stream(request, cancel).await;
        self.active.fetch_sub(1, Ordering::SeqCst);
        self.intervals.lock().unwrap().push((start, Instant::now()));
        res
    }

    fn capabilities(&self, model: &str) -> ModelCaps {
        self.inner.capabilities(model)
    }
}

struct FixedModels(Arc<dyn Provider>);

impl ModelRouter for FixedModels {
    fn resolve(&self, tier: ModelTier) -> Result<ResolvedModel, String> {
        Ok(ResolvedModel {
            provider: self.0.clone(),
            model: format!("probe-{}", tier.as_str()),
            thinking: None,
            context_window: None,
        })
    }
}

fn step(id: &str, effect: StepEffect, touches: &[&str], needs: &[&str]) -> PlanStep {
    PlanStep {
        id: id.into(),
        goal: format!("执行步骤 {id}"),
        role: "开发".into(),
        needs: needs.iter().map(|s| (*s).to_string()).collect(),
        effect,
        touches: touches.iter().map(|s| (*s).to_string()).collect(),
        check: String::new(),
        budget: None,
        fallback: String::new(),
        status: StepStatus::Pending,
        outcome: String::new(),
    }
}

fn init_git_repo(dir: &Path) {
    std::fs::create_dir_all(dir.join("crates/sa-engine/src")).unwrap();
    std::fs::create_dir_all(dir.join("crates/alpha")).unwrap();
    std::fs::create_dir_all(dir.join("crates/beta")).unwrap();
    std::fs::write(dir.join("crates/sa-engine/src/tasks.rs"), "// tasks\n").unwrap();
    std::fs::write(dir.join("crates/alpha/lib.rs"), "// alpha\n").unwrap();
    std::fs::write(dir.join("crates/beta/lib.rs"), "// beta\n").unwrap();

    let run = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run(&["init", "-q"]);
    run(&["config", "user.name", "Test"]);
    run(&["config", "user.email", "test@localhost"]);
    run(&["add", "-A"]);
    run(&["commit", "-q", "--no-verify", "-m", "init"]);
}

fn boot(
    root: &Path,
    provider: Arc<dyn Provider>,
    max_parallel_bots: usize,
) -> (Arc<Engine>, Orchestrator, std::path::PathBuf) {
    let data = root.join("data");
    let work = root.join("work");
    init_git_repo(&work);
    let engine = Arc::new(Engine::new(Store::open_in_memory().unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    let settings = Settings {
        sessions_dir: data.join("sessions"),
        fence: Fence::new(&work, std::slice::from_ref(&data)).unwrap(),
        prompt: None,
        max_steps: 6,
        max_parallel_bots,
        max_parallel_harness: sa_orchestrator::DEFAULT_MAX_PARALLEL_HARNESS,
        allow_private_network: false,
        approval_timeout: Duration::from_secs(30),
        work_dir: data.join("tasks"),
        github: None,
        budget: Budget::default(),
        watchdog: Default::default(),
        routines: Default::default(),
    };
    let orch = Orchestrator::new(engine.clone(), Arc::new(FixedModels(provider)), settings);
    (engine, orch, work)
}

async fn wait_for_review(engine: &Engine, ids: &[TaskId]) {
    for _ in 0..500 {
        if ids
            .iter()
            .all(|id| engine.get_task(id).unwrap().state == TaskState::Review)
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let states: Vec<_> = ids
        .iter()
        .map(|id| (id.as_str().to_string(), engine.get_task(id).unwrap().state))
        .collect();
    panic!("任务未在预期时间内进入 Review：{states:?}");
}

#[tokio::test]
async fn two_read_steps_run_in_parallel() {
    let dir = tempfile::tempdir().unwrap();
    // 2 方 Barrier：如果两个读步骤被误串行，首个任务会卡死在 Barrier 直到超时失败。
    let probe = Arc::new(ProbeProvider::new(
        vec![
            MockReply::text("读任务 1 完成"),
            MockReply::text("读任务 2 完成"),
        ],
        Some(Arc::new(Barrier::new(2))),
        Duration::from_millis(20),
    ));
    let (engine, orch, work) = boot(dir.path(), probe.clone(), 3);
    let room = engine.list_rooms().unwrap().remove(0);
    let bot = engine.list_bots().unwrap().remove(0);

    let mut ids = Vec::new();
    for idx in 1..=2 {
        let task = engine
            .create_task(NewTask {
                room_id: room.id.clone(),
                title: format!("读步骤任务 {idx}"),
                scope: "只读分析 crates/sa-engine".into(),
                acceptance: String::new(),
                owner_bot_id: Some(bot.id.clone()),
                created_by: Sender::User,
                workspace: work.display().to_string(),
            })
            .unwrap();
        engine
            .update_plan(
                &task.id,
                vec![step("r1", StepEffect::Read, &["crates/sa-engine"], &[])],
                "设置只读步骤",
            )
            .unwrap();
        ids.push(task.id);
    }

    orch.resume_tasks();
    wait_for_review(&engine, &ids).await;

    assert_eq!(
        probe.max_active.load(Ordering::SeqCst),
        2,
        "两个读同一目录的步骤必须真正并行运行"
    );
    orch.shutdown().await;
}

#[tokio::test]
async fn two_write_steps_touching_same_directory_serialize() {
    let dir = tempfile::tempdir().unwrap();
    // 每次请求停留 120ms，只要发生并发，max_active 就会立刻升到 2。
    let probe = Arc::new(ProbeProvider::new(
        vec![
            MockReply::text("写任务 1 完成"),
            MockReply::text("写任务 2 完成"),
        ],
        None,
        Duration::from_millis(120),
    ));
    let (engine, orch, work) = boot(dir.path(), probe.clone(), 3);
    let room = engine.list_rooms().unwrap().remove(0);
    let bot = engine.list_bots().unwrap().remove(0);

    // 任务 1 写 crates/sa-engine，任务 2 写其子路径 crates/sa-engine/src/tasks.rs（touches 有交集）。
    let t1 = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "写目录任务 A".into(),
            scope: "修改 crates/sa-engine".into(),
            acceptance: String::new(),
            owner_bot_id: Some(bot.id.clone()),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &t1.id,
            vec![step("w1", StepEffect::Write, &["crates/sa-engine"], &[])],
            "写 crates/sa-engine",
        )
        .unwrap();

    let t2 = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "写目录任务 B".into(),
            scope: "修改 crates/sa-engine/src/tasks.rs".into(),
            acceptance: String::new(),
            owner_bot_id: Some(bot.id.clone()),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &t2.id,
            vec![step(
                "w2",
                StepEffect::Write,
                &["crates/sa-engine/src/tasks.rs"],
                &[],
            )],
            "写子文件",
        )
        .unwrap();

    orch.resume_tasks();
    wait_for_review(&engine, &[t1.id.clone(), t2.id.clone()]).await;

    assert_eq!(
        probe.max_active.load(Ordering::SeqCst),
        1,
        "写同一目录（含父子路径）的两个步骤必须严格串行"
    );
    {
        let intervals = probe.intervals.lock().unwrap();
        assert_eq!(intervals.len(), 2);
        assert!(
            intervals[0].1 <= intervals[1].0,
            "第二个写任务必须在第一个写任务完全结束后才开始"
        );
    }
    orch.shutdown().await;
}

#[tokio::test]
async fn disjoint_write_steps_run_in_parallel_with_isolated_workdirs_and_branches() {
    let dir = tempfile::tempdir().unwrap();
    let probe = Arc::new(ProbeProvider::new(
        vec![
            MockReply::text("写 alpha 完成"),
            MockReply::text("写 beta 完成"),
        ],
        Some(Arc::new(Barrier::new(2))),
        Duration::from_millis(20),
    ));
    let (engine, orch, work) = boot(dir.path(), probe.clone(), 3);
    let room = engine.list_rooms().unwrap().remove(0);
    let bot = engine.list_bots().unwrap().remove(0);

    let t1 = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "写 alpha".into(),
            scope: "改 crates/alpha".into(),
            acceptance: String::new(),
            owner_bot_id: Some(bot.id.clone()),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &t1.id,
            vec![step("w_a", StepEffect::Write, &["crates/alpha"], &[])],
            "写 alpha",
        )
        .unwrap();

    let t2 = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "写 beta".into(),
            scope: "改 crates/beta".into(),
            acceptance: String::new(),
            owner_bot_id: Some(bot.id.clone()),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &t2.id,
            vec![step("w_b", StepEffect::Write, &["crates/beta"], &[])],
            "写 beta",
        )
        .unwrap();

    orch.resume_tasks();
    wait_for_review(&engine, &[t1.id.clone(), t2.id.clone()]).await;

    assert_eq!(
        probe.max_active.load(Ordering::SeqCst),
        2,
        "写互不相交目录的两个步骤应并行运行"
    );
    let wd1 = engine
        .task_workdir(&t1.id)
        .unwrap()
        .expect("t1 应有独立工作目录");
    let wd2 = engine
        .task_workdir(&t2.id)
        .unwrap()
        .expect("t2 应有独立工作目录");
    assert_ne!(wd1.path, wd2.path, "并行写任务必须使用各自的独立目录");
    assert_ne!(wd1.branch, wd2.branch, "并行写任务必须使用各自的独立分支");
    assert!(wd1.branch.is_some() && wd2.branch.is_some());
    orch.shutdown().await;
}

#[tokio::test]
async fn external_steps_and_room_parallel_cap_enforce_serialization() {
    let dir = tempfile::tempdir().unwrap();
    let probe = Arc::new(ProbeProvider::new(
        vec![
            MockReply::text("外部操作完成"),
            MockReply::text("读操作完成"),
        ],
        None,
        Duration::from_millis(120),
    ));
    let (engine, orch, work) = boot(dir.path(), probe.clone(), 3);
    let room = engine.list_rooms().unwrap().remove(0);
    let bot = engine.list_bots().unwrap().remove(0);

    // 一个 external 步骤 + 一个完全不相交目录的 read 步骤：因为 external 一律串行，必须先后执行。
    let t_ext = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "外部推送".into(),
            scope: "执行外部操作".into(),
            acceptance: String::new(),
            owner_bot_id: Some(bot.id.clone()),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &t_ext.id,
            vec![step("ext1", StepEffect::External, &["crates/alpha"], &[])],
            "外部步骤",
        )
        .unwrap();

    let t_read = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "只读检查".into(),
            scope: "只读 crates/beta".into(),
            acceptance: String::new(),
            owner_bot_id: Some(bot.id.clone()),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &t_read.id,
            vec![step("r1", StepEffect::Read, &["crates/beta"], &[])],
            "只读步骤",
        )
        .unwrap();

    orch.resume_tasks();
    wait_for_review(&engine, &[t_ext.id.clone(), t_read.id.clone()]).await;
    assert_eq!(
        probe.max_active.load(Ordering::SeqCst),
        1,
        "external 步骤必须与其他步骤严格串行"
    );
    orch.shutdown().await;

    // 再测房间 max_parallel_bots = 1：即便两个都是 Read 步骤，也必须受房间并发上限约束而串行。
    let dir2 = tempfile::tempdir().unwrap();
    let probe2 = Arc::new(ProbeProvider::new(
        vec![MockReply::text("读 1"), MockReply::text("读 2")],
        None,
        Duration::from_millis(100),
    ));
    let (engine2, orch2, work2) = boot(dir2.path(), probe2.clone(), 1);
    let room2 = engine2.list_rooms().unwrap().remove(0);
    let bot2 = engine2.list_bots().unwrap().remove(0);
    let mut ids2 = Vec::new();
    for i in 1..=2 {
        let t = engine2
            .create_task(NewTask {
                room_id: room2.id.clone(),
                title: format!("限流读 {i}"),
                scope: "只读".into(),
                acceptance: String::new(),
                owner_bot_id: Some(bot2.id.clone()),
                created_by: Sender::User,
                workspace: work2.display().to_string(),
            })
            .unwrap();
        engine2
            .update_plan(
                &t.id,
                vec![step("r", StepEffect::Read, &["crates/alpha"], &[])],
                "只读",
            )
            .unwrap();
        ids2.push(t.id);
    }
    orch2.resume_tasks();
    wait_for_review(&engine2, &ids2).await;
    assert_eq!(
        probe2.max_active.load(Ordering::SeqCst),
        1,
        "房间 max_parallel_bots=1 时必须串行执行"
    );
    orch2.shutdown().await;
}

#[tokio::test]
async fn plan_scheduler_provisions_isolated_branches_for_parallel_disjoint_writes() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("repo");
    let work_root = dir.path().join("step-workdirs");
    init_git_repo(&work);

    let engine = Arc::new(Engine::new(Store::open_in_memory().unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    let room = engine.list_rooms().unwrap().remove(0);
    let bot = engine.list_bots().unwrap().remove(0);
    let task = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "并行写隔离分支测试".into(),
            scope: "两个写步骤并行改不同目录".into(),
            acceptance: String::new(),
            owner_bot_id: Some(bot.id),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &task.id,
            vec![
                step("wa", StepEffect::Write, &["crates/alpha"], &[]),
                step("wb", StepEffect::Write, &["crates/beta"], &[]),
                step("merge", StepEffect::Write, &["crates"], &["wa", "wb"]),
            ],
            "两个互不相交写步骤 + 合并步骤",
        )
        .unwrap();

    let barrier = Arc::new(Barrier::new(2));
    let scheduler = PlanScheduler::new(
        engine.clone(),
        SchedulerLimits {
            room_max_parallel: 3,
            global_max_parallel: 3,
            remaining_budget: None,
        },
    )
    .with_isolated_writes(work.clone(), work_root);

    let b = barrier.clone();
    let report = scheduler
        .execute(&room.id, &task.id, CancellationToken::new(), move |ctx| {
            let b = b.clone();
            async move {
                assert!(
                    ctx.isolated_workdir.is_some(),
                    "Write 步骤 {} 应分配独立任务目录与分支",
                    ctx.step.id
                );
                if matches!(ctx.step.id.as_str(), "wa" | "wb") {
                    tokio::time::timeout(Duration::from_secs(5), b.wait())
                        .await
                        .map_err(|_| "两个互不相交写步骤未能并行执行".to_string())?;
                }
                Ok(format!("{} 完成", ctx.step.id))
            }
        })
        .await
        .unwrap();

    assert_eq!(report.completed_steps.len(), 3);
    assert!(report.failed_steps.is_empty());
    let wd_a = report.step_workdirs.get("wa").unwrap();
    let wd_b = report.step_workdirs.get("wb").unwrap();
    assert_ne!(wd_a.path, wd_b.path);
    assert_ne!(wd_a.branch, wd_b.branch);
    assert!(wd_a.branch.as_deref().unwrap().ends_with("-wa"));
    assert!(wd_b.branch.as_deref().unwrap().ends_with("-wb"));
    cleanup_step_workdirs(&task.id, &report).await;
}

/// 分阶段并发探针：第 1 轮（Read 阶段）用 2 方 Barrier 验证并行，第 2 轮（plan_update 进入 External 后）
/// 停留 120ms 并统计最大并发度与时间区间，严格证明两个任务的 External 阶段绝不重叠。
struct PhaseTransitionProvider {
    read_barrier: Arc<Barrier>,
    ext_delay: Duration,
    read_active: Arc<AtomicUsize>,
    max_read_active: Arc<AtomicUsize>,
    ext_active: Arc<AtomicUsize>,
    max_ext_active: Arc<AtomicUsize>,
    ext_intervals: Arc<Mutex<Vec<(Instant, Instant)>>>,
}

#[async_trait]
impl Provider for PhaseTransitionProvider {
    async fn stream(
        &self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<EventStream, LlmError> {
        // 如果消息历史里已出现 `plan_update` 的工具返回，说明该任务已完成 Read 并获准进入 External 阶段。
        let in_external_phase = request
            .messages
            .iter()
            .any(|m| m.content.contains("计划已落盘"));
        if !in_external_phase {
            let now = self.read_active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_read_active.fetch_max(now, Ordering::SeqCst);
            tokio::time::timeout(Duration::from_secs(5), self.read_barrier.wait())
                .await
                .map_err(|_| LlmError::Protocol("两个任务的 Read 阶段未能并行".into()))?;
            self.read_active.fetch_sub(1, Ordering::SeqCst);

            let args = serde_json::json!({
                "reason": "读取完成，进入外部步骤",
                "step_updates": [
                    { "id": "r1", "status": "done", "outcome": "读取完成" },
                    { "id": "ext1", "status": "running" }
                ]
            })
            .to_string();
            let mock = MockProvider::scripted(vec![MockReply::tool_calls(
                "",
                &[("pu_1", "plan_update", &args)],
            )]);
            mock.stream(request, cancel).await
        } else {
            let start = Instant::now();
            let now = self.ext_active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_ext_active.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(self.ext_delay).await;
            self.ext_active.fetch_sub(1, Ordering::SeqCst);
            self.ext_intervals
                .lock()
                .unwrap()
                .push((start, Instant::now()));

            let mock = MockProvider::scripted(vec![MockReply::text("外部步骤执行完成")]);
            mock.stream(request, cancel).await
        }
    }

    fn capabilities(&self, model: &str) -> ModelCaps {
        MockProvider::scripted(vec![]).capabilities(model)
    }
}

#[tokio::test]
async fn two_read_first_plans_advancing_into_external_steps_never_overlap() {
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(PhaseTransitionProvider {
        read_barrier: Arc::new(Barrier::new(2)),
        ext_delay: Duration::from_millis(120),
        read_active: Arc::new(AtomicUsize::new(0)),
        max_read_active: Arc::new(AtomicUsize::new(0)),
        ext_active: Arc::new(AtomicUsize::new(0)),
        max_ext_active: Arc::new(AtomicUsize::new(0)),
        ext_intervals: Arc::new(Mutex::new(Vec::new())),
    });
    let (engine, orch, work) = boot(dir.path(), provider.clone(), 3);
    let room = engine.list_rooms().unwrap().remove(0);
    let bot = engine.list_bots().unwrap().remove(0);

    let mut ids = Vec::new();
    for idx in 1..=2 {
        let task = engine
            .create_task(NewTask {
                room_id: room.id.clone(),
                title: format!("先读后外部任务 {idx}"),
                scope: "先只读探索，再切入 external 步骤".into(),
                acceptance: String::new(),
                owner_bot_id: Some(bot.id.clone()),
                created_by: Sender::User,
                workspace: work.display().to_string(),
            })
            .unwrap();
        engine
            .update_plan(
                &task.id,
                vec![
                    step("r1", StepEffect::Read, &["crates/alpha"], &[]),
                    step("ext1", StepEffect::External, &[], &["r1"]),
                ],
                "两阶段计划：先读后外部",
            )
            .unwrap();
        ids.push(task.id);
    }

    orch.resume_tasks();
    wait_for_review(&engine, &ids).await;

    assert_eq!(
        provider.max_read_active.load(Ordering::SeqCst),
        2,
        "两个任务的 Read 阶段必须真正并行执行"
    );
    assert_eq!(
        provider.max_ext_active.load(Ordering::SeqCst),
        1,
        "两个任务通过 plan_update 进入 External 阶段后绝不能并发重叠"
    );
    {
        let intervals = provider.ext_intervals.lock().unwrap();
        assert_eq!(intervals.len(), 2);
        assert!(
            intervals[0].1 <= intervals[1].0,
            "第二个任务的 External 阶段必须等第一个任务完成后才能执行"
        );
    }
    orch.shutdown().await;
}

/// 交换写目录并发探针：任务 A（alpha -> beta）与任务 B（beta -> alpha）先并行执行各自第一步，
/// 任务 A 故意先发一次缺少 `outcome` 的非法 `plan_update`（应在不释放 alpha 锁的前提下被拒绝），
/// 再发合法切换；全程监控 alpha 和 beta 的最大并发数，严格保证二者均 ≤ 1。
struct SwapWriteProbeProvider {
    phase1_barrier: Arc<Barrier>,
    alpha_active: Arc<AtomicUsize>,
    max_alpha_active: Arc<AtomicUsize>,
    beta_active: Arc<AtomicUsize>,
    max_beta_active: Arc<AtomicUsize>,
    a_rejected: Arc<AtomicUsize>,
}

#[async_trait]
impl Provider for SwapWriteProbeProvider {
    async fn stream(
        &self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<EventStream, LlmError> {
        let is_task_a = request
            .messages
            .iter()
            .any(|m| m.content.contains("交换写任务 A"));
        let has_plan_ok = request
            .messages
            .iter()
            .any(|m| m.content.contains("计划已落盘"));
        let has_plan_err = request
            .messages
            .iter()
            .any(|m| m.content.contains("写明结论"));

        if is_task_a {
            if !has_plan_err && !has_plan_ok {
                // A 阶段 1（持有 alpha）：与 B 并行进入，然后提交缺少 outcome 的非法 plan_update。
                let now = self.alpha_active.fetch_add(1, Ordering::SeqCst) + 1;
                self.max_alpha_active.fetch_max(now, Ordering::SeqCst);
                tokio::time::timeout(Duration::from_secs(5), self.phase1_barrier.wait())
                    .await
                    .map_err(|_| LlmError::Protocol("A/B 第一阶段未能并行".into()))?;
                let bad_args = serde_json::json!({
                    "reason": "非法切换（缺少 outcome）",
                    "step_updates": [
                        { "id": "a1", "status": "done", "outcome": "" },
                        { "id": "a2", "status": "running" }
                    ]
                })
                .to_string();
                let mock = MockProvider::scripted(vec![MockReply::tool_calls(
                    "",
                    &[("bad_pu", "plan_update", &bad_args)],
                )]);
                mock.stream(request, cancel).await
            } else if !has_plan_ok {
                // A 收到非法更新被拒的反馈：此时仍持有 alpha 锁，停留 100ms 检验 B 绝不能趁机抢入 alpha！
                self.a_rejected.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(100)).await;
                self.alpha_active.fetch_sub(1, Ordering::SeqCst);

                let good_args = serde_json::json!({
                    "reason": "补齐 outcome 并切到 beta",
                    "step_updates": [
                        { "id": "a1", "status": "done", "outcome": "alpha 已改完" },
                        { "id": "a2", "status": "running" }
                    ]
                })
                .to_string();
                let mock = MockProvider::scripted(vec![MockReply::tool_calls(
                    "",
                    &[("good_pu_a", "plan_update", &good_args)],
                )]);
                mock.stream(request, cancel).await
            } else {
                // A 阶段 2（已获准持有 beta）
                let now = self.beta_active.fetch_add(1, Ordering::SeqCst) + 1;
                self.max_beta_active.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(80)).await;
                self.beta_active.fetch_sub(1, Ordering::SeqCst);
                let mock = MockProvider::scripted(vec![MockReply::text("A 两步均完成")]);
                mock.stream(request, cancel).await
            }
        } else if !has_plan_ok {
            // B 阶段 1（持有 beta）：与 A 并行进入，停留 30ms 后提交合法切换（切到 alpha）。
            let now = self.beta_active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_beta_active.fetch_max(now, Ordering::SeqCst);
            tokio::time::timeout(Duration::from_secs(5), self.phase1_barrier.wait())
                .await
                .map_err(|_| LlmError::Protocol("A/B 第一阶段未能并行".into()))?;
            tokio::time::sleep(Duration::from_millis(30)).await;
            self.beta_active.fetch_sub(1, Ordering::SeqCst);

            let good_args = serde_json::json!({
                "reason": "beta 已改完，切到 alpha",
                "step_updates": [
                    { "id": "b1", "status": "done", "outcome": "beta 已改完" },
                    { "id": "b2", "status": "running" }
                ]
            })
            .to_string();
            let mock = MockProvider::scripted(vec![MockReply::tool_calls(
                "",
                &[("good_pu_b", "plan_update", &good_args)],
            )]);
            mock.stream(request, cancel).await
        } else {
            // B 阶段 2（已获准持有 alpha）
            let now = self.alpha_active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_alpha_active.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(80)).await;
            self.alpha_active.fetch_sub(1, Ordering::SeqCst);
            let mock = MockProvider::scripted(vec![MockReply::text("B 两步均完成")]);
            mock.stream(request, cancel).await
        }
    }

    fn capabilities(&self, model: &str) -> ModelCaps {
        MockProvider::scripted(vec![]).capabilities(model)
    }
}

#[tokio::test]
async fn exchanging_write_scopes_with_rejected_plan_update_never_overlaps() {
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(SwapWriteProbeProvider {
        phase1_barrier: Arc::new(Barrier::new(2)),
        alpha_active: Arc::new(AtomicUsize::new(0)),
        max_alpha_active: Arc::new(AtomicUsize::new(0)),
        beta_active: Arc::new(AtomicUsize::new(0)),
        max_beta_active: Arc::new(AtomicUsize::new(0)),
        a_rejected: Arc::new(AtomicUsize::new(0)),
    });
    let (engine, orch, work) = boot(dir.path(), provider.clone(), 3);
    let room = engine.list_rooms().unwrap().remove(0);
    let bot = engine.list_bots().unwrap().remove(0);

    let ta = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "交换写任务 A".into(),
            scope: "先写 alpha 再写 beta".into(),
            acceptance: String::new(),
            owner_bot_id: Some(bot.id.clone()),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &ta.id,
            vec![
                step("a1", StepEffect::Write, &["crates/alpha"], &[]),
                step("a2", StepEffect::Write, &["crates/beta"], &["a1"]),
            ],
            "A 计划：alpha -> beta",
        )
        .unwrap();

    let tb = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "交换写任务 B".into(),
            scope: "先写 beta 再写 alpha".into(),
            acceptance: String::new(),
            owner_bot_id: Some(bot.id.clone()),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &tb.id,
            vec![
                step("b1", StepEffect::Write, &["crates/beta"], &[]),
                step("b2", StepEffect::Write, &["crates/alpha"], &["b1"]),
            ],
            "B 计划：beta -> alpha",
        )
        .unwrap();

    orch.resume_tasks();
    wait_for_review(&engine, &[ta.id.clone(), tb.id.clone()]).await;

    assert_eq!(
        provider.a_rejected.load(Ordering::SeqCst),
        1,
        "任务 A 缺少 outcome 的非法 plan_update 应被前置校验拒绝"
    );
    assert_eq!(
        provider.max_alpha_active.load(Ordering::SeqCst),
        1,
        "crates/alpha 写锁绝不能在非法更新被拒或交换阶段时发生并发重叠"
    );
    assert_eq!(
        provider.max_beta_active.load(Ordering::SeqCst),
        1,
        "crates/beta 写锁绝不能发生并发重叠"
    );
    orch.shutdown().await;
}

const FAKE_HARNESS: &str = env!("CARGO_BIN_EXE_sa-fake-harness");

struct GateProvider {
    gate: Arc<tokio::sync::Notify>,
    entered: Arc<tokio::sync::Notify>,
    calls: Arc<AtomicUsize>,
    release_first_only: bool,
}

#[async_trait]
impl Provider for GateProvider {
    async fn stream(
        &self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<EventStream, LlmError> {
        let idx = self.calls.fetch_add(1, Ordering::SeqCst);
        if idx == 0 || !self.release_first_only {
            self.entered.notify_waiters();
            tokio::select! {
                _ = self.gate.notified() => {}
                _ = cancel.cancelled() => return Err(LlmError::Cancelled),
            }
        }
        MockProvider::scripted(vec![MockReply::text("内置任务完成")])
            .stream(request, cancel)
            .await
    }

    fn capabilities(&self, model: &str) -> ModelCaps {
        MockProvider::scripted(vec![]).capabilities(model)
    }
}

#[tokio::test]
async fn harness_plan_edited_during_approval_acquires_external_slot_before_launch() {
    let dir = tempfile::tempdir().unwrap();
    let gate = Arc::new(tokio::sync::Notify::new());
    let entered = Arc::new(tokio::sync::Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(GateProvider {
        gate: gate.clone(),
        entered: entered.clone(),
        calls: calls.clone(),
        release_first_only: true,
    });
    let (engine, orch, work) = boot(dir.path(), provider, 3);
    let room = engine.list_rooms().unwrap().remove(0);
    let builtin_bot = engine.list_bots().unwrap().remove(0);
    let harness_bot = engine
        .create_harness_bot(
            "外部工具",
            ModelTier::Mid,
            "",
            sa_protocol::Harness::Command,
            &format!("\"{FAKE_HARNESS}\""),
        )
        .unwrap();
    engine.add_room_member(&room.id, &harness_bot.id).unwrap();

    // 任务 A（harness）：初始计划为 Write crates/alpha；标题带「慢」让 sa-fake-harness 启动后保持运行。
    let task_a = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "慢速发布任务 A".into(),
            scope: "慢：等待审批后执行".into(),
            acceptance: String::new(),
            owner_bot_id: Some(harness_bot.id.clone()),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &task_a.id,
            vec![step("wa", StepEffect::Write, &["crates/alpha"], &[])],
            "初始写 alpha 计划",
        )
        .unwrap();

    // 任务 B（内置）：初始计划为 Write crates/beta，与任务 A 互不相交，可并行启动。
    let task_b = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "并行写任务 B".into(),
            scope: "写 beta".into(),
            acceptance: String::new(),
            owner_bot_id: Some(builtin_bot.id.clone()),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &task_b.id,
            vec![step("wb", StepEffect::Write, &["crates/beta"], &[])],
            "初始写 beta 计划",
        )
        .unwrap();

    let entered_wait = entered.notified();
    tokio::pin!(entered_wait);
    entered_wait.as_mut().enable();
    orch.resume_tasks();

    // 等待任务 B 进入运行，且任务 A 发出 harness 启动审批卡。
    tokio::time::timeout(Duration::from_secs(5), entered_wait)
        .await
        .expect("任务 B 应已并行启动");
    let mut approval_id = None;
    for _ in 0..300 {
        let msgs = engine.list_messages(&room.id, None, 100).unwrap().messages;
        if let Some(id) = msgs.iter().find_map(|m| {
            m.steps
                .iter()
                .find_map(|s| s.approval.as_ref().map(|a| a.id.clone()))
        }) {
            approval_id = Some(id);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let approval_id = approval_id.expect("任务 A 应产生 harness 启动审批");

    // 审批等待期间且任务 B 正在运行时，将任务 A 的计划修订为 External（此时刷新会因与 B 冲突而暂不覆写）。
    engine
        .update_plan(
            &task_a.id,
            vec![step("ext_pub", StepEffect::External, &[], &[])],
            "审批期间改为外部发布步骤",
        )
        .unwrap();

    // 放行任务 B 并等其完成进入 Review。
    gate.notify_waiters();
    wait_for_review(&engine, std::slice::from_ref(&task_b.id)).await;

    // 批准任务 A 启动 harness，等待 sa-fake-harness 真正启动并输出步骤（说明已通过 sync_plan_slot_for_launch）。
    assert!(orch.decide(&approval_id, sa_protocol::ApprovalDecision::Once));
    let mut harness_running = false;
    for _ in 0..300 {
        let msgs = engine.list_messages(&room.id, None, 100).unwrap().messages;
        if msgs.iter().any(|m| {
            m.task_id.as_ref() == Some(&task_a.id)
                && m.steps.iter().any(|s| s.title.contains("等一下"))
        }) {
            harness_running = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(harness_running, "审批后任务 A 的 harness 应已启动运行");

    // 此时任务 A 必须已持有修订后的 External 实时槽位：新排队的只读任务 C 不得被并发放行！
    let task_c = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "后续只读任务 C".into(),
            scope: "只读 beta".into(),
            acceptance: String::new(),
            owner_bot_id: Some(builtin_bot.id.clone()),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &task_c.id,
            vec![step("rc", StepEffect::Read, &["crates/beta"], &[])],
            "只读任务 C",
        )
        .unwrap();
    orch.resume_tasks();

    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(
        engine.get_task(&task_c.id).unwrap().state,
        TaskState::Open,
        "任务 A 审批后已按修订后的 External 槽位运行，后续只读任务 C 必须排队等待"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "任务 C 不得在任务 A 运行期间发起模型调用"
    );

    // 停下任务 A 后，任务 C 应立刻被调度并完成。
    assert!(orch.stop_task(&task_a.id));
    wait_for_review(&engine, std::slice::from_ref(&task_c.id)).await;
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    orch.shutdown().await;
}

#[tokio::test]
async fn two_approved_harness_tasks_with_single_permit_and_external_edit_do_not_deadlock() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let work = dir.path().join("work");
    init_git_repo(&work);
    let engine = Arc::new(Engine::new(Store::open_in_memory().unwrap()).unwrap());
    engine.ensure_defaults().unwrap();
    let settings = Settings {
        sessions_dir: data.join("sessions"),
        fence: Fence::new(&work, std::slice::from_ref(&data)).unwrap(),
        prompt: None,
        max_steps: 6,
        max_parallel_bots: 3,
        // 仅允许 1 个 harness 进程并发，专门验证双任务审批 + 计划改为 External 时绝不 AB-BA 死锁。
        max_parallel_harness: 1,
        allow_private_network: false,
        approval_timeout: Duration::from_secs(30),
        work_dir: data.join("tasks"),
        github: None,
        budget: Budget::default(),
        watchdog: Default::default(),
        routines: Default::default(),
    };
    let mock = Arc::new(MockProvider::scripted(vec![]));
    let orch = Orchestrator::new(engine.clone(), Arc::new(FixedModels(mock)), settings);
    let room = engine.list_rooms().unwrap().remove(0);
    let bot_a = engine
        .create_harness_bot(
            "工具甲",
            ModelTier::Mid,
            "",
            sa_protocol::Harness::Command,
            &format!("\"{FAKE_HARNESS}\""),
        )
        .unwrap();
    let bot_b = engine
        .create_harness_bot(
            "工具乙",
            ModelTier::Mid,
            "",
            sa_protocol::Harness::Command,
            &format!("\"{FAKE_HARNESS}\""),
        )
        .unwrap();
    engine.add_room_member(&room.id, &bot_a.id).unwrap();
    engine.add_room_member(&room.id, &bot_b.id).unwrap();

    let task_a = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "Harness 任务 A".into(),
            scope: "写 alpha".into(),
            acceptance: String::new(),
            owner_bot_id: Some(bot_a.id),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &task_a.id,
            vec![step("wa", StepEffect::Write, &["crates/alpha"], &[])],
            "写 alpha",
        )
        .unwrap();

    let task_b = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "Harness 任务 B".into(),
            scope: "写 beta".into(),
            acceptance: String::new(),
            owner_bot_id: Some(bot_b.id),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &task_b.id,
            vec![step("wb", StepEffect::Write, &["crates/beta"], &[])],
            "写 beta",
        )
        .unwrap();

    orch.resume_tasks();

    // 等两个 harness 任务都发出启动审批卡。
    let mut approvals: Vec<(TaskId, sa_protocol::ApprovalId)> = Vec::new();
    for _ in 0..300 {
        let msgs = engine.list_messages(&room.id, None, 100).unwrap().messages;
        approvals = msgs
            .iter()
            .filter_map(|m| {
                let tid = m.task_id.clone()?;
                let aid = m
                    .steps
                    .iter()
                    .find_map(|s| s.approval.as_ref().map(|a| a.id.clone()))?;
                Some((tid, aid))
            })
            .collect();
        if approvals.len() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(approvals.len(), 2, "A 和 B 均应发出启动审批卡");

    // 审批前把 A 改成 External（与 B 冲突），再依次批准 A 和 B：二者不得死锁，都应顺利进入 Review。
    engine
        .update_plan(
            &task_a.id,
            vec![step("ext_a", StepEffect::External, &[], &[])],
            "改为外部发布",
        )
        .unwrap();
    orch.notify_plan_updated();

    let aid_a = approvals
        .iter()
        .find(|(tid, _)| tid == &task_a.id)
        .unwrap()
        .1
        .clone();
    let aid_b = approvals
        .iter()
        .find(|(tid, _)| tid == &task_b.id)
        .unwrap()
        .1
        .clone();
    assert!(orch.decide(&aid_a, sa_protocol::ApprovalDecision::Once));
    assert!(orch.decide(&aid_b, sa_protocol::ApprovalDecision::Once));

    wait_for_review(&engine, &[task_a.id, task_b.id]).await;
    orch.shutdown().await;
}

#[tokio::test]
async fn plan_edit_removing_conflict_unblocks_waiting_launch_immediately() {
    let dir = tempfile::tempdir().unwrap();
    let gate = Arc::new(tokio::sync::Notify::new());
    let entered = Arc::new(tokio::sync::Notify::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let provider = Arc::new(GateProvider {
        gate: gate.clone(),
        entered: entered.clone(),
        calls: calls.clone(),
        release_first_only: true,
    });
    let (engine, orch, work) = boot(dir.path(), provider, 3);
    let room = engine.list_rooms().unwrap().remove(0);
    let builtin_bot = engine.list_bots().unwrap().remove(0);
    let harness_bot = engine
        .create_harness_bot(
            "外部执行者",
            ModelTier::Mid,
            "",
            sa_protocol::Harness::Command,
            &format!("\"{FAKE_HARNESS}\""),
        )
        .unwrap();
    engine.add_room_member(&room.id, &harness_bot.id).unwrap();

    // 任务 B（内置）先占住 crates/beta 写锁并阻塞在 gate 上。
    let task_b = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "长耗时写任务 B".into(),
            scope: "写 beta".into(),
            acceptance: String::new(),
            owner_bot_id: Some(builtin_bot.id),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &task_b.id,
            vec![step("wb", StepEffect::Write, &["crates/beta"], &[])],
            "写 beta",
        )
        .unwrap();

    // 任务 A（harness）初始计划与 B 不相交（Write alpha），进入启动审批等待。
    let task_a = engine
        .create_task(NewTask {
            room_id: room.id.clone(),
            title: "待解除冲突的 Harness 任务 A".into(),
            scope: "等待审批".into(),
            acceptance: String::new(),
            owner_bot_id: Some(harness_bot.id),
            created_by: Sender::User,
            workspace: work.display().to_string(),
        })
        .unwrap();
    engine
        .update_plan(
            &task_a.id,
            vec![step("wa", StepEffect::Write, &["crates/alpha"], &[])],
            "写 alpha",
        )
        .unwrap();

    let entered_wait = entered.notified();
    tokio::pin!(entered_wait);
    entered_wait.as_mut().enable();
    orch.resume_tasks();

    tokio::time::timeout(Duration::from_secs(5), entered_wait)
        .await
        .expect("任务 B 应已启动并停在 gate");
    let mut approval_id = None;
    for _ in 0..300 {
        let msgs = engine.list_messages(&room.id, None, 100).unwrap().messages;
        if let Some(id) = msgs.iter().find_map(|m| {
            m.steps
                .iter()
                .find_map(|s| s.approval.as_ref().map(|a| a.id.clone()))
        }) {
            approval_id = Some(id);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let approval_id = approval_id.expect("任务 A 应发出启动审批卡");

    // 审批前把 A 改为 External，再批准 A：此时 A 因与正在运行的 B 冲突而停在启动准入等待。
    engine
        .update_plan(
            &task_a.id,
            vec![step("ext_a", StepEffect::External, &[], &[])],
            "暂时改为外部步骤",
        )
        .unwrap();
    assert!(orch.decide(&approval_id, sa_protocol::ApprovalDecision::Once));
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(
        engine.get_task(&task_a.id).unwrap().state,
        TaskState::Working,
        "任务 A 应在准入等待中，尚未因旧计划误放行完成"
    );

    // 在 B 仍未结束时，把 A 改回与 B 无冲突的 Read crates/alpha 并通知调度器：
    // A 必须立刻重载最新计划并完成，绝不能被过时的 External 计划继续卡住！
    engine
        .update_plan(
            &task_a.id,
            vec![step("ra", StepEffect::Read, &["crates/alpha"], &[])],
            "改为只读 alpha 以解除冲突",
        )
        .unwrap();
    orch.notify_plan_updated();

    wait_for_review(&engine, std::slice::from_ref(&task_a.id)).await;
    assert_eq!(
        engine.get_task(&task_b.id).unwrap().state,
        TaskState::Working,
        "任务 A 应在任务 B 结束前就被新计划解除阻塞并完成"
    );

    gate.notify_waiters();
    wait_for_review(&engine, std::slice::from_ref(&task_b.id)).await;
    orch.shutdown().await;
}
