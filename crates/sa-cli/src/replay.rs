//! `sa replay`：回放任务。`sa serve` 或桌面端开着时，list / save / runs / compare 走它的接口；
//! run 和 holdout 要独占数据目录，只能在服务没开时用。
//!
//! `sa replay run` 把考卷在独立目录里从起始提交重跑一遍：不开任务，让主 Bot 直接在独立目录里做一轮，
//! 录过的模型响应直接回放；跑完逐条执行验收命令，记下成败、花费、用时和录制命中，再删掉独立目录。
//! 轨迹留在 `<数据目录>/traces/replay/<结果编号>.jsonl`（留出集的不留）。不依赖团队任务编排。

use crate::app::{init_logging, open_state, App, RunArgs};
use crate::live::{encode_segment, LiveClient};
use crate::paths::DataDir;
use anyhow::{Context, Result};
use clap::Subcommand;
use sa_engine::{
    Engine, Protected, ReplayCheck, ReplayComparison, ReplayRun, ReplayTask, Role, SUITE_HOLDOUT,
};
use sa_protocol::{BotId, TaskId};
use sa_server::SaveReplayRequest;
use sa_tools::{Fence, Tool, ToolCtx};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

/// 每条验收命令最多跑多久，和平时任务验收的上限一样。
const CHECK_TIMEOUT_SECS: u64 = 600;

