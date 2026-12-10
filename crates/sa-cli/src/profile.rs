//! `sa profile`：看自我画像。直接读数据目录，不能和 `sa serve` 同时运行。

use crate::app::{init_logging, open_state};
use crate::paths::DataDir;
use anyhow::Result;
use std::io::Write;
use std::process::ExitCode;

pub fn run(data_dir: &DataDir, json: bool) -> Result<ExitCode> {
    init_logging(tracing::Level::WARN);
    let (engine, _lock) = open_state(data_dir)?;
    let profile = engine.self_profile()?;
    let mut out = std::io::stdout();
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(&profile)?)?;
        return Ok(ExitCode::SUCCESS);
    }
    let names: std::collections::HashMap<_, _> = engine
        .list_bots()?
        .into_iter()
        .map(|b| (b.id, b.name))
        .collect();
    if profile.entries.is_empty() {
        writeln!(out, "还没有样本：任务节点结束后才会有。")?;
    }
    for e in &profile.entries {
        let n = f64::from(e.n.max(1));
        let failures: Vec<String> = e
            .failures
            .iter()
            .map(|(code, count)| format!("{code}×{count}"))
            .collect();
        writeln!(
            out,
            "{:<10} {:<8} {:<10} {:<10} {:<8} {:>3} 次  成功 {:>3.0}%  平均花费 {:.2}  平均 {:.1} 分钟  {}",
            names.get(&e.bot_id).map_or(e.bot_id.as_str(), String::as_str),
            e.model,
            or_dash(&e.role),
            or_dash(&e.lang),
            e.form,
            e.n,
            f64::from(e.success) / n * 100.0,
            e.cost_sum / n,
            e.time_sum_ms as f64 / n / 60_000.0,
            failures.join(" "),
        )?;
    }
    for c in &profile.calibration {
        writeln!(
            out,
            "版本 {:<5} 预估 {:>3} 次  Brier {:.3}",
            c.version_id, c.n, c.brier
        )?;
    }
    Ok(ExitCode::SUCCESS)
}

fn or_dash(text: &str) -> &str {
    if text.is_empty() {
        "-"
    } else {
        text
    }
}
