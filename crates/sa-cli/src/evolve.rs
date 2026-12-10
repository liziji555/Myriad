//! `sa evolve`：进化候选。直接读数据目录，不能和 `sa serve` 同时运行。

use crate::app::{init_logging, open_state};
use crate::paths::DataDir;
use anyhow::{bail, Result};
use chrono::{Local, TimeZone};
use clap::Subcommand;
use sa_engine::{Candidate, NewCandidate};
use std::io::Write;
use std::process::ExitCode;

#[derive(Subcommand)]
pub enum EvolveCommand {
    /// 列出全部候选，新的在前
    Candidates {
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
    /// 看一个候选：改法、变更说明，和父版本比改了什么
    Show { id: String },
    /// 在父版本上只改一处，提交成候选（现在的配置不动）
    Submit {
        /// 改法，例如 文本梯度、路由调整
        #[arg(long)]
        method: String,
        /// prompts、team 或 strategies
        #[arg(long, value_name = "项")]
        item: String,
        /// 条目：Bot ID 或规则 ID
        #[arg(long)]
        entry: String,
        /// 改成的完整内容（JSON 对象）
        #[arg(long, conflicts_with = "remove", required_unless_present = "remove")]
        value: Option<String>,
        /// 去掉这个条目
        #[arg(long)]
        remove: bool,
        /// 变更说明：改了什么、为什么
        #[arg(long)]
        note: String,
        /// 父版本；不填用当前正式版本
        #[arg(long)]
        parent: Option<String>,
    },
    /// 淘汰一个候选，理由留作以后的经验
    Reject {
        id: String,
        #[arg(long, default_value = "")]
        reason: String,
    },
}

pub fn run(data_dir: &DataDir, command: EvolveCommand) -> Result<ExitCode> {
    init_logging(tracing::Level::WARN);
    let (engine, _lock) = open_state(data_dir)?;
    let mut out = std::io::stdout();
    match command {
        EvolveCommand::Candidates { json } => {
            let all = engine.list_candidates()?;
            if json {
                writeln!(out, "{}", serde_json::to_string_pretty(&all)?)?;
            } else if all.is_empty() {
                writeln!(out, "还没有候选。")?;
            } else {
                for c in &all {
                    writeln!(out, "{}", line(c))?;
                }
            }
        }
        EvolveCommand::Show { id } => {
            let c = engine.get_candidate(&id)?;
            writeln!(out, "{}", line(&c))?;
            writeln!(out, "说明  {}", c.note)?;
            if !c.reason.is_empty() {
                writeln!(out, "理由  {}", c.reason)?;
            }
            let diff = engine.diff_versions(&c.parent_version, &c.version_id)?;
            for item in diff.items {
                for entry in item.entries {
                    writeln!(out, "[{}] {}（{}）", item.item, entry.label, entry.key)?;
                    let show = |v: &Option<serde_json::Value>| {
                        v.as_ref().map_or("（无）".to_string(), |v| v.to_string())
                    };
                    writeln!(out, "  - {}", show(&entry.before))?;
                    writeln!(out, "  + {}", show(&entry.after))?;
                }
            }
        }
        EvolveCommand::Submit {
            method,
            item,
            entry,
            value,
            remove,
            note,
            parent,
        } => {
            let value = match (value, remove) {
                (_, true) => None,
                (Some(text), false) => Some(
                    serde_json::from_str(&text)
                        .map_err(|e| anyhow::anyhow!("--value 不是合法的 JSON：{e}"))?,
                ),
                (None, false) => bail!("要给 --value 或 --remove"),
            };
            let c = engine.submit_candidate(&NewCandidate {
                parent,
                method,
                item,
                entry,
                value,
                note,
                by: "you".into(),
            })?;
            writeln!(
                out,
                "已提交候选 {}（候选版本 {}，父版本 {}）。现在的配置没有变。",
                c.id, c.version_id, c.parent_version
            )?;
        }
        EvolveCommand::Reject { id, reason } => {
            let c = engine.reject_candidate(&id, &reason)?;
            writeln!(out, "已淘汰候选 {}（{}）。", c.id, c.version_id)?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn line(c: &Candidate) -> String {
    format!(
        "{:<5} {:<4} {} → {}  {}  {} 改 {} 的 {}  by {}",
        c.id,
        c.state,
        c.parent_version,
        c.version_id,
        when(c.created_at),
        c.method,
        c.item,
        c.entry,
        c.created_by
    )
}

fn when(at: i64) -> String {
    match Local.timestamp_millis_opt(at).single() {
        Some(time) => time.format("%Y-%m-%d %H:%M").to_string(),
        None => at.to_string(),
    }
}
