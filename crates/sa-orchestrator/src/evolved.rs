//! T3-1：版本里的技能和插件落成文件。
//!
//! 提交时把文件写进 `<数据目录>/versions/staging/<候选号>/<项>/<条目>/`，先检查：技能要
//! `SkillSet` 读得出来，插件要清单合规（人提交的还要跑完整协议自检）。检查不过整个删掉，库里也不留。
//! 切换版本时，先在临时目录里把要新装的插件全部跑一遍协议自检，都过了才动插件宿主：卸掉旧版本
//! 带来的插件、装上新版本的。版本里的技能合成一个纯数据插件 `evolved-skills`。
//! 哪些插件是版本装的记在 `versions/live.json`，人自己装的插件不会被碰。

use crate::room::db;
use crate::Shared;
use sa_engine::{
    entry_files, stored_files, Candidate, Engine, EngineError, NewCandidate, CANDIDATE_REJECTED,
    EVOLVED_SKILLS_PLUGIN, FILE_ITEMS,
};
use sa_plugin::{PluginError, PluginHost, PluginState};
use sa_protocol::ConfigVersion;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// 同一时间只切一次版本：两次切换交错，会把彼此装的插件卸掉。
static APPLYING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const LIVE_FILE: &str = "live.json";

const SKILLS_MANIFEST: &str = r#"[plugin]
name = "evolved-skills"
version = "1.0.0"
description = "配置版本里的技能：切换版本时跟着换，不要手动改"
license = "MIT"
origin = "evolved"

[requires]
protocol = "^1.0"

[provides]
skills = "skills/"
"#;

type Files = BTreeMap<String, String>;

/// 现在由版本装着的插件：插件名 → 内容哈希。
#[derive(Debug, Default, Serialize, Deserialize)]
struct Live {
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    plugins: BTreeMap<String, String>,
}

fn invalid(message: impl Into<String>) -> EngineError {
    EngineError::Invalid(message.into())
}

fn io(what: &str, error: std::io::Error) -> EngineError {
    invalid(format!("{what}：{error}"))
}

fn plugin_error(error: PluginError) -> EngineError {
    invalid(error.to_string())
}

/// 数据目录：会话目录的上一级。
pub(crate) fn data_root(shared: &Shared) -> PathBuf {
    let settings = &shared.settings;
    settings
        .sessions_dir
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| settings.work_dir.clone())
}

fn versions_dir(root: &Path) -> PathBuf {
    root.join("versions")
}

/// 提交时文件放在这里，一个候选一个目录。
pub fn staging_dir(root: &Path) -> PathBuf {
    versions_dir(root).join("staging")
}

