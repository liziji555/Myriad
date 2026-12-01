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
