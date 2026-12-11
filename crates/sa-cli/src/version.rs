//! `sa version`：看、比较、切换配置版本。直接读数据目录，不能和 `sa serve` 同时运行。

use crate::app::{init_logging, open_state};
use crate::paths::DataDir;
use anyhow::Result;
use chrono::{Local, TimeZone};
use clap::Subcommand;
use sa_protocol::{VersionDiff, VersionEntryChange};
use serde_json::Value;
use std::io::Write;
use std::process::ExitCode;

#[derive(Subcommand)]
pub enum VersionCommand {
    /// 列出全部版本，新的在前；当前版本前面有 *
    List,
    /// 看一个版本：来源、各项哈希；加 --item 看那一项的全部条目
    Show {
        /// 版本号，例如 v3
        id: String,
        /// 十项之一，例如 prompts、team、strategies
        #[arg(long, value_name = "项")]
        item: Option<String>,
    },
    /// 比较两个版本：从 a 到 b 改了什么
    Diff {
        a: String,
        b: String,
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
    /// 切到这个版本（回滚也用它）；下一个节点起用这个版本的配置
    Activate { id: String },
}

pub fn run(data_dir: &DataDir, command: VersionCommand) -> Result<ExitCode> {
    init_logging(tracing::Level::WARN);
    let (engine, _lock) = open_state(data_dir)?;
    let mut out = std::io::stdout();
    match command {
        VersionCommand::List => {
            for v in engine.list_versions()? {
                let mark = if v.active { "*" } else { " " };
                let state = if v.state == sa_engine::VERSION_STATE_ACTIVE {
                    String::new()
                } else {
                    format!("[{}] ", v.state)
                };
                writeln!(
                    out,
                    "{mark} {:<5} {}  {:<8} {state}{}",
                    v.id,
                    when(v.created_at),
                    v.created_by,
                    v.change
                )?;
            }
        }
        VersionCommand::Show { id, item } => match item {
            Some(item) => {
                for (key, value) in engine.version_item(&id, &item)? {
                    writeln!(out, "{key}\t{value}")?;
                }
            }
            None => {
                let v = engine.get_version(&id)?;
                writeln!(out, "{}{}", v.id, if v.active { "（当前）" } else { "" })?;
                writeln!(out, "hash       {}", v.hash)?;
                writeln!(out, "parents    {}", v.parents.join(", "))?;
                writeln!(out, "core       {}", v.core)?;
                writeln!(out, "state      {}", v.state)?;
                writeln!(out, "created_by {}", v.created_by)?;
                writeln!(out, "created_at {}", when(v.created_at))?;
                writeln!(out, "change     {}", v.change)?;
                for (item, hash) in &v.items {
                    writeln!(out, "  {item:<10} {hash}")?;
                }
            }
        },
        VersionCommand::Diff { a, b, json } => {
            let diff = engine.diff_versions(&a, &b)?;
            if json {
                writeln!(out, "{}", serde_json::to_string_pretty(&diff)?)?;
            } else {
                write!(out, "{}", render_diff(&diff))?;
            }
        }
        VersionCommand::Activate { id } => {
            // 和服务一样：版本里的插件先过协议自检、装好，才切数据库里的配置。
            let engine = std::sync::Arc::new(engine);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let v = runtime.block_on(async {
                let plugins = sa_plugin::PluginHost::new(
                    data_dir.plugins(),
                    sa_plugin::HostConfig::default(),
                );
                let switched = sa_orchestrator::evolved::activate_version(
                    &engine,
                    &plugins,
                    data_dir.root(),
                    &id,
                )
                .await;
                plugins.shutdown_all().await;
                switched
            })?;
            writeln!(
                out,
                "已切换到 {}（{}）。正在跑的节点用完旧配置，下一个节点起用这个版本。",
                v.id, v.change
            )?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// 每项一段；改了的条目逐个字段列出前后的值。
fn render_diff(diff: &VersionDiff) -> String {
    let mut text = format!("{} → {}\n", diff.from, diff.to);
    if diff.items.is_empty() {
        text.push_str("两个版本的配置一样。\n");
        return text;
    }
    for item in &diff.items {
        text.push_str(&format!("[{}]\n", item.item));
        for entry in &item.entries {
            let (sign, word) = match entry.change {
                VersionEntryChange::Added => ("+", "新增"),
                VersionEntryChange::Removed => ("-", "去掉"),
                VersionEntryChange::Changed => ("~", "改了"),
            };
            text.push_str(&format!(
                "  {sign} {}（{}）{word}\n",
                entry.label, entry.key
            ));
            if entry.change != VersionEntryChange::Changed {
                continue;
            }
            let (Some(Value::Object(old)), Some(Value::Object(new))) =
                (&entry.before, &entry.after)
            else {
                continue;
            };
            let mut fields: Vec<&String> = old.keys().chain(new.keys()).collect();
            fields.sort();
            fields.dedup();
            for field in fields {
                let (x, y) = (old.get(field), new.get(field));
                if x != y {
                    let show = |v: Option<&Value>| v.map_or("（无）".to_string(), Value::to_string);
                    text.push_str(&format!("      {field}: {} → {}\n", show(x), show(y)));
                }
            }
        }
    }
    text
}

fn when(at: i64) -> String {
    match Local.timestamp_millis_opt(at).single() {
        Some(time) => time.format("%Y-%m-%d %H:%M").to_string(),
        None => at.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::render_diff;
    use sa_protocol::{VersionDiff, VersionEntryChange, VersionEntryDiff, VersionItemDiff};
    use serde_json::json;

    #[test]
    fn diff_lists_changed_fields() {
        let diff = VersionDiff {
            from: "v1".into(),
            to: "v2".into(),
            items: vec![VersionItemDiff {
                item: "prompts".into(),
                entries: vec![VersionEntryDiff {
                    key: "b_1".into(),
                    label: "主控".into(),
                    change: VersionEntryChange::Changed,
                    before: Some(json!({"name": "主控", "persona": "旧"})),
                    after: Some(json!({"name": "主控", "persona": "新"})),
                }],
            }],
        };
        assert_eq!(
            render_diff(&diff),
            "v1 → v2\n[prompts]\n  ~ 主控（b_1）改了\n      persona: \"旧\" → \"新\"\n"
        );
    }
}
