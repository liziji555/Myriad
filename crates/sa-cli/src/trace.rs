//! `sa trace`：在终端里看节点轨迹。和 `sa audit` 一样直接读数据目录，不能和 `sa serve` 同时运行。

use crate::app::{init_logging, open_state};
use crate::paths::DataDir;
use anyhow::{bail, Context, Result};
use clap::Subcommand;
use sa_engine::{Engine, TraceQuery};
use sa_protocol::{FailureCode, Harness, NodeId, RoomId, TaskId};
use std::io::Write;
use std::process::ExitCode;

#[derive(Subcommand)]
pub enum TraceCommand {
    /// 看一个节点的完整轨迹（一行一条 JSON）
    Show {
        /// 节点 ID
        node: String,
        /// 只看这一类记录，例如 tool_call、approval、verdict
        #[arg(long = "type", value_name = "类型")]
        kind: Option<String>,
    },
    /// 跨节点和对话轮次查轨迹：不写 --text 时每份轨迹只列出头和结论
    Grep {
        /// 要找的文字
        text: Option<String>,
        /// 只看带这个失败签名的节点，例如 F-TEST
        #[arg(long, value_name = "签名")]
        code: Option<String>,
        /// 只看最近这段时间的，例如 30m、12h、7d
        #[arg(long, value_name = "时长")]
        since: Option<String>,
        /// 只看这个任务的（完整任务 ID）
        #[arg(long, value_name = "任务")]
        task: Option<String>,
        /// 只看这个房间的（完整房间 ID）
        #[arg(long, value_name = "房间")]
        room: Option<String>,
        /// 只看这个 harness 跑的，例如 builtin、claude_code、codex
        #[arg(long, value_name = "harness")]
        harness: Option<String>,
        /// 最多几条
        #[arg(long, default_value_t = 200, value_name = "条数")]
        limit: u32,
    },
}

pub fn run(data_dir: &DataDir, command: TraceCommand) -> Result<ExitCode> {
    init_logging(tracing::Level::WARN);
    let (engine, _lock) = open_state(data_dir)?;
    let traces = data_dir.root().join("traces");
    engine.use_traces(std::path::absolute(&traces).unwrap_or(traces));
    let records = match command {
        TraceCommand::Show { node, kind } => engine
            .node_trace(&NodeId::from(node))?
            .into_iter()
            .filter(|r| kind.as_deref().is_none_or(|k| r["type"] == k))
            .collect(),
        TraceCommand::Grep {
            text,
            code,
            since,
            task,
            room,
            harness,
            limit,
        } => grep(
            &engine,
            Filter {
                text,
                code,
                since,
                task,
                room,
                harness,
            },
            limit,
        )?,
    };
    let mut out = std::io::stdout();
    for record in &records {
        writeln!(out, "{}", serde_json::to_string(record)?)?;
    }
    if records.is_empty() {
        eprintln!("没有符合条件的轨迹记录。");
    }
    Ok(ExitCode::SUCCESS)
}

struct Filter {
    text: Option<String>,
    code: Option<String>,
    since: Option<String>,
    task: Option<String>,
    room: Option<String>,
    harness: Option<String>,
}

fn grep(engine: &Engine, filter: Filter, limit: u32) -> Result<Vec<serde_json::Value>> {
    let Filter {
        text,
        code,
        since,
        task,
        room,
        harness,
    } = filter;
    if let Some(raw) = harness.as_deref() {
        if Harness::parse(raw).is_none() {
            bail!("没有这种 harness：{raw}（可以写 builtin、claude_code、codex、open_code、gemini、kimi、acp、command）");
        }
    }
    let code = match code.as_deref() {
        Some(raw) => match FailureCode::parse(raw) {
            Some(code) => Some(code),
            None => bail!("没有这种失败签名：{raw}"),
        },
        None => None,
    };
    let since_ms = match since.as_deref() {
        Some(raw) => Some(sa_engine::now_ms() - parse_span(raw)?),
        None => None,
    };
    Ok(engine.search_traces(&TraceQuery {
        node: None,
        task: task.map(TaskId::from),
        code,
        since_ms,
        text,
        limit: Some(limit),
        room: room.map(RoomId::from),
        harness,
        chats: true,
    })?)
}

/// `30m`、`12h`、`7d` → 毫秒。
fn parse_span(raw: &str) -> Result<i64> {
    let raw = raw.trim();
    let cut = raw.char_indices().last().map_or(0, |(i, _)| i);
    let (num, unit) = raw.split_at(cut);
    let count: i64 = num
        .parse()
        .with_context(|| format!("看不懂时长「{raw}」，请写成 30m、12h 或 7d"))?;
    let unit_ms = match unit {
        "m" => 60_000,
        "h" => 3_600_000,
        "d" => 86_400_000,
        _ => bail!("看不懂时长「{raw}」，请写成 30m、12h 或 7d"),
    };
    Ok(count.saturating_mul(unit_ms))
}

#[cfg(test)]
mod tests {
    use super::parse_span;

    #[test]
    fn spans() {
        assert_eq!(parse_span("30m").unwrap(), 1_800_000);
        assert_eq!(parse_span("7d").unwrap(), 604_800_000);
        assert!(parse_span("7w").is_err());
        assert!(parse_span("d").is_err());
        assert!(parse_span("7天").is_err());
        assert!(parse_span("").is_err());
    }
}
