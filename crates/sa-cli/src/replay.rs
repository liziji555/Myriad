//! `sa replay`：回放任务。直接读数据目录，不能和 `sa serve` 同时运行。

use crate::app::{init_logging, open_state};
use crate::paths::DataDir;
use anyhow::Result;
use clap::Subcommand;
use sa_protocol::TaskId;
use std::io::Write;
use std::process::ExitCode;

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
}

pub fn run(data_dir: &DataDir, command: ReplayCommand) -> Result<ExitCode> {
    init_logging(tracing::Level::WARN);
    let (engine, _lock) = open_state(data_dir)?;
    let mut out = std::io::stdout();
    match command {
        ReplayCommand::List { suite, json } => {
            let tasks = engine.list_replay_tasks(suite.as_deref())?;
            if json {
                writeln!(out, "{}", serde_json::to_string_pretty(&tasks)?)?;
            } else if tasks.is_empty() {
                eprintln!("还没有回放任务。");
            } else {
                for t in &tasks {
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
            Ok(ExitCode::SUCCESS)
        }
        ReplayCommand::Save { task } => match engine.save_replay_task(&TaskId::from(task))? {
            Ok(t) => {
                writeln!(out, "{}（{}）", t.id, t.suite)?;
                Ok(ExitCode::SUCCESS)
            }
            Err(reason) => {
                eprintln!("存不了：{reason}");
                Ok(ExitCode::FAILURE)
            }
        },
    }
}
