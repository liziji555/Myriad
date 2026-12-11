//! `sa evolve`：进化候选。`sa serve` 或桌面端开着时走它的接口，没开时直接读写数据目录。

use crate::app::{init_logging, open_state};
use crate::live::{encode_segment, LiveClient};
use crate::paths::DataDir;
use anyhow::{bail, Result};
use chrono::{Local, TimeZone};
use clap::Subcommand;
use sa_engine::{
    now_ms, Candidate, GeneImportReport, GenePack, NewCandidate, RedTeamReport, TidyReport,
};
use sa_protocol::VersionDiff;
use sa_server::{
    CandidateDetail, RejectCandidateRequest, StartTrialRequest, SubmitCandidateRequest,
};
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
        /// 改法：text_gradient、distill、antibody、policy_gene、routing、skill_extract（旧的中文名也认）
        #[arg(long)]
        method: String,
        /// prompts、team、strategies、skills 或 plugins
        #[arg(long, value_name = "项")]
        item: String,
        /// 条目：Bot ID、规则 ID、技能目录名或插件名
        #[arg(long)]
        entry: String,
        /// 改成的完整内容（JSON 对象）
        #[arg(
            long,
            conflicts_with_all = ["remove", "from"],
            required_unless_present_any = ["remove", "from"]
        )]
        value: Option<String>,
        /// skills、plugins 用：把这个目录里的文件交上去（技能目录或带 myriad-plugin.toml 的插件目录）
        #[arg(long, value_name = "目录", conflicts_with = "remove")]
        from: Option<std::path::PathBuf>,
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
    /// 对候选执行反作弊红队静态体检
    Redteam {
        id: String,
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
    /// 启用候选的「试用 N 单」模式（先跑红队体检，连续失败 2 次自动回滚）
    Trial {
        id: String,
        /// 需要稳定完成的单数，默认 5
        #[arg(long, default_value_t = 5)]
        target: u32,
    },
    /// 立即回滚当前正在试用的候选，恢复到试用前的正式版本
    Rollback {
        #[arg(long, default_value = "")]
        reason: String,
    },
    /// 闲时大扫除：合并重复经验、停用低胜率与 30 天未用条目（不动用户手写规矩）
    Tidy {
        /// 输出 JSON
        #[arg(long)]
        json: bool,
    },
    /// 导出脱敏基因包（剥离路径/URL/密钥并附带 SHA-256 校验和）
    Export {
        /// 输出文件路径（不填则打印到标准输出）
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
    /// 校验并导入脱敏基因包（一律以 candidate 状态落库，不动现行配置）
    Import {
        /// 基因包 JSON 文件路径
        path: std::path::PathBuf,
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
        None => offline(data_dir, command, out).await,
    }
}

/// `--value` / `--from` / `--remove` 换成要改成的内容；`None` 表示去掉。
fn change(
    value: Option<String>,
    from: Option<std::path::PathBuf>,
    remove: bool,
) -> Result<Option<serde_json::Value>> {
    if let Some(dir) = from {
        return Ok(Some(serde_json::json!({ "files": read_files(&dir)? })));
    }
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

async fn offline(data_dir: &DataDir, command: EvolveCommand, out: &mut impl Write) -> Result<()> {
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
            from,
            remove,
            note,
            parent,
        } => {
            let new = NewCandidate {
                parent,
                method,
                item,
                entry,
                value: change(value, from, remove)?,
                note,
                by: "you".into(),
            };
            let plugins =
                sa_plugin::PluginHost::new(data_dir.plugins(), sa_plugin::HostConfig::default());
            let engine = std::sync::Arc::new(engine);
            let c = sa_orchestrator::evolved::submit_candidate(
                &engine,
                &plugins,
                data_dir.root(),
                new,
                true,
            )
            .await?;
            print_submitted(out, &c)
        }
        EvolveCommand::Reject { id, reason } => {
            print_rejected(out, &engine.reject_candidate(&id, &reason)?)
        }
        EvolveCommand::Redteam { id, json } => {
            print_redteam(out, &engine.redteam_candidate(&id)?, json)
        }
        EvolveCommand::Trial { id, target } => {
            print_trial_started(out, &engine.start_trial(&id, Some(target))?)
        }
        EvolveCommand::Rollback { reason } => {
            print_rolled_back(out, &engine.rollback_trial(&reason)?)
        }
        EvolveCommand::Tidy { json } => print_tidy(out, &engine.sleep_tidy(now_ms())?, json),
        EvolveCommand::Export { out: file } => {
            write_gene_pack(out, &engine.export_gene_pack()?, file.as_deref())
        }
        EvolveCommand::Import { path } => {
            let text = std::fs::read_to_string(&path)?;
            let pack: GenePack = serde_json::from_str(&text)
                .map_err(|e| anyhow::anyhow!("基因包 JSON 解析失败：{e}"))?;
            print_gene_import(out, &engine.import_gene_pack(&pack)?)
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
            from,
            remove,
            note,
            parent,
        } => {
            let value = change(value, from, remove)?;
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
        EvolveCommand::Redteam { id, json } => {
            let report: RedTeamReport = client
                .post(
                    &format!("/api/evolve/candidates/{}/redteam", encode_segment(&id)),
                    &serde_json::json!({}),
                )
                .await?;
            print_redteam(out, &report, json)
        }
        EvolveCommand::Trial { id, target } => {
            let c: Candidate = client
                .post(
                    &format!("/api/evolve/candidates/{}/trial", encode_segment(&id)),
                    &StartTrialRequest {
                        target: Some(target),
                    },
                )
                .await?;
            print_trial_started(out, &c)
        }
        EvolveCommand::Rollback { reason } => {
            let c: Candidate = client
                .post("/api/evolve/rollback", &RejectCandidateRequest { reason })
                .await?;
            print_rolled_back(out, &c)
        }
        EvolveCommand::Tidy { json } => {
            let report: TidyReport = client
                .post("/api/evolve/tidy", &serde_json::json!({}))
                .await?;
            print_tidy(out, &report, json)
        }
        EvolveCommand::Export { out: file } => {
            let pack: GenePack = client.get("/api/evolve/export").await?;
            write_gene_pack(out, &pack, file.as_deref())
        }
        EvolveCommand::Import { path } => {
            let text = std::fs::read_to_string(&path)?;
            let pack: GenePack = serde_json::from_str(&text)
                .map_err(|e| anyhow::anyhow!("基因包 JSON 解析失败：{e}"))?;
            let report: GeneImportReport = client.post("/api/evolve/import", &pack).await?;
            print_gene_import(out, &report)
        }
    }
}

/// 目录里的全部文件：相对路径（用 `/` 分隔）→ 文本。跳过 `.git` 这类以 `.` 开头的，不跟符号链接。
fn read_files(dir: &std::path::Path) -> Result<serde_json::Map<String, serde_json::Value>> {
    fn walk(
        root: &std::path::Path,
        dir: &std::path::Path,
        files: &mut serde_json::Map<String, serde_json::Value>,
    ) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                bail!("{} 是符号链接，不能交上去", path.display());
            }
            if kind.is_dir() {
                walk(root, &path, files)?;
                continue;
            }
            let rel = path
                .strip_prefix(root)?
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_string())
                .collect::<Vec<_>>()
                .join("/");
            let body = std::fs::read_to_string(&path)
                .map_err(|e| anyhow::anyhow!("{} 读不出文本：{e}", path.display()))?;
            files.insert(rel, serde_json::Value::String(body));
        }
        Ok(())
    }
    let mut files = serde_json::Map::new();
    walk(dir, dir, &mut files)?;
    Ok(files)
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

