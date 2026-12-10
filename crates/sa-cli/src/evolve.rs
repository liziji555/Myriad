//! `sa evolve`：进化候选。`sa serve` 或桌面端开着时走它的接口，没开时直接读写数据目录。

use crate::app::{init_logging, open_state};
use crate::live::{encode_segment, LiveClient};
use crate::paths::DataDir;
use anyhow::{bail, Result};
use chrono::{Local, TimeZone};
use clap::Subcommand;
use sa_engine::{Candidate, NewCandidate};
use sa_protocol::VersionDiff;
use sa_server::{CandidateDetail, RejectCandidateRequest, SubmitCandidateRequest};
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
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(execute(data_dir, command, &mut std::io::stdout()))?;
    Ok(ExitCode::SUCCESS)
}

/// `sa serve` 开着时走它的接口，没开时直接读写数据库。
async fn execute(data_dir: &DataDir, command: EvolveCommand, out: &mut impl Write) -> Result<()> {
    match crate::live::connect_unless_free(data_dir).await? {
        Some(client) => online(&client, command, out).await,
        None => offline(data_dir, command, out),
    }
}

/// `--value` / `--remove` 换成要改成的内容；`None` 表示去掉。
fn change(value: Option<String>, remove: bool) -> Result<Option<serde_json::Value>> {
    match (value, remove) {
        (_, true) => Ok(None),
        (Some(text), false) => {
            Ok(Some(serde_json::from_str(&text).map_err(|e| {
                anyhow::anyhow!("--value 不是合法的 JSON：{e}")
            })?))
        }
        (None, false) => bail!("要给 --value 或 --remove"),
    }
}

fn offline(data_dir: &DataDir, command: EvolveCommand, out: &mut impl Write) -> Result<()> {
    let (engine, _lock) = open_state(data_dir)?;
    match command {
        EvolveCommand::Candidates { json } => print_list(out, &engine.list_candidates()?, json),
        EvolveCommand::Show { id } => {
            let c = engine.get_candidate(&id)?;
            let diff = engine.diff_versions(&c.parent_version, &c.version_id)?;
            print_detail(out, &c, diff)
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
            let c = engine.submit_candidate(&NewCandidate {
                parent,
                method,
                item,
                entry,
                value: change(value, remove)?,
                note,
                by: "you".into(),
            })?;
            print_submitted(out, &c)
        }
        EvolveCommand::Reject { id, reason } => {
            print_rejected(out, &engine.reject_candidate(&id, &reason)?)
        }
    }
}

async fn online(client: &LiveClient, command: EvolveCommand, out: &mut impl Write) -> Result<()> {
    match command {
        EvolveCommand::Candidates { json } => {
            let all: Vec<Candidate> = client.get("/api/evolve/candidates").await?;
            print_list(out, &all, json)
        }
        EvolveCommand::Show { id } => {
            let detail: CandidateDetail = client
                .get(&format!("/api/evolve/candidates/{}", encode_segment(&id)))
                .await?;
            print_detail(out, &detail.candidate, detail.diff)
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
            let value = change(value, remove)?;
            let c: Candidate = client
                .post(
                    "/api/evolve/candidates",
                    &SubmitCandidateRequest {
                        parent,
                        method,
                        item,
                        entry,
                        remove: value.is_none(),
                        value,
                        note,
                    },
                )
                .await?;
            print_submitted(out, &c)
        }
        EvolveCommand::Reject { id, reason } => {
            let c: Candidate = client
                .post(
                    &format!("/api/evolve/candidates/{}/reject", encode_segment(&id)),
                    &RejectCandidateRequest { reason },
                )
                .await?;
            print_rejected(out, &c)
        }
    }
}

fn print_list(out: &mut impl Write, all: &[Candidate], json: bool) -> Result<()> {
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(all)?)?;
    } else if all.is_empty() {
        writeln!(out, "还没有候选。")?;
    } else {
        for c in all {
            writeln!(out, "{}", line(c))?;
        }
    }
    Ok(())
}

fn print_detail(out: &mut impl Write, c: &Candidate, diff: VersionDiff) -> Result<()> {
    writeln!(out, "{}", line(c))?;
    writeln!(out, "说明  {}", c.note)?;
    if !c.reason.is_empty() {
        writeln!(out, "理由  {}", c.reason)?;
    }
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
    Ok(())
}

fn print_submitted(out: &mut impl Write, c: &Candidate) -> Result<()> {
    writeln!(
        out,
        "已提交候选 {}（候选版本 {}，父版本 {}）。现在的配置没有变。",
        c.id, c.version_id, c.parent_version
    )?;
    Ok(())
}