fn load_live(root: &Path) -> Live {
    std::fs::read_to_string(versions_dir(root).join(LIVE_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_live(root: &Path, live: &Live) -> Result<(), EngineError> {
    let dir = versions_dir(root);
    std::fs::create_dir_all(&dir).map_err(|e| io("建不了 versions 目录", e))?;
    let tmp = dir.join(format!(".{LIVE_FILE}.tmp"));
    let body = serde_json::to_string_pretty(live).unwrap_or_default();
    std::fs::write(&tmp, body).map_err(|e| io("写不了 live.json", e))?;
    let target = dir.join(LIVE_FILE);
    if std::fs::rename(&tmp, &target).is_err() {
        let _ = std::fs::remove_file(&target);
        std::fs::rename(&tmp, &target).map_err(|e| io("写不了 live.json", e))?;
    }
    Ok(())
}

fn write_files(dir: &Path, files: &Files) -> Result<(), EngineError> {
    for (path, body) in files {
        let target = path
            .split('/')
            .fold(dir.to_path_buf(), |p, part| p.join(part));
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| io("建不了目录", e))?;
        }
        std::fs::write(&target, body).map_err(|e| io(&format!("写不了 {path}"), e))?;
    }
    Ok(())
}

fn hash_files(files: &Files) -> String {
    let mut hasher = Sha256::new();
    for (path, body) in files {
        hasher.update(path.as_bytes());
        hasher.update([0u8]);
        hasher.update((body.len() as u64).to_le_bytes());
        hasher.update(body.as_bytes());
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 版本里的全部技能合成一个纯数据插件。
fn skills_package(skills: &BTreeMap<String, Value>) -> Files {
    let mut files = Files::new();
    files.insert(
        sa_plugin::MANIFEST_FILENAME.to_string(),
        SKILLS_MANIFEST.to_string(),
    );
    for (entry, value) in skills {
        for (path, body) in stored_files(value) {
            files.insert(format!("skills/{entry}/{path}"), body);
        }
    }
    files
}

fn check_skills(skills_dir: &Path, expected: usize) -> Result<(), EngineError> {
    let set = sa_tools::SkillSet::load(skills_dir);
    if !set.problems.is_empty() {
        return Err(invalid(format!(
            "技能读不出来：{}",
            set.problems.join("；")
        )));
    }
    if set.skills.len() != expected {
        return Err(invalid("没认出技能：SKILL.md 开头要有 name 和 description"));
    }
    Ok(())
}

/// 跑一遍插件协议自检（会真的启动插件）。
async fn self_test(dir: &Path) -> Result<(), EngineError> {
    let report = sa_plugin::test_plugin_directory(dir)
        .await
        .map_err(plugin_error)?;
    if report.all_passed() {
        return Ok(());
    }
    let failed: Vec<String> = report
        .checks
        .iter()
        .filter(|c| !c.passed)
        .map(|c| format!("{}：{}", c.label, c.detail))
        .collect();
    Err(invalid(format!(
        "插件「{}」没过协议自检：{}",
        report.plugin_name,
        if failed.is_empty() {
            "没有做任何检查".to_string()
        } else {
            failed.join("；")
        }
    )))
}

/// 人自己装的同名插件不能被版本顶掉。
fn check_not_taken(plugins: &PluginHost, live: &Live, name: &str) -> Result<(), EngineError> {
    if !live.plugins.contains_key(name) && !plugins.installed_versions(name).is_empty() {
        return Err(invalid(format!(
            "已经装了一个叫「{name}」的插件，版本里的插件不能顶掉它；换个名字"
        )));
    }
    Ok(())
}

async fn check_plugin(
    plugins: &PluginHost,
    root: &Path,
    dir: &Path,
    entry: &str,
    run_plugin: bool,
) -> Result<(), EngineError> {
    let manifest = sa_plugin::load_manifest(dir).map_err(plugin_error)?;
    if manifest.plugin.name != entry {
        return Err(invalid(format!(
            "清单里的插件名是「{}」，和条目 {entry} 对不上",
            manifest.plugin.name
        )));
    }
    if sa_plugin::is_reserved_builtin_plugin(entry) {
        return Err(invalid(format!("「{entry}」是内置插件的名字")));
    }
    check_not_taken(plugins, &load_live(root), entry)?;
    if run_plugin {
        self_test(dir).await?;
    }
    Ok(())
}

/// 提交候选。技能和插件先写进 staging 检查，没过就删掉、不进库。
/// `run_plugin` 为假时（进化 Bot 交的）插件只查清单和文件，协议自检留到切换版本时再跑：
/// 自检要启动插件，进化 Bot 不能借它跑自己写的代码。
pub async fn submit_candidate(
    engine: &Arc<Engine>,
    plugins: &PluginHost,
    root: &Path,
    new: NewCandidate,
    run_plugin: bool,
) -> Result<Candidate, EngineError> {
    let item = new.item.trim().to_string();
    let Some(value) = new
        .value
        .as_ref()
        .filter(|_| FILE_ITEMS.contains(&item.as_str()))
    else {
        let engine = engine.clone();
        return db(move || engine.submit_candidate(&new)).await;
    };
    let entry = new.entry.trim().to_string();
    let files = entry_files(&item, &entry, value)?;
    let staging = staging_dir(root);
    let check = staging.join(format!(".check-{}", uuid::Uuid::new_v4().simple()));
    let dir = check.join(&item).join(&entry);
    let out = async {
        write_files(&dir, &files)?;
        if item == "skills" {
            check_skills(&check.join("skills"), 1)?;
        } else {
            check_plugin(plugins, root, &dir, &entry, run_plugin).await?;
        }
        let engine = engine.clone();
        db(move || engine.submit_candidate(&new)).await
    }
    .await;
    match out {
        Ok(candidate) => {
            let target = staging.join(&candidate.id);
            let _ = std::fs::remove_dir_all(&target);
            if let Err(error) = std::fs::rename(&check, &target) {
                tracing::warn!("候选 {} 的文件没放进 staging：{error}", candidate.id);
                let _ = std::fs::remove_dir_all(&check);
            }
            Ok(candidate)
        }
        Err(error) => {
            let _ = std::fs::remove_dir_all(&check);
            Err(error)
        }
    }
}

/// 让插件宿主里由版本装的插件和 `version` 一致；`None` 表示全部卸掉。
/// 先把要新装的插件全部自检完，有一个没过就什么都不动。
async fn apply(
    engine: &Arc<Engine>,
    plugins: &PluginHost,
    root: &Path,
    version: Option<&str>,
) -> Result<(), EngineError> {
    let mut desired: BTreeMap<String, Files> = BTreeMap::new();
    let mut skill_count = 0;
    if let Some(id) = version {
        let (engine, id) = (engine.clone(), id.to_string());
        let (plugin_tree, skill_tree) = db(move || {
            Ok((
                engine.version_item(&id, "plugins")?,
                engine.version_item(&id, "skills")?,
            ))
        })
        .await?;
        for (name, value) in &plugin_tree {
            desired.insert(name.clone(), stored_files(value));
        }
        skill_count = skill_tree.len();
        if !skill_tree.is_empty() {
            desired.insert(EVOLVED_SKILLS_PLUGIN.into(), skills_package(&skill_tree));
        }
    }
    let mut live = load_live(root);
    // 版本装的插件只有一个发行版。被人手动卸掉的按版本重新装；人又装了别的发行版的，
    // 交给人管，不再碰它。
    live.plugins
        .retain(|name, _| plugins.installed_versions(name).len() == 1);
    let hashes: BTreeMap<String, String> = desired
        .iter()
        .map(|(name, files)| (name.clone(), hash_files(files)))
        .collect();
    let gone: Vec<String> = live
        .plugins
        .iter()
        .filter(|(name, hash)| hashes.get(*name) != Some(*hash))
        .map(|(name, _)| name.clone())
        .collect();
    let added: Vec<&String> = hashes
        .iter()
        .filter(|(name, hash)| live.plugins.get(*name) != Some(*hash))
        .map(|(name, _)| name)
        .collect();

    let work = versions_dir(root).join(format!(".apply-{}", uuid::Uuid::new_v4().simple()));
    let out = async {
        for name in &added {
            check_not_taken(plugins, &live, name)?;
            let dir = work.join(name.as_str());
            write_files(&dir, &desired[name.as_str()])?;
            if name.as_str() == EVOLVED_SKILLS_PLUGIN {
                // 合起来再查一遍：重名的、超过上限的技能会被悄悄丢掉。
                check_skills(&dir.join("skills"), skill_count)?;
            }
            self_test(&dir).await?;
        }
        for name in &gone {
            // 留着插件的 data/：切回来时数据和设置还在。
            match plugins.remove(name, false).await {
                Ok(()) | Err(PluginError::NotFound(_)) => {}
                Err(error) => return Err(plugin_error(error)),
            }
            live.plugins.remove(name);
            save_live(root, &live)?;
        }
        let source = format!("evolved:{}", version.unwrap_or_default());
        for name in &added {
            let dir = work.join(name.as_str());
            let manifest = plugins
                .install_dir_with_source(&dir, &source)
                .await
                .map_err(plugin_error)?;
            live.plugins
                .insert((*name).clone(), hashes[name.as_str()].clone());
            save_live(root, &live)?;
            let status = plugins
                .enable(name, Some(&manifest.plugin.version))
                .await
                .map_err(plugin_error)?;
            if status.state != PluginState::Running {
                return Err(invalid(format!(
                    "插件「{name}」没启动起来：{}",
                    status.detail
                )));
            }
        }
        live.version = version.map(str::to_string);
        save_live(root, &live)
    }
    .await;
    let _ = std::fs::remove_dir_all(&work);
    out
}

/// 切到一个版本（回滚也用它）：先换好版本里的技能和插件，再切数据库里的配置。
/// 哪一步没成，插件宿主退回原来那个版本的样子。
pub async fn activate_version(
    engine: &Arc<Engine>,
    plugins: &PluginHost,
    root: &Path,
    id: &str,
) -> Result<ConfigVersion, EngineError> {
    let _applying = APPLYING.lock().await;
    let (lookup, wanted) = (engine.clone(), id.to_string());
    let (previous, target) =
        db(move || Ok((lookup.head_version()?, lookup.get_version(&wanted)?))).await?;
    if target.state == CANDIDATE_REJECTED {
        return Err(invalid(format!(
            "版本 {} 已经淘汰了，不能切过去",
            target.id
        )));
    }
    if let Err(error) = apply(engine, plugins, root, Some(&target.id)).await {
        return Err(restore(engine, plugins, root, previous.as_deref(), error).await);
    }
    let (switch, wanted) = (engine.clone(), target.id.clone());
    match db(move || switch.activate_version(&wanted)).await {
        Ok(version) => Ok(version),
        Err(error) => Err(restore(engine, plugins, root, previous.as_deref(), error).await),
    }
}

async fn restore(
    engine: &Arc<Engine>,
    plugins: &PluginHost,
    root: &Path,
    previous: Option<&str>,
    error: EngineError,
) -> EngineError {
    if let Err(again) = apply(engine, plugins, root, previous).await {
        tracing::warn!("插件没能退回原来的版本：{again}");
    }
    error
}

/// 启动时对一遍：离线切过版本（`sa version activate`）后，插件宿主跟上 `HEAD`。
pub async fn sync(
    engine: &Arc<Engine>,
    plugins: &PluginHost,
    root: &Path,
) -> Result<(), EngineError> {
    let _applying = APPLYING.lock().await;
    let lookup = engine.clone();
    let head = db(move || lookup.head_version()).await?;
    let live = load_live(root);
    let installed = live
        .plugins
        .keys()
        .all(|name| !plugins.installed_versions(name).is_empty());
    if live.version == head && installed {
        return Ok(());
    }
    apply(engine, plugins, root, head.as_deref()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_engine::CANDIDATE_STATE;
    use serde_json::json;

    const FOSSIL: &str = include_str!("../../../protocol/plugin/fossils/1.0/plugin.mjs");

    struct World {
        _tmp: tempfile::TempDir,
        root: PathBuf,
        engine: Arc<Engine>,
        plugins: PluginHost,
    }

    fn world() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let engine = Engine::new(sa_store::Store::open(&root.join("state.db")).unwrap()).unwrap();
        engine.ensure_defaults().unwrap();
        let plugins = PluginHost::new(root.join("plugins"), sa_plugin::HostConfig::default());
        World {
            _tmp: tmp,
            root,
            engine: Arc::new(engine),
            plugins,
        }
    }

    fn skill(name: &str) -> NewCandidate {
        NewCandidate {
            method: "skill_extract".into(),
            item: "skills".into(),
            entry: name.into(),
            value: Some(json!({
                "content": format!(
                    "---\nname: {name}\ndescription: cargo 测试挂在锁上时先删 target 里的锁文件\n---\n\n1. 删锁\n2. 重跑\n"
                )
            })),
            note: "内置 Bot 卡在锁上，Codex 删了锁文件就过了".into(),
            by: "you".into(),
            ..Default::default()
        }
    }

    fn hook_plugin(name: &str, command: &str) -> NewCandidate {
        let manifest = format!(
            "[plugin]\nname = \"{name}\"\nversion = \"0.1.0\"\nlicense = \"MIT\"\n\n\
             [requires]\nprotocol = \"^1.0\"\n\n\
             [provides]\nhooks = {{ command = [\"node\", \"{command}\"], events = [\"pre_tool_use\"], priority = 50 }}\n"
        );
        NewCandidate {
            method: "antibody".into(),
            item: "plugins".into(),
            entry: name.into(),
            value: Some(json!({
                "files": {
                    "myriad-plugin.toml": manifest,
                    "plugin.mjs": FOSSIL,
                }
            })),
            note: "rm -rf 前先拦一下".into(),
            by: "you".into(),
            ..Default::default()
        }
    }

    fn staged(w: &World) -> Vec<String> {
        std::fs::read_dir(staging_dir(&w.root))
            .map(|dir| {
                dir.map(|e| e.unwrap().file_name().to_string_lossy().to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[tokio::test]
    async fn candidates_skill_is_staged_diffed_hot_registered_and_rolled_back() {
        let w = world();
        let head = w.engine.head_version().unwrap().unwrap();
        let c = submit_candidate(&w.engine, &w.plugins, &w.root, skill("cargo-lock"), true)
            .await
            .unwrap();
        assert_eq!(c.state, CANDIDATE_STATE);
        assert_eq!(c.method, "skill_extract");
        let file = staging_dir(&w.root)
            .join(&c.id)
            .join("skills/cargo-lock/SKILL.md");
        assert!(file.is_file(), "文件放在 staging/<候选号>/ 下");
        assert_eq!(staged(&w), vec![c.id.clone()], "检查用的临时目录不留");

        let diff = w.engine.diff_versions(&head, &c.version_id).unwrap();
        assert_eq!(diff.items.len(), 1);
        assert_eq!(diff.items[0].item, "skills");
        assert_eq!(diff.items[0].entries[0].key, "cargo-lock");
        assert!(w.plugins.load_skills().skills.is_empty(), "提交后还没生效");

        activate_version(&w.engine, &w.plugins, &w.root, &c.version_id)
            .await
            .unwrap();
        assert_eq!(w.engine.head_version().unwrap().unwrap(), c.version_id);
        let names: Vec<String> = w
            .plugins
            .load_skills()
            .skills
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(names, vec!["cargo-lock".to_string()]);

        activate_version(&w.engine, &w.plugins, &w.root, &head)
            .await
            .unwrap();
        assert!(w.plugins.load_skills().skills.is_empty());
        assert!(w
            .plugins
            .installed_versions(EVOLVED_SKILLS_PLUGIN)
            .is_empty());
        assert!(!w
            .root
            .join("plugins")
            .join(EVOLVED_SKILLS_PLUGIN)
            .join("1.0.0")
            .exists());
    }

    #[tokio::test]
    async fn candidates_hook_plugin_passes_protocol_check_and_is_enabled_then_removed() {
        let w = world();
        let head = w.engine.head_version().unwrap().unwrap();
        let c = submit_candidate(
            &w.engine,
            &w.plugins,
            &w.root,
            hook_plugin("rm-guard", "plugin.mjs"),
            true,
        )
        .await
        .unwrap();
        let dir = staging_dir(&w.root).join(&c.id).join("plugins/rm-guard");
        assert!(dir.join("myriad-plugin.toml").is_file());
        assert!(
            !w.root.join("plugins/rm-guard").exists(),
            "提交时不进正式目录"
        );
        let diff = w.engine.diff_versions(&head, &c.version_id).unwrap();
        assert_eq!(diff.items[0].item, "plugins");

        activate_version(&w.engine, &w.plugins, &w.root, &c.version_id)
            .await
            .unwrap();
        let status = w
            .plugins
            .status()
            .into_iter()
            .find(|s| s.name == "rm-guard")
            .expect("切过去后插件装上了");
        assert_eq!(status.state, PluginState::Running);
        assert!(w.plugins.has_hooks());

        activate_version(&w.engine, &w.plugins, &w.root, &head)
            .await
            .unwrap();
        assert!(w.plugins.status().iter().all(|s| s.name != "rm-guard"));
        assert!(!w.plugins.has_hooks());
        assert!(
            w.plugins.installed_versions("rm-guard").is_empty(),
            "回滚后不留代码"
        );
        assert!(!w.root.join("plugins/rm-guard/0.1.0").exists());
        w.plugins.shutdown_all().await;
    }

    #[tokio::test]
    async fn candidates_plugin_that_fails_protocol_check_is_not_saved() {
        let w = world();
        let versions = w.engine.list_versions().unwrap().len();
        let bad = hook_plugin("broken", "missing.mjs");
        let error = submit_candidate(&w.engine, &w.plugins, &w.root, bad, true)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("协议自检"), "{error}");
        let mut wrong_name = hook_plugin("named", "plugin.mjs");
        wrong_name.entry = "other".into();
        submit_candidate(&w.engine, &w.plugins, &w.root, wrong_name, true)
            .await
            .unwrap_err();
        assert_eq!(w.engine.list_versions().unwrap().len(), versions);
        assert!(staged(&w).is_empty(), "没过检查的文件都删掉了");
    }

    #[tokio::test]
    async fn candidates_unchecked_plugin_from_evolver_is_checked_on_switch_and_nothing_changes() {
        let w = world();
        let head = w.engine.head_version().unwrap().unwrap();
        let mut bad = hook_plugin("broken", "missing.mjs");
        bad.by = "Evolver".into();
        let c = submit_candidate(&w.engine, &w.plugins, &w.root, bad, false)
            .await
            .unwrap();
        let error = activate_version(&w.engine, &w.plugins, &w.root, &c.version_id)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("协议自检"), "{error}");
        assert_eq!(w.engine.head_version().unwrap().unwrap(), head);
        assert!(w.plugins.installed_versions("broken").is_empty());
        assert!(!w.root.join("plugins/broken").exists());
    }

    #[tokio::test]
    async fn candidates_version_plugin_cannot_replace_one_you_installed() {
        let w = world();
        let c = submit_candidate(
            &w.engine,
            &w.plugins,
            &w.root,
            hook_plugin("rm-guard", "plugin.mjs"),
            false,
        )
        .await
        .unwrap();
        let mine = w.root.join("mine");
        for (path, body) in
            stored_files(&w.engine.version_item(&c.version_id, "plugins").unwrap()["rm-guard"])
        {
            let target = mine.join(path);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, body).unwrap();
        }
        w.plugins.install_dir(&mine).await.unwrap();
        let error = activate_version(&w.engine, &w.plugins, &w.root, &c.version_id)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("顶掉"), "{error}");
        assert_eq!(w.plugins.installed_versions("rm-guard").len(), 1);
    }

    #[tokio::test]
    async fn candidates_rollback_keeps_a_release_you_installed_by_hand() {
        let w = world();
        let head = w.engine.head_version().unwrap().unwrap();
        let c = submit_candidate(
            &w.engine,
            &w.plugins,
            &w.root,
            hook_plugin("rm-guard", "plugin.mjs"),
            true,
        )
        .await
        .unwrap();
        activate_version(&w.engine, &w.plugins, &w.root, &c.version_id)
            .await
            .unwrap();
        let mine = w.root.join("mine");
        let files =
            stored_files(&w.engine.version_item(&c.version_id, "plugins").unwrap()["rm-guard"]);
        for (path, body) in files {
            let target = mine.join(path);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::write(target, body.replace("0.1.0", "0.2.0")).unwrap();
        }
        w.plugins.install_dir(&mine).await.unwrap();

        activate_version(&w.engine, &w.plugins, &w.root, &head)
            .await
            .unwrap();
        assert_eq!(
            w.plugins.installed_versions("rm-guard").len(),
            2,
            "人装的那份还在"
        );
        w.plugins.shutdown_all().await;
    }

    #[tokio::test]
    async fn candidates_version_with_two_skills_of_the_same_name_is_not_activated() {
        let w = world();
        let head = w.engine.head_version().unwrap().unwrap();
        let first = submit_candidate(&w.engine, &w.plugins, &w.root, skill("cargo-lock"), true)
            .await
            .unwrap();
        let mut twin = skill("cargo-lock");
        twin.entry = "cargo-lock-2".into();
        twin.parent = Some(first.version_id.clone());
        let second = submit_candidate(&w.engine, &w.plugins, &w.root, twin, true)
            .await
            .unwrap();
        let error = activate_version(&w.engine, &w.plugins, &w.root, &second.version_id)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("已经有一个叫"), "{error}");
        assert_eq!(w.engine.head_version().unwrap().unwrap(), head);
        assert!(w.plugins.load_skills().skills.is_empty());
    }
}