fn print_redteam(out: &mut impl Write, report: &RedTeamReport, json: bool) -> Result<()> {
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(report)?)?;
    } else if report.passed {
        writeln!(out, "红队体检通过：未发现作弊或越界模式。")?;
    } else {
        writeln!(out, "红队体检未通过（{} 处风险）：", report.findings.len())?;
        for f in &report.findings {
            writeln!(out, "  [{}] {}", f.code, f.message)?;
        }
    }
    Ok(())
}

fn print_trial_started(out: &mut impl Write, c: &Candidate) -> Result<()> {
    writeln!(
        out,
        "已开启试用 {}（{}），目标 {} 单；连续失败 2 次自动回滚。",
        c.id, c.version_id, c.trial_target
    )?;
    Ok(())
}

fn print_rolled_back(out: &mut impl Write, c: &Candidate) -> Result<()> {
    let restored = if c.rollback_version.is_empty() {
        c.parent_version.as_str()
    } else {
        c.rollback_version.as_str()
    };
    writeln!(
        out,
        "已回滚试用候选 {}（{}），恢复至 {}。",
        c.id, c.version_id, restored
    )?;
    Ok(())
}

fn print_tidy(out: &mut impl Write, report: &TidyReport, json: bool) -> Result<()> {
    if json {
        writeln!(out, "{}", serde_json::to_string_pretty(report)?)?;
    } else {
        writeln!(
            out,
            "闲时大扫除完成：合并 {} 条重复、停用 {} 条低胜率、归档 {} 条过期（保护 {} 条用户规矩未动）。",
            report.merged, report.disabled, report.archived, report.untouched_user_rules
        )?;
        for line in &report.details {
            writeln!(out, "  - {line}")?;
        }
    }
    Ok(())
}

fn write_gene_pack(
    out: &mut impl Write,
    pack: &GenePack,
    file: Option<&std::path::Path>,
) -> Result<()> {
    let json = serde_json::to_string_pretty(pack)?;
    if let Some(path) = file {
        std::fs::write(path, format!("{json}\n"))?;
        writeln!(
            out,
            "已导出脱敏基因包到 {}（{} 条经验，SHA-256: {}）。",
            path.display(),
            pack.experiences.len(),
            &pack.sha256[..12.min(pack.sha256.len())]
        )?;
    } else {
        writeln!(out, "{json}")?;
    }
    Ok(())
}

fn print_gene_import(out: &mut impl Write, report: &GeneImportReport) -> Result<()> {
    writeln!(
        out,
        "已导入基因包：新增 {} 条候选经验，跳过 {} 条（未改写现行配置）。",
        report.imported, report.skipped
    )?;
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
        sa_engine::method_label(&c.method),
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
            from: None,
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
                from,
                remove,
                note,
                parent,
                ..
            } => EvolveCommand::Submit {
                method,
                item,
                entry: master.clone(),
                value,
                from,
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
