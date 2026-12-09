//! `sa cassette`：看录下的模型响应和回放命中。只读数据目录，可以和 `sa serve` 同时运行。

use crate::paths::DataDir;
use anyhow::Result;
use clap::Subcommand;
use sa_llm::Cassettes;
use std::io::Write;
use std::process::ExitCode;

#[derive(Debug, Subcommand)]
pub enum CassetteCommand {
    /// 录了多少条响应，回放命中、未命中各多少次
    Stats {
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
}

pub fn run(data_dir: &DataDir, command: CassetteCommand) -> Result<ExitCode> {
    match command {
        CassetteCommand::Stats { json } => {
            let stats = Cassettes::stats(&data_dir.cassettes())?;
            let mut out = std::io::stdout();
            if json {
                writeln!(out, "{}", serde_json::to_string_pretty(&stats)?)?;
            } else {
                let rate = (stats.hits * 100)
                    .checked_div(stats.hits + stats.misses)
                    .map(|r| format!("，命中率 {r}%"))
                    .unwrap_or_default();
                writeln!(
                    out,
                    "录下 {} 条响应；回放命中 {} 次，未命中 {} 次{rate}",
                    stats.recorded, stats.hits, stats.misses
                )?;
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}