fn print_rejected(out: &mut impl Write, c: &Candidate) -> Result<()> {
    writeln!(out, "已淘汰候选 {}（{}）。", c.id, c.version_id)?;
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::RunArgs;
    use crate::replay::{HoldoutCommand, ReplayCommand};
    use std::time::{Duration, Instant};

    fn evolve(data_dir: &DataDir, command: EvolveCommand) -> Result<String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let mut out = Vec::new();
        runtime.block_on(execute(data_dir, command, &mut out))?;
        Ok(String::from_utf8(out)?)
    }

    fn submit(persona: &str) -> EvolveCommand {
        EvolveCommand::Submit {
            method: "文本梯度".into(),
            item: "prompts".into(),
            entry: String::new(),
            value: Some(serde_json::json!({ "persona": persona }).to_string()),
            remove: false,
            note: "失败轨迹里它总忘了先跑测试，人设里加一句".into(),
            parent: None,
        }
    }

    #[test]
    fn evolve_and_replay_go_through_the_running_server_instead_of_fighting_for_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = DataDir::resolve(Some(tmp.path().join("data"))).unwrap();
        let master = {
            let (engine, _lock) = open_state(&data_dir).unwrap();
            engine.list_bots().unwrap().remove(0).id.to_string()
        };
        let with_master = |command: EvolveCommand| match command {
            EvolveCommand::Submit {
                method,
                item,
                value,
                remove,
                note,
                parent,
                ..
            } => EvolveCommand::Submit {
                method,
                item,
                entry: master.clone(),
                value,
                remove,
                note,
                parent,
            },
            other => other,
        };

        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = {
            let data_dir = data_dir.clone();
            let workdir = tmp.path().to_path_buf();
            std::thread::spawn(move || {
                let args = RunArgs {
                    workdir: Some(workdir),
                    mock: true,
                };
                crate::serve_until(&data_dir, &args, Some(0), |_| {}, async move {
                    let _ = stopped.await;
                })
            })
        };
        let deadline = Instant::now() + Duration::from_secs(30);
        while !data_dir.server_addr().exists() {
            assert!(!server.is_finished(), "服务没起来");
            assert!(Instant::now() < deadline, "等不到 server.addr");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(open_state(&data_dir).is_err(), "服务开着时锁应当被占着");

        let submitted = evolve(&data_dir, with_master(submit("改完先跑测试。"))).unwrap();
        assert!(submitted.contains("已提交候选"), "{submitted}");
        let listed = evolve(&data_dir, EvolveCommand::Candidates { json: true }).unwrap();
        let all: Vec<Candidate> = serde_json::from_str(&listed).unwrap();
        assert_eq!(all.len(), 1);
        let id = all[0].id.clone();
        let shown = evolve(&data_dir, EvolveCommand::Show { id: id.clone() }).unwrap();
        assert!(shown.contains("改完先跑测试。"), "{shown}");
        let duplicate = evolve(&data_dir, with_master(submit("改完先跑测试。"))).unwrap_err();
        assert!(duplicate.to_string().contains("HTTP 4"), "{duplicate}");
        let rejected = evolve(
            &data_dir,
            EvolveCommand::Reject {
                id: id.clone(),
                reason: "没用".into(),
            },
        )
        .unwrap();
        assert!(rejected.contains("已淘汰候选"), "{rejected}");

        let listed = crate::replay::dispatch(
            &data_dir,
            ReplayCommand::List {
                suite: None,
                json: true,
            },
        )
        .unwrap();
        assert_eq!(listed, ExitCode::SUCCESS);
        let not_saved = crate::replay::dispatch(
            &data_dir,
            ReplayCommand::Save {
                task: "没有这个任务".into(),
            },
        )
        .unwrap_err();
        assert!(not_saved.to_string().contains("HTTP 4"), "{not_saved}");
        let holdout = crate::replay::dispatch(
            &data_dir,
            ReplayCommand::Holdout {
                command: HoldoutCommand::List { json: true },
            },
        )
        .unwrap_err();
        assert!(holdout.to_string().contains("独占"), "{holdout}");

        stop.send(()).unwrap();
        server.join().unwrap().unwrap();

        let offline = evolve(&data_dir, EvolveCommand::Candidates { json: true }).unwrap();
        let all: Vec<Candidate> = serde_json::from_str(&offline).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, id);
        assert_eq!(all[0].reason, "没用");
    }

    #[test]
    fn a_stale_server_addr_is_an_error_not_a_second_writer() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = DataDir::resolve(Some(tmp.path().join("data"))).unwrap();
        data_dir.create().unwrap();
        let _held = crate::app::try_acquire_data_dir_lock(&data_dir.lock())
            .unwrap()
            .unwrap();
        let err = evolve(&data_dir, EvolveCommand::Candidates { json: false }).unwrap_err();
        assert!(!data_dir.database().exists(), "不该绕过锁去开数据库");
        assert!(!err.to_string().is_empty());
    }
}