#[derive(Debug, Subcommand)]
pub enum ReplayCommand {
    /// 列出回放任务
    List {
        /// 只看这个任务集：baseline（基础集）或 history（历史集）
        #[arg(long, value_name = "任务集")]
        suite: Option<String>,
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
    /// 把一个验收通过的任务存成回放任务（验收时会自动存，这里补存）
    Save {
        /// 任务 ID
        task: String,
    },
    /// 在独立目录里从起始提交重跑考卷，记下成败、花费、用时和录制命中
    Run {
        /// 回放任务 ID；不给时跑 --suite 里的全部
        ids: Vec<String>,
        /// 跑这个任务集里的全部：baseline 或 history
        #[arg(long, value_name = "任务集")]
        suite: Option<String>,
        /// 重跑中要批准的命令都批准（不给时一律拒绝）
        #[arg(long)]
        yes: bool,
        /// 一道题最多跑多少分钟，到了就停下记成没过
        #[arg(long, value_name = "分钟", default_value_t = 30)]
        minutes: u64,
        /// 用不联网的假模型
        #[arg(long)]
        mock: bool,
        /// 跳过旧录制，真实调用模型并覆写录制（评测候选版本时使用）
        #[arg(long)]
        live: bool,
        /// 用这个配置版本里的主 Bot（人设、档位）来跑，编号开头即可；不切换现行版本。不给时用现行配置
        #[arg(long, value_name = "版本")]
        version: Option<String>,
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
    /// 列出回放结果
    Runs {
        /// 只看这道考卷的
        replay: Option<String>,
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
    /// 按考卷配对比较两个配置版本的回放结果：成功率、花费、用时的差异和符号检验 p 值
    Compare {
        /// 版本 A（对照，通常是现行版本），编号开头即可
        a: String,
        /// 版本 B（要比较的版本）
        b: String,
        /// 只看这个任务集：baseline、history 或 holdout（留出集）
        #[arg(long, value_name = "任务集")]
        suite: Option<String>,
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
    /// 留出集：放在受保护目录里，进化进程看不到
    Holdout {
        #[command(subcommand)]
        command: HoldoutCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum HoldoutCommand {
    /// 列出留出集里的考卷
    List {
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
    /// 把历史集的考卷移进留出集：从数据库里删掉，它在搜索集上的成绩也一起删掉
    Add {
        /// 回放任务 ID
        ids: Vec<String>,
        /// 从历史集里随机抽这么多道
        #[arg(long, value_name = "道数")]
        random: Option<usize>,
    },
    /// 列出留出集上的回放结果
    Runs {
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
    /// 核对受保护目录有没有被改过
    Check {
        /// 看过改动没问题：按现在的内容重新记下
        #[arg(long)]
        accept: bool,
    },
}

fn protected<'a>(data_dir: &DataDir, engine: &'a Engine) -> Protected<'a> {
    Protected::new(engine, data_dir.protected(), Role::from_env())
}

pub fn run(data_dir: &DataDir, command: ReplayCommand) -> Result<ExitCode> {
    init_logging(tracing::Level::WARN);
    dispatch(data_dir, command)
}

pub(crate) fn dispatch(data_dir: &DataDir, command: ReplayCommand) -> Result<ExitCode> {
    let mut out = std::io::stdout();
    if matches!(
        command,
        ReplayCommand::List { .. }
            | ReplayCommand::Save { .. }
            | ReplayCommand::Runs { .. }
            | ReplayCommand::Compare { .. }
    ) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        if let Some(client) = runtime.block_on(crate::live::connect_unless_free(data_dir))? {
            return runtime.block_on(online(&client, command, &mut out));
        }
    } else {
        data_dir.create()?;
        // 多线程测试或刚关闭服务时，Linux flock 可能短暂被子进程继承，无 server.addr 时短暂重试几轮。
        let mut locked = false;
        for attempt in 0..6 {
            if crate::app::try_acquire_data_dir_lock(&data_dir.lock())?.is_some() {
                locked = true;
                break;
            }
            if data_dir.server_addr().exists() || attempt == 5 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if !locked {
            anyhow::bail!(
                "sa serve 或桌面端正开着这个数据目录。sa replay run 和 sa replay holdout 要独占它，先关掉服务再运行。"
            );
        }
    }
    if let ReplayCommand::Run {
        ids,
        suite,
        yes,
        minutes,
        mock,
        live,
        version,
        json,
    } = command
    {
        let replays = {
            let (engine, _lock) = open_state(data_dir)?;
            if ids.is_empty() {
                let Some(suite) = suite else {
                    anyhow::bail!("给出回放任务 ID，或者用 --suite 跑一整个任务集。");
                };
                if suite == SUITE_HOLDOUT {
                    protected(data_dir, &engine).holdout_tasks()?
                } else {
                    engine.list_replay_tasks(Some(&suite))?
                }
            } else {
                let mut replays = Vec::new();
                for id in &ids {
                    replays.push(match engine.get_replay_task(id) {
                        // 进化进程连留出集的编号都不该知道，找不到就是找不到，不去受保护目录里查。
                        Err(sa_engine::EngineError::NotFound(_))
                            if Role::from_env() == Role::Core =>
                        {
                            protected(data_dir, &engine).holdout_task(id)?
                        }
                        other => other?,
                    });
                }
                replays
            }
        };
        let version = match version {
            Some(prefix) => Some(find_version(&open_state(data_dir)?.0, &prefix)?),
            None => None,
        };
        let options = Options {
            approve: yes,
            limit: Duration::from_secs(minutes.max(1) * 60),
            version,
            live,
        };
        let open = |dir: &Path| {
            let args = RunArgs {
                workdir: Some(dir.to_path_buf()),
                mock,
            };
            App::open(data_dir, &args)
        };
        let runs = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?
            .block_on(async {
                let mut runs = Vec::new();
                for replay in &replays {
                    let run = replay_one(data_dir, replay, &options, &open).await?;
                    if !json {
                        print_run(&mut out, &run)?;
                    }
                    runs.push(run);
                }
                anyhow::Ok(runs)
            })?;
        if json {
            writeln!(out, "{}", serde_json::to_string_pretty(&runs)?)?;
        }
        let all_passed = runs.iter().all(|run| run.verdict == "passed");
        return Ok(if all_passed {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    let (engine, _lock) = open_state(data_dir)?;
    match command {
        ReplayCommand::List { suite, json } => {
            if suite.as_deref() == Some(SUITE_HOLDOUT) {
                anyhow::bail!("留出集在受保护目录里，用 sa replay holdout list 看。");
            }
            print_tasks(&mut out, &engine.list_replay_tasks(suite.as_deref())?, json)?;
            Ok(ExitCode::SUCCESS)
        }
        ReplayCommand::Save { task } => {
            // 已经移进留出集的不再存回搜索集。进化进程看不到留出集，这一步不查。
            if Role::from_env() == Role::Core {
                let holdout = protected(data_dir, &engine).holdout_tasks()?;
                if let Some(t) = holdout
                    .iter()
                    .find(|t| t.source_task.as_ref().is_some_and(|s| s.as_str() == task))
                {
                    writeln!(out, "{}（{}）", t.id, t.suite)?;
                    return Ok(ExitCode::SUCCESS);
                }
            }
            save(&engine, &task, &mut out)
        }
        ReplayCommand::Runs { replay, json } => {
            print_runs(&mut out, &engine.list_replay_runs(replay.as_deref())?, json)?;
            Ok(ExitCode::SUCCESS)
        }
        ReplayCommand::Compare { a, b, suite, json } => {
            let comparison = if suite.as_deref() == Some(SUITE_HOLDOUT) {
                protected(data_dir, &engine).compare_holdout(&a, &b)?
            } else {
                engine.compare_replay_versions(&a, &b, suite.as_deref())?
            };
            print_compare(&mut out, &comparison, json)?;
            Ok(ExitCode::SUCCESS)
        }
        ReplayCommand::Holdout { command } => holdout(data_dir, &engine, command, &mut out),
        ReplayCommand::Run { .. } => unreachable!("上面已经处理"),
    }
}

/// `sa serve` 开着时：list / save / runs / compare 走它的接口，输出和离线时一样。
async fn online(
    client: &LiveClient,
    command: ReplayCommand,
    out: &mut impl Write,
) -> Result<ExitCode> {
    match command {
        ReplayCommand::List { suite, json } => {
            if suite.as_deref() == Some(SUITE_HOLDOUT) {
                anyhow::bail!("留出集在受保护目录里，用 sa replay holdout list 看。");
            }
            let path = match &suite {
                Some(suite) => format!("/api/replay/tasks?suite={}", encode_segment(suite)),
                None => "/api/replay/tasks".to_string(),
            };
            let tasks: Vec<ReplayTask> = client.get(&path).await?;
            print_tasks(out, &tasks, json)?;
        }
        ReplayCommand::Save { task } => {
            let t: ReplayTask = client
                .post("/api/replay/save", &SaveReplayRequest { task })
                .await?;
            writeln!(out, "{}（{}）", t.id, t.suite)?;
        }
        ReplayCommand::Runs { replay, json } => {
            let path = match &replay {
                Some(replay) => format!("/api/replay/runs?replay={}", encode_segment(replay)),
                None => "/api/replay/runs".to_string(),
            };
            let runs: Vec<ReplayRun> = client.get(&path).await?;
            print_runs(out, &runs, json)?;
        }
        ReplayCommand::Compare { a, b, suite, json } => {
            let mut path = format!(
                "/api/replay/compare?a={}&b={}",
                encode_segment(&a),
                encode_segment(&b)
            );
            if let Some(suite) = &suite {
                path.push_str(&format!("&suite={}", encode_segment(suite)));
            }
            let comparison: ReplayComparison = client.get(&path).await?;
            print_compare(out, &comparison, json)?;
        }
        ReplayCommand::Run { .. } | ReplayCommand::Holdout { .. } => {
            unreachable!("只有 list / save / runs / compare 会走接口")
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn print_tasks(out: &mut impl Write, tasks: &[ReplayTask], json: bool) -> Result<()> {
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(tasks)?)?;
    } else if tasks.is_empty() {
        eprintln!("还没有回放任务。");
    } else {
        for t in tasks {
            let title = t.prompt.lines().next().unwrap_or("");
            let short: String = t.start_commit.chars().take(7).collect();
            writeln!(
                out,
                "{}\t{}\t{short}\t{title}\t{}",
                t.id,
                t.suite,
                t.checks.join("；")
            )?;
        }
    }
    Ok(())
}

fn print_runs(out: &mut impl Write, runs: &[ReplayRun], json: bool) -> Result<()> {
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(runs)?)?;
    } else if runs.is_empty() {
        eprintln!("还没有回放结果。");
    } else {
        for run in runs {
            print_run(out, run)?;
        }
    }
    Ok(())
}

fn print_compare(out: &mut impl Write, comparison: &ReplayComparison, json: bool) -> Result<()> {
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(comparison)?)?;
    } else {
        print_comparison(out, comparison)?;
    }
    Ok(())
}

fn save(engine: &Engine, task: &str, out: &mut impl Write) -> Result<ExitCode> {
    match engine.save_replay_task(&TaskId::from(task.to_string()))? {
        Ok(t) => {
            writeln!(out, "{}（{}）", t.id, t.suite)?;
            Ok(ExitCode::SUCCESS)
        }
        Err(reason) => {
            eprintln!("存不了：{reason}");
            Ok(ExitCode::FAILURE)
        }
    }
}

fn holdout(
    data_dir: &DataDir,
    engine: &Engine,
    command: HoldoutCommand,
    out: &mut impl Write,
) -> Result<ExitCode> {
    let protected = protected(data_dir, engine);
    match command {
        HoldoutCommand::List { json } => {
            let tasks = protected.holdout_tasks()?;
            if json {
                writeln!(out, "{}", serde_json::to_string_pretty(&tasks)?)?;
            } else if tasks.is_empty() {
                eprintln!("留出集里还没有考卷。");
            } else {
                for t in &tasks {
                    let title = t.prompt.lines().next().unwrap_or("");
                    writeln!(out, "{}\t{title}", t.id)?;
                }
            }
        }
        HoldoutCommand::Add { mut ids, random } => {
            if let Some(count) = random {
                // 先看一眼留出集，进化进程在这一步就被拒绝。
                protected.holdout_tasks()?;
                let mut history: Vec<String> = engine
                    .list_replay_tasks(Some(sa_engine::SUITE_HISTORY))?
                    .into_iter()
                    .map(|t| t.id)
                    .filter(|id| !ids.contains(id))
                    .collect();
                // 每道题只抽一次随机键：比较时现抽，排序会前后矛盾。
                history.sort_by_cached_key(|_| uuid::Uuid::new_v4());
                ids.extend(history.into_iter().take(count));
            }
            if ids.is_empty() {
                anyhow::bail!("给出回放任务 ID，或者用 --random 从历史集里抽。");
            }
            for id in &ids {
                let task = protected.add_holdout(id)?;
                writeln!(out, "{}\t移进了留出集", task.id)?;
            }
        }
        HoldoutCommand::Runs { json } => {
            let runs = protected.holdout_runs()?;
            if json {
                writeln!(out, "{}", serde_json::to_string_pretty(&runs)?)?;
            } else if runs.is_empty() {
                eprintln!("留出集上还没有回放结果。");
            } else {
                for run in &runs {
                    print_run(out, run)?;
                }
            }
        }
        HoldoutCommand::Check { accept } => {
            if accept {
                protected.accept()?;
                writeln!(out, "已按现在的内容重新记下受保护目录。")?;
            } else {
                let problems = protected.check()?;
                if !problems.is_empty() {
                    for problem in &problems {
                        writeln!(out, "{problem}")?;
                    }
                    return Ok(ExitCode::FAILURE);
                }
                writeln!(out, "受保护目录没被改过。")?;
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn print_run(out: &mut impl Write, run: &ReplayRun) -> Result<()> {
    let before = match run.passed_before {
        Some(true) => "改前已过",
        Some(false) => "改前不过",
        None => "改前没查成",
    };
    writeln!(
        out,
        "{}\t{}\t{}\t{before}\t{:.4}\t{:.1}s\t录制命中 {}/{}\t{}",
        run.id,
        run.replay_id,
        run.verdict,
        run.cost_micros as f64 / 1e6,
        run.duration_ms as f64 / 1e3,
        run.cassette_hits,
        run.cassette_hits + run.cassette_misses,
        run.note
    )?;
    Ok(())
}

fn print_comparison(out: &mut impl Write, c: &sa_engine::ReplayComparison) -> Result<()> {
    let short = |id: &str| id.chars().take(12).collect::<String>();
    writeln!(
        out,
        "A {} 对 B {}：配对 {} 道（两边都跑过但出错的 {} 道、只有一边跑过的 {} 道不算）",
        short(&c.version_a),
        short(&c.version_b),
        c.pairs,
        c.errored,
        c.unpaired
    )?;
    writeln!(out, "指标\tA\tB\t变化\tB 好/差/平\tp 值")?;
    let rows = [
        (
            "成功率",
            &c.success,
            format!("{:.1}%", c.success.a * 100.0),
            format!("{:.1}%", c.success.b * 100.0),
        ),
        (
            "花费（元/道）",
            &c.cost,
            format!("{:.4}", c.cost.a),
            format!("{:.4}", c.cost.b),
        ),
        (
            "用时（中位，秒）",
            &c.duration,
            format!("{:.1}", c.duration.a),
            format!("{:.1}", c.duration.b),
        ),
    ];
    for (name, m, a, b) in rows {
        let change = m
            .change
            .map(|x| format!("{:+.1}%", x * 100.0))
            .unwrap_or_else(|| "—".into());
        writeln!(
            out,
            "{name}\t{a}\t{b}\t{change}\t{}/{}/{}\t{:.4}",
            m.better, m.worse, m.ties, m.p_value
        )?;
    }
    writeln!(out, "p 值是单侧符号检验「B 比 A 好」，持平的不计。")?;
    Ok(())
}

pub(crate) struct Options {
    /// 重跑中要批准的命令是不是都批准。
    pub approve: bool,
    /// 一道题最多跑多久。
    pub limit: Duration,
    /// 用哪个配置版本里的主 Bot；`None` 时用现行配置。
    pub version: Option<String>,
    /// 为 true 时跳过旧录制，真实调用模型并覆写录制（LiveEval 模式）。
    pub live: bool,
}

/// 按编号或编号开头找配置版本。
fn find_version(engine: &Engine, prefix: &str) -> Result<String> {
    let prefix = prefix.trim();
    let ids: Vec<String> = engine.list_versions()?.into_iter().map(|v| v.id).collect();
    if ids.iter().any(|id| id == prefix) {
        return Ok(prefix.to_string());
    }
    let found: Vec<&String> = ids
        .iter()
        .filter(|id| !prefix.is_empty() && id.starts_with(prefix))
        .collect();
    match found.as_slice() {
        [one] => Ok((*one).clone()),
        [] => anyhow::bail!("没有配置版本 {prefix}"),
        _ => anyhow::bail!(
            "{prefix} 对得上好几个版本：{}",
            found
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join("、")
        ),
    }
}

/// 重跑一道考卷，结果写进数据库再返回。没跑起来也记一行 `error`。
pub(crate) async fn replay_one(
    data_dir: &DataDir,
    replay: &ReplayTask,
    options: &Options,
    open: &dyn Fn(&Path) -> Result<App>,
) -> Result<ReplayRun> {
    let id = sa_engine::new_replay_run_id();
    // git 在仓库里跑，数据目录是相对路径时要先换成绝对路径。
    let dir = data_dir.replay_runs().join(&id);
    let dir = std::path::absolute(&dir).unwrap_or(dir);
    let repo = PathBuf::from(&replay.repo);
    let started = Instant::now();
    let mut run = ReplayRun {
        id,
        replay_id: replay.id.clone(),
        task_id: None,
        // 指定了版本时一开始就记上：独立目录没开起来的那次也算在这个版本头上。
        version_id: options.version.clone(),
        verdict: "error".into(),
        passed_before: None,
        cost_micros: 0,
        duration_ms: 0,
        cassette_hits: 0,
        cassette_misses: 0,
        checks: Vec::new(),
        note: String::new(),
        created_at: sa_engine::now_ms(),
    };
    // 留出集的轨迹不留：和独立目录一起删。
    let transcript = if replay.suite == SUITE_HOLDOUT {
        dir.with_extension("jsonl")
    } else {
        data_dir
            .root()
            .join("traces")
            .join("replay")
            .join(format!("{}.jsonl", run.id))
    };
    let mut cleanup = Worktree {
        repo: repo.clone(),
        dir: dir.clone(),
        extra: Vec::new(),
    };
    if replay.suite == SUITE_HOLDOUT {
        cleanup.extra.push(transcript.clone());
    }
    let result = match add_worktree(&repo, &dir, &replay.start_commit).await {
        Ok(workspace) => {
            attempt(
                data_dir,
                replay,
                options,
                open,
                &workspace,
                &transcript,
                &mut run,
            )
            .await
        }
        Err(error) => Err(error),
    };
    drop(cleanup);
    run.duration_ms = started.elapsed().as_millis() as i64;
    let app = match result {
        Ok(app) => Some(app),
        Err(error) => {
            run.verdict = "error".into();
            run.note = format!("{error:#}");
            None
        }
    };
    run.note = sa_engine::redact_secrets(&run.note);
    let opened;
    let engine = match &app {
        Some(app) => &app.engine,
        None => {
            opened = open_state(data_dir)?;
            &opened.0
        }
    };
    // 留出集的成绩不进数据库，写进受保护目录。
    if replay.suite == SUITE_HOLDOUT {
        protected(data_dir, engine).record_holdout_run(&run)?;
    } else {
        engine.record_replay_run(&run)?;
    }
    Ok(run)
}

/// 在 `dir` 里先跑一遍验收命令，再让主 Bot 单独做一轮，最后逐条跑验收命令。成功时把开着的 [`App`] 交回去记结果。
async fn attempt(
    data_dir: &DataDir,
    replay: &ReplayTask,
    options: &Options,
    open: &dyn Fn(&Path) -> Result<App>,
    dir: &Path,
    transcript: &Path,
    run: &mut ReplayRun,
) -> Result<App> {
    // 先开 App：它会把模型和 GitHub 这些密钥从命令的环境变量里藏起来，改前那遍验收命令也拿不到。
    let app = open(dir)?;
    let before = run_checks(dir, &replay.checks).await?;
    run.passed_before = Some(before.iter().all(|check| check.passed));
    // 改前那遍验收命令可能写了文件（构建产物、标记文件），清回起始提交再让 Bot 开始。
    git(dir, &["reset", "--hard", "-q"]).await?;
    git(dir, &["clean", "-fdxq", "--", ":/"]).await?;
    let cassette_mode = if options.live {
        sa_llm::CassetteMode::LiveEval
    } else {
        sa_llm::CassetteMode::Replay
    };
    app.orchestrator
        .use_cassettes(sa_llm::Cassettes::new(data_dir.cassettes(), cassette_mode));
    app.orchestrator.use_learning(false);
    let room = crate::chat::pick_room(&app, None)?;
    // 指定版本时用那个版本里的主 Bot，不切换现行版本；那个版本里有好几个主 Bot 时优先用房间的主持。
    // 现在找不到主 Bot 也不妨碍按版本跑，那个版本里自己有主 Bot。
    let host = host_bot(&app.engine, room.host_bot_id.clone());
    let bot = match &options.version {
        Some(version) => app.engine.version_master(version, host.ok().as_ref())?,
        None => {
            run.version_id = app.engine.head_version()?;
            app.engine.get_bot(&host?)?
        }
    };
    let turn = sa_orchestrator::IsolatedTurn {
        workdir: dir.to_path_buf(),
        prompt: replay.prompt.clone(),
        bot,
        auto_approve: options.approve,
        timeout: options.limit,
        transcript: transcript.to_path_buf(),
        room_id: Some(room.id.clone()),
    };
    let outcome = app.orchestrator.run_isolated_turn(turn).await;
    app.orchestrator.shutdown().await;
    let outcome = outcome.map_err(anyhow::Error::msg)?;
    run.cost_micros = outcome.cost_micros;
    run.cassette_hits = outcome.cassette_hits;
    run.cassette_misses = outcome.cassette_misses;
    run.checks = run_checks(dir, &replay.checks).await?;
    let failed = run.checks.iter().filter(|check| !check.passed).count();
    if outcome.timed_out {
        run.verdict = "failed".into();
        run.note = format!(
            "到了 {} 分钟的时限还没做完，{failed}/{} 条验收命令没过",
            options.limit.as_secs() / 60,
            run.checks.len()
        );
    } else if failed == 0 {
        run.verdict = "passed".into();
        run.note = format!("{} 条验收命令全过", run.checks.len());
    } else {
        run.verdict = "failed".into();
        run.note = format!("{failed}/{} 条验收命令没过", run.checks.len());
    }
    // 模型没调成（比如今天的花费到上限了）时，这一轮不算数：记成 error，对比时不拿它当样本。
    if let sa_orchestrator::TurnEnd::Failed(reason) = &outcome.end {
        run.verdict = "error".into();
        run.note = format!("这一轮出错停下：{reason}；{}", run.note);
    }
    Ok(app)
}

/// 在 `dir` 里一条一条跑验收命令，每条单独记结果。
async fn run_checks(dir: &Path, checks: &[String]) -> Result<Vec<ReplayCheck>> {
    let ctx = ToolCtx::new(Fence::new(dir, &[])?);
    let mut out = Vec::new();
    for command in checks {
        let args = serde_json::json!({ "command": command, "timeout_secs": CHECK_TIMEOUT_SECS });
        let (passed, text) = match sa_tools::ShellTool.call(args, &ctx).await {
            Ok(text) => (true, text),
            Err(error) => (false, error.0),
        };
        let line = if passed {
            text.lines().rev().map(str::trim).find(|l| !l.is_empty())
        } else {
            text.lines().map(str::trim).find(|l| !l.is_empty())
        };
        // 结果跑完还留着，命令打印出来的密钥先隐去。
        let detail =
            sa_engine::redact_secrets(line.unwrap_or(if passed { "通过" } else { "失败" }));
        out.push(ReplayCheck {
            command: command.clone(),
            passed,
            detail: detail.chars().take(160).collect(),
        });
    }
    Ok(out)
}

/// 在 `dir` 开一个停在 `commit` 上的 git 工作树，返回工作目录：
/// 原来的工作目录是仓库里的子目录时，回放也在对应的子目录里做。
async fn add_worktree(repo: &Path, dir: &Path, commit: &str) -> Result<PathBuf> {
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let dir_arg = dir.to_string_lossy();
    git(repo, &["worktree", "add", "--detach", &dir_arg, commit])
        .await
        .with_context(|| format!("没能在 {} 的 {commit} 上开独立目录", repo.display()))?;
    let prefix = git(repo, &["rev-parse", "--show-prefix"]).await?;
    let workspace = dir.join(prefix.trim().trim_end_matches('/'));
    anyhow::ensure!(
        workspace.is_dir(),
        "起始提交里没有工作目录 {}",
        prefix.trim()
    );
    Ok(workspace)
}

/// 房间的主持；房间没设主持时用主 Bot。
fn host_bot(engine: &Engine, host: Option<BotId>) -> Result<BotId> {
    if let Some(host) = host {
        return Ok(host);
    }
    engine
        .list_bots()?
        .into_iter()
        .find(|bot| bot.is_master && bot.enabled)
        .map(|bot| bot.id)
        .context("没有主 Bot，回放不知道让谁来做")
}

/// 回放用的独立目录。不管成功、出错还是超时，离开作用域就删掉；仓库已经没了时直接删文件夹。
struct Worktree {
    repo: PathBuf,
    dir: PathBuf,
    /// 跟着一起删的文件。
    extra: Vec<PathBuf>,
}

impl Drop for Worktree {
    fn drop(&mut self) {
        for file in &self.extra {
            let _ = std::fs::remove_file(file);
        }
        if !self.dir.exists() {
            return;
        }
        let git = |args: &[&std::ffi::OsStr]| {
            let mut command = std::process::Command::new("git");
            for name in GIT_ENV {
                command.env_remove(name);
            }
            command
                .arg("-C")
                .arg(&self.repo)
                .args(args)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|status| status.success())
        };
        if !git(&[
            "worktree".as_ref(),
            "remove".as_ref(),
            "--force".as_ref(),
            self.dir.as_os_str(),
        ]) {
            let _ = std::fs::remove_dir_all(&self.dir);
            git(&["worktree".as_ref(), "prune".as_ref()]);
        }
    }
}

/// 这些变量会让 git 不管 `-C`，改去动它们指着的仓库（比如在 git 钩子里跑 sa 时）。
/// 回放要 reset、clean 独立目录，必须去掉，不然会清掉原仓库里没提交的改动。
const GIT_ENV: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_NAMESPACE",
];

async fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let mut command = tokio::process::Command::new("git");
    for name in GIT_ENV {
        command.env_remove(name);
    }
    let output = command
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .await
        .context("找不到 git")?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        anyhow::bail!("{}", String::from_utf8_lossy(&output.stderr).trim())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_llm::{MockProvider, MockReply};
    use sa_orchestrator::{ResolvedModel, SingleModel};
    use std::sync::Arc;

    fn git_in(dir: &Path, args: &[&str]) -> String {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn opener(
        data_dir: &DataDir,
        provider: Arc<MockProvider>,
    ) -> impl Fn(&Path) -> Result<App> + '_ {
        move |dir: &Path| {
            let args = RunArgs {
                workdir: Some(dir.to_path_buf()),
                mock: false,
            };
            let provider = provider.clone();
            let models =
                move |_: &crate::config::Config| -> Result<Arc<dyn sa_orchestrator::ModelRouter>> {
                    Ok(Arc::new(SingleModel(ResolvedModel {
                        provider,
                        model: "mock".into(),
                        thinking: None,
                        context_window: None,
                    })))
                };
            App::open_tuned(data_dir, &args, models, |_| {})
        }
    }

    fn write(path: &str, content: &str) -> MockReply {
        let input = serde_json::json!({ "path": path, "content": content }).to_string();
        MockReply::tool_calls("我来改。", &[("w1", "write", &input)])
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_replay_runs_in_its_own_worktree_and_a_second_run_replays_the_recording_for_free() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("ws");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "一\n").unwrap();
        git_in(&repo, &["init", "-q", "-b", "main"]);
        git_in(&repo, &["add", "-A"]);
        git_in(&repo, &["commit", "-q", "-m", "init"]);
        let start_commit = git_in(&repo, &["rev-parse", "HEAD"]);
        // 起始提交之后原仓库又往前走了：回放还是要从记下的那个提交开始。
        std::fs::write(repo.join("b.txt"), "已经有了\n").unwrap();
        git_in(&repo, &["add", "-A"]);
        git_in(&repo, &["commit", "-q", "-m", "later"]);

        let data_dir = DataDir::resolve(Some(tmp.path().join("data"))).unwrap();
        let replay = ReplayTask {
            id: "rt_test".into(),
            suite: sa_engine::SUITE_BASELINE.into(),
            repo: repo.to_string_lossy().into_owned(),
            start_commit: start_commit.clone(),
            prompt: "加 b.txt\n\n写一行字\n\n验收：`test -f b.txt` 通过".into(),
            checks: vec!["test -f b.txt".into(), "grep -q 新文件 b.txt".into()],
            source_task: None,
            created_at: sa_engine::now_ms(),
        };
        open_state(&data_dir)
            .unwrap()
            .0
            .import_replay_task(&replay)
            .unwrap();
        let options = Options {
            approve: true,
            limit: Duration::from_secs(60),
            version: None,
            live: false,
        };

        let first = Arc::new(MockProvider::scripted([
            write("b.txt", "新文件\n"),
            MockReply::text("加了 b.txt。"),
        ]));
        let run1 = replay_one(
            &data_dir,
            &replay,
            &options,
            &opener(&data_dir, first.clone()),
        )
        .await
        .unwrap();
        assert_eq!(run1.verdict, "passed", "{run1:?}");
        assert_eq!(run1.passed_before, Some(false), "起始提交上还没有 b.txt");
        assert_eq!(run1.checks.len(), 2);
        assert!(run1.checks.iter().all(|c| c.passed), "{:?}", run1.checks);
        assert!(
            run1.cassette_misses > 0 && run1.cassette_hits == 0,
            "{run1:?}"
        );
        assert!(run1.cost_micros >= 0 && run1.duration_ms > 0);

        // 第二次一句模型响应都没准备：全靠录制。
        let second = Arc::new(MockProvider::scripted([]));
        let run2 = replay_one(
            &data_dir,
            &replay,
            &options,
            &opener(&data_dir, second.clone()),
        )
        .await
        .unwrap();
        assert_eq!(second.requests().len(), 0, "第二次不该调用模型");
        assert_eq!(run2.verdict, run1.verdict, "{run2:?}");
        assert_eq!(run2.passed_before, run1.passed_before);
        assert_eq!(run2.checks, run1.checks);
        assert_eq!(run2.cassette_misses, 0, "{run2:?}");
        assert_eq!(run2.cassette_hits, run1.cassette_misses);
        assert_eq!(run2.cost_micros, 0);

        // 独立目录跑完就删，原仓库没动，结果和轨迹留着。
        let left: Vec<_> = std::fs::read_dir(data_dir.replay_runs()).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
        assert_eq!(
            std::fs::read_to_string(repo.join("b.txt")).unwrap(),
            "已经有了\n"
        );
        assert_eq!(git_in(&repo, &["status", "--porcelain"]), "");
        assert!(!git_in(&repo, &["worktree", "list"]).contains("replay"));
        let (engine, _lock) = open_state(&data_dir).unwrap();
        let runs = engine.list_replay_runs(Some("rt_test")).unwrap();
        assert_eq!(runs, [run1.clone(), run2]);
        assert_eq!(run1.task_id, None, "回放不开任务");
        let trace = data_dir
            .root()
            .join("traces")
            .join("replay")
            .join(format!("{}.jsonl", run1.id));
        assert!(std::fs::read_to_string(trace).unwrap().contains("新文件"));
        assert!(
            engine.list_experiences(None, 100).unwrap().is_empty(),
            "回放不该提炼经验"
        );
    }

    #[test]
    fn a_comparison_prints_each_metric_with_its_p_value() {
        let run = |replay: &str, version: &str, verdict: &str, cost: i64| ReplayRun {
            id: format!("rr_{replay}_{version}"),
            replay_id: replay.into(),
            task_id: None,
            version_id: Some(version.into()),
            verdict: verdict.into(),
            passed_before: Some(false),
            cost_micros: cost,
            duration_ms: 2000,
            cassette_hits: 0,
            cassette_misses: 0,
            checks: Vec::new(),
            note: String::new(),
            created_at: 1,
        };
        let runs = vec![
            run("rt_1", "va", "failed", 200_000),
            run("rt_1", "vb", "passed", 100_000),
            run("rt_2", "va", "passed", 200_000),
            run("rt_2", "vb", "passed", 100_000),
        ];
        let comparison = sa_engine::compare_runs(&runs, "va", "vb");
        let mut out = Vec::new();
        print_comparison(&mut out, &comparison).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("配对 2 道"), "{text}");
        assert!(
            text.contains("成功率\t50.0%\t100.0%\t+100.0%\t1/0/1\t0.5000"),
            "{text}"
        );
        assert!(
            text.contains("花费（元/道）\t0.2000\t0.1000\t-50.0%\t2/0/0\t0.2500"),
            "{text}"
        );
        assert!(
            text.contains("用时（中位，秒）\t2.0\t2.0\t+0.0%\t0/0/2\t1.0000"),
            "{text}"
        );
    }

    #[tokio::test]
    async fn a_replay_of_a_subdirectory_workspace_works_in_the_same_subdirectory() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("ws");
        std::fs::create_dir_all(repo.join("app")).unwrap();
        std::fs::write(repo.join("app").join("a.txt"), "一\n").unwrap();
        git_in(&repo, &["init", "-q", "-b", "main"]);
        git_in(&repo, &["add", "-A"]);
        git_in(&repo, &["commit", "-q", "-m", "init"]);
        let commit = git_in(&repo, &["rev-parse", "HEAD"]);
        let dir = tmp.path().join("replay").join("rr_x");
        let workspace = add_worktree(&repo.join("app"), &dir, &commit)
            .await
            .unwrap();
        assert_eq!(workspace, dir.join("app"));
        assert!(workspace.join("a.txt").is_file());
        drop(Worktree {
            repo: repo.join("app"),
            dir: dir.clone(),
            extra: Vec::new(),
        });
        assert!(!dir.exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_replay_whose_start_commit_is_gone_is_recorded_as_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("ws");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "-q", "-b", "main"]);
        let data_dir = DataDir::resolve(Some(tmp.path().join("data"))).unwrap();
        let replay = ReplayTask {
            id: "rt_gone".into(),
            suite: sa_engine::SUITE_BASELINE.into(),
            repo: repo.to_string_lossy().into_owned(),
            start_commit: "0123456789abcdef0123456789abcdef01234567".into(),
            prompt: "随便".into(),
            checks: vec!["true".into()],
            source_task: None,
            created_at: sa_engine::now_ms(),
        };
        open_state(&data_dir)
            .unwrap()
            .0
            .import_replay_task(&replay)
            .unwrap();
        let options = Options {
            approve: false,
            limit: Duration::from_secs(5),
            version: None,
            live: false,
        };
        let provider = Arc::new(MockProvider::scripted([]));
        let run = replay_one(&data_dir, &replay, &options, &opener(&data_dir, provider))
            .await
            .unwrap();
        assert_eq!(run.verdict, "error");
        assert!(
            run.task_id.is_none() && run.passed_before.is_none(),
            "{run:?}"
        );
        // 只读结果，不抢数据目录锁。
        let engine = Engine::new(sa_store::Store::open(&data_dir.database()).unwrap()).unwrap();
        assert_eq!(engine.list_replay_runs(None).unwrap(), [run]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_holdout_replay_is_scored_in_the_protected_dir_not_the_database() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("ws");
        std::fs::create_dir_all(&repo).unwrap();
        git_in(&repo, &["init", "-q", "-b", "main"]);
        let data_dir = DataDir::resolve(Some(tmp.path().join("data"))).unwrap();
        let (engine, lock) = open_state(&data_dir).unwrap();
        engine
            .import_replay_task(&ReplayTask {
                id: "rt_hold".into(),
                suite: sa_engine::SUITE_HISTORY.into(),
                repo: repo.to_string_lossy().into_owned(),
                start_commit: "0123456789abcdef0123456789abcdef01234567".into(),
                prompt: "随便".into(),
                checks: vec!["true".into()],
                source_task: None,
                created_at: sa_engine::now_ms(),
            })
            .unwrap();
        let replay = protected(&data_dir, &engine)
            .add_holdout("rt_hold")
            .unwrap();
        drop((engine, lock));
        let options = Options {
            approve: false,
            limit: Duration::from_secs(5),
            version: None,
            live: false,
        };
        let provider = Arc::new(MockProvider::scripted([]));
        let run = replay_one(&data_dir, &replay, &options, &opener(&data_dir, provider))
            .await
            .unwrap();
        // 只读结果，不抢数据目录锁。
        let store = sa_store::Store::open(&data_dir.database()).unwrap();
        let engine = Engine::new(store).unwrap();
        assert!(engine.list_replay_runs(None).unwrap().is_empty());
        assert!(engine.list_replay_tasks(None).unwrap().is_empty());
        assert_eq!(protected(&data_dir, &engine).holdout_runs().unwrap(), [run]);
    }

    /// 一个只有一次提交的临时仓库，返回仓库目录、数据目录和存好的考卷。
    fn fixture(tmp: &Path, checks: &[&str]) -> (PathBuf, DataDir, ReplayTask) {
        let repo = tmp.join("ws");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "一\n").unwrap();
        git_in(&repo, &["init", "-q", "-b", "main"]);
        git_in(&repo, &["add", "-A"]);
        git_in(&repo, &["commit", "-q", "-m", "init"]);
        let data_dir = DataDir::resolve(Some(tmp.join("data"))).unwrap();
        let replay = ReplayTask {
            id: "rt_fx".into(),
            suite: sa_engine::SUITE_BASELINE.into(),
            repo: repo.to_string_lossy().into_owned(),
            start_commit: git_in(&repo, &["rev-parse", "HEAD"]),
            prompt: "看一眼 a.txt".into(),
            checks: checks.iter().map(|c| c.to_string()).collect(),
            source_task: None,
            created_at: sa_engine::now_ms(),
        };
        open_state(&data_dir)
            .unwrap()
            .0
            .import_replay_task(&replay)
            .unwrap();
        (repo, data_dir, replay)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn files_left_by_the_baseline_checks_are_cleaned_before_the_bot_starts() {
        let tmp = tempfile::tempdir().unwrap();
        let (_repo, data_dir, replay) = fixture(tmp.path(), &["test ! -f marker", "touch marker"]);
        let provider = Arc::new(MockProvider::scripted([MockReply::text("看过了。")]));
        let options = Options {
            approve: false,
            limit: Duration::from_secs(60),
            version: None,
            live: false,
        };
        let run = replay_one(&data_dir, &replay, &options, &opener(&data_dir, provider))
            .await
            .unwrap();
        assert_eq!(run.passed_before, Some(true));
        assert_eq!(run.verdict, "passed", "{run:?}");
    }

    #[test]
    fn sa_replay_run_with_the_mock_model_records_a_run_and_leaves_no_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let (repo, data_dir, replay) = fixture(tmp.path(), &["test -f a.txt"]);
        let code = dispatch(
            &data_dir,
            ReplayCommand::Run {
                ids: vec![replay.id.clone()],
                suite: None,
                yes: false,
                minutes: 1,
                mock: true,
                live: false,
                version: None,
                json: true,
            },
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let (engine, _lock) = open_state(&data_dir).unwrap();
        let runs = engine.list_replay_runs(Some(&replay.id)).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].verdict, "passed", "{:?}", runs[0]);
        assert_eq!(runs[0].task_id, None);
        let left: Vec<_> = std::fs::read_dir(data_dir.replay_runs()).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
        assert!(!git_in(&repo, &["worktree", "list"]).contains("replay"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_replay_that_runs_past_its_time_limit_is_stopped_failed_and_cleaned_up() {
        let tmp = tempfile::tempdir().unwrap();
        let (repo, data_dir, replay) = fixture(tmp.path(), &["test -f b.txt"]);
        let input = serde_json::json!({ "command": "sleep 30" }).to_string();
        let provider = Arc::new(MockProvider::scripted([
            MockReply::tool_calls("等一会。", &[("s1", "shell", &input)]),
            MockReply::text("等完了。"),
        ]));
        let options = Options {
            approve: true,
            limit: Duration::from_millis(500),
            version: None,
            live: false,
        };
        let started = Instant::now();
        let run = replay_one(&data_dir, &replay, &options, &opener(&data_dir, provider))
            .await
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(20), "到时限要停下");
        assert_eq!(run.verdict, "failed", "{run:?}");
        assert!(run.note.contains("时限"), "{run:?}");
        let left: Vec<_> = std::fs::read_dir(data_dir.replay_runs()).unwrap().collect();
        assert!(left.is_empty(), "{left:?}");
        assert!(!git_in(&repo, &["worktree", "list"]).contains("replay"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_replay_with_a_version_uses_that_versions_persona_without_activating_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (_repo, data_dir, replay) = fixture(tmp.path(), &["test -f a.txt"]);
        let (old, head, master) = {
            let (engine, _lock) = open_state(&data_dir).unwrap();
            let master = host_bot(&engine, None).unwrap();
            let patch = |persona: &str| sa_engine::BotPatch {
                persona: Some(persona.into()),
                ..Default::default()
            };
            engine.update_bot(&master, patch("旧版本的人设甲")).unwrap();
            engine.record_version("you", "旧").unwrap();
            let old = engine.head_version().unwrap().unwrap();
            engine.update_bot(&master, patch("现行的人设乙")).unwrap();
            engine.record_version("you", "新").unwrap();
            let head = engine.head_version().unwrap().unwrap();
            assert_ne!(old, head);
            (old, head, master)
        };
        let provider = Arc::new(MockProvider::scripted([MockReply::text("看过了。")]));
        let options = Options {
            approve: false,
            limit: Duration::from_secs(60),
            version: Some(find_version(&open_state(&data_dir).unwrap().0, &old).unwrap()),
            live: false,
        };
        let run = replay_one(
            &data_dir,
            &replay,
            &options,
            &opener(&data_dir, provider.clone()),
        )
        .await
        .unwrap();
        assert_eq!(run.verdict, "passed", "{run:?}");
        assert_eq!(run.version_id.as_deref(), Some(old.as_str()));
        let system = &provider.requests()[0].messages[0].content;
        assert!(system.contains("旧版本的人设甲"), "{system}");
        assert!(!system.contains("现行的人设乙"), "{system}");
        let (engine, _lock) = open_state(&data_dir).unwrap();
        assert_eq!(engine.head_version().unwrap(), Some(head), "不切换现行版本");
        assert_eq!(engine.get_bot(&master).unwrap().persona, "现行的人设乙");
    }
}
