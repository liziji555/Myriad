//! 进化候选（框架 03 第 4.1 节第 3 步，P7-1）：进化 Bot 读父版本的工作副本，
//! 只改一处，写清改了什么、为什么，提交成一个状态为「候选」的配置版本。
//! 候选不会成为 `HEAD`，现在的配置一点不动；后面的四道门和分级上线再决定它的去留。

use crate::audit::{audit_in_tx, Audit};
use crate::reflexes::{build, check_links, has_cycle, references, request_of};
use crate::team::{check_harness, check_role};
use crate::versions::{hash_of, load_tree, write_tree, Tree};
use crate::{now_ms, to_json, Engine, EngineError, Result};
use sa_protocol::{ConfigVersion, Harness, ModelTier, Reflex, ReflexId};
use sa_store::candidates::{self, Candidate};
use sa_store::{rooms, versions, Transaction};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};

/// 职务写成这个的 Bot 在任务里多两个工具：读工作副本、提交候选。
pub const EVOLUTION_ROLE: &str = "进化";

/// 候选版本和候选的状态名。
pub const CANDIDATE_STATE: &str = "候选";
/// 正在真实试用中的候选。
pub const CANDIDATE_TRIAL: &str = "试用";
/// 试用通过并已转正的候选。
pub const CANDIDATE_PROMOTED: &str = "正式";
/// 淘汰的候选。
pub const CANDIDATE_REJECTED: &str = "淘汰";
/// 默认试用单数（5 个真实会话/任务）。
pub const DEFAULT_TRIAL_TARGET: u32 = 5;
/// 试用期间连续失败达到该次数立即自动回滚。
pub const TRIAL_ROLLBACK_CONSECUTIVE_FAILURES: u32 = 2;

/// 试用期间记录一次结果后的状态迁移。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "transition", rename_all = "snake_case")]
pub enum TrialTransition {
    /// 仍在试用中。
    Continuing(Candidate),
    /// 满目标单数无退回，已自动转正。
    Promoted(Candidate),
    /// 连续失败达到阈值，已自动回滚到父/上一正式版本。
    RolledBack(Candidate),
}

/// 进化 Bot 现在能改的项：切换版本时真会生效的五项。`skills` 和 `plugins` 是文件：
/// 每个条目是一个技能目录或一个标准插件目录，内容写成 `{"files": {相对路径: 文本}}`。
pub const CANDIDATE_ITEMS: [&str; 5] = ["prompts", "team", "strategies", "skills", "plugins"];

/// 内容是文件的两项。
pub const FILE_ITEMS: [&str; 2] = ["skills", "plugins"];

/// 版本里的技能合在一起，装成这个名字的纯数据插件。插件候选不能叫这个名字。
pub const EVOLVED_SKILLS_PLUGIN: &str = "evolved-skills";

/// 改法（框架 03 第 4.2 节）：稳定的英文编号、给人看的名字、能改的项。
/// 「重组」要两个父版本，「核心源码」走 GitHub，都不在这里。
pub const CANDIDATE_METHODS: [(&str, &str, &[&str]); 6] = [
    (
        "text_gradient",
        "文本梯度",
        &["prompts", "strategies", "skills"],
    ),
    ("distill", "拜师", &["prompts", "skills"]),
    ("antibody", "失败变抗体", &["strategies", "plugins"]),
    ("policy_gene", "策略基因", &["strategies"]),
    ("routing", "路由调整", &["team"]),
    ("skill_extract", "技能提取", &["skills", "plugins"]),
];

/// 以前存进库里、接口里还会收到的中文改法名。
const LEGACY_METHODS: [(&str, &str); 1] = [("协作方式", "routing")];

/// 改法的稳定编号：英文编号原样返回，旧的中文名换成对应的编号；没有这种改法时为 `None`。
pub fn method_id(method: &str) -> Option<&'static str> {
    let method = method.trim();
    CANDIDATE_METHODS
        .iter()
        .find(|(id, label, _)| *id == method || *label == method)
        .map(|(id, _, _)| *id)
        .or_else(|| {
            LEGACY_METHODS
                .iter()
                .find(|(label, _)| *label == method)
                .map(|(_, id)| *id)
        })
}

/// 给人看的改法名。认不出来的原样返回。
pub fn method_label(method: &str) -> &str {
    match method_id(method) {
        Some(id) => CANDIDATE_METHODS
            .iter()
            .find(|(m, _, _)| *m == id)
            .map(|(_, label, _)| *label)
            .unwrap_or(method),
        None => method,
    }
}

/// 一个文件条目最多这么多文件、这么多字节。
const MAX_FILES: usize = 64;
const MAX_FILE_BYTES: usize = 512 * 1024;

/// 父版本的工作副本：进化 Bot 照着它改一处。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WorkingCopy {
    pub parent: String,
    /// 能改的五项，项 → 条目 → 内容。
    pub items: BTreeMap<String, Tree>,
}

/// 提交的一处改动。
#[derive(Debug, Clone, Default)]
pub struct NewCandidate {
    /// 父版本；为空时用当前正式版本。
    pub parent: Option<String>,
    pub method: String,
    pub item: String,
    /// 条目：Bot ID 或规则 ID。
    pub entry: String,
    /// 改成什么；`None` 表示去掉这个条目。
    pub value: Option<Value>,
    /// 变更说明：改了什么、为什么。
    pub note: String,
    /// 谁提交的：Bot 的名字，人用 `you`。
    pub by: String,
}

fn invalid(message: impl Into<String>) -> EngineError {
    EngineError::Invalid(message.into())
}

/// 找到父版本：给了就用它，没给用 `HEAD`。
fn parent_of(tx: &sa_store::Connection, parent: Option<&str>) -> Result<ConfigVersion> {
    let id = match parent.map(str::trim).filter(|p| !p.is_empty()) {
        Some(id) => id.to_string(),
        None => versions::head(tx)?.ok_or_else(|| invalid("还没有配置版本，没有可以改的父版本"))?,
    };
    versions::get(tx, &id)?.ok_or_else(|| EngineError::NotFound(format!("没有版本 {id}")))
}

fn text(value: &Value, field: &str) -> Option<String> {
    value
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 检查改动、整理成和快照一样的形状。返回 `None` 表示去掉。
fn normalize(
    item: &str,
    entry: &str,
    value: Option<&Value>,
    old: Option<&Value>,
    team: &Tree,
) -> Result<Option<Value>> {
    let Some(value) = value else {
        return match item {
            "prompts" => Err(invalid("人设不能单独去掉；要去掉 Bot，改 team")),
            _ if old.is_none() => Err(invalid(format!("父版本的 {item} 里没有 {entry}，没法去掉"))),
            "team" if old.and_then(|o| o["is_master"].as_bool()) == Some(true) => {
                Err(invalid("主 Bot 不能去掉"))
            }
            _ => Ok(None),
        };
    };
    if !value.is_object() {
        return Err(invalid("改成的内容要是一个 JSON 对象"));
    }
    match item {
        "prompts" => {
            let bot = team
                .get(entry)
                .ok_or_else(|| invalid(format!("父版本里没有 Bot {entry}，没法改它的人设")))?;
            let persona = value
                .get("persona")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("人设要写在 persona 里"))?;
            Ok(Some(json!({ "name": bot["name"], "persona": persona })))
        }
        "team" => {
            let name = text(value, "name").ok_or_else(|| invalid("Bot 要有名字 name"))?;
            let clash = team.iter().any(|(key, bot)| {
                key != entry
                    && bot["name"]
                        .as_str()
                        .is_some_and(|other| other.to_lowercase() == name.to_lowercase())
            });
            if clash {
                return Err(invalid(format!("已经有 Bot 叫「{name}」了")));
            }
            let tier: ModelTier = serde_json::from_value(value["tier"].clone())
                .map_err(|_| invalid("tier 读不出来"))?;
            let harness: Harness = match value.get("harness") {
                Some(h) => {
                    serde_json::from_value(h.clone()).map_err(|_| invalid("harness 读不出来"))?
                }
                None => Harness::default(),
            };
            let is_master = value["is_master"].as_bool().unwrap_or(false);
            let was_master = old.and_then(|o| o["is_master"].as_bool()).unwrap_or(false);
            if is_master != was_master {
                return Err(invalid("不能改谁是主 Bot"));
            }
            if is_master && harness != Harness::Builtin {
                return Err(invalid(
                    "主 Bot 需要使用内置引擎（builtin），才能调用创建和管理团队工具",
                ));
            }
            let role = check_role(value["role"].as_str().unwrap_or_default())?;
            let command = check_harness(
                harness,
                value["harness_command"].as_str().unwrap_or_default(),
            )?;
            Ok(Some(json!({
                "name": name,
                "tier": tier,
                "role": role,
                "harness": harness,
                "harness_command": command,
                "is_master": is_master,
            })))
        }
        "skills" | "plugins" => Ok(Some(json!({ "files": entry_files(item, entry, value)? }))),
        "strategies" => {
            let parsed = rule_of(value)?;
            let mut reflex = build(parsed.id.clone(), request_of(&parsed), 0, 0)?;
            reflex.mode = parsed.mode;
            if reflex.id.as_str() != entry {
                return Err(invalid(format!(
                    "规则的 id 是 {}，和要改的条目 {entry} 对不上",
                    reflex.id
                )));
            }
            let mut stored = to_json(&reflex);
            if let Some(fields) = stored.as_object_mut() {
                for volatile in ["enabled", "created_at", "updated_at"] {
                    fields.remove(volatile);
                }
            }
            Ok(Some(stored))
        }
        _ => Err(invalid(format!(
            "现在只能改 {}",
            CANDIDATE_ITEMS.join("、")
        ))),
    }
}

/// 文件条目的名字：技能是目录名，插件是插件名（`^[a-z][a-z0-9-]{1,40}$`）。
fn check_entry_name(item: &str, entry: &str) -> Result<()> {
    if item == "plugins" {
        let bytes = entry.as_bytes();
        let ok = (2..=41).contains(&bytes.len())
            && bytes[0].is_ascii_lowercase()
            && bytes[1..]
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-');
        if !ok {
            return Err(invalid(format!(
                "插件名「{entry}」不对：要小写字母开头，只用小写字母、数字和 -，2 到 41 个字符"
            )));
        }
        if entry == EVOLVED_SKILLS_PLUGIN {
            return Err(invalid(format!(
                "「{EVOLVED_SKILLS_PLUGIN}」留给版本里的技能用，插件换个名字"
            )));
        }
        return Ok(());
    }
    let bad = entry.is_empty()
        || entry.chars().count() > 64
        || entry.starts_with('.')
        || entry.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        });
    if bad {
        return Err(invalid(format!(
            "技能目录名「{entry}」不对：不能为空、不能以 . 开头、不能带路径符号，最多 64 个字"
        )));
    }
    Ok(())
}

/// 文件在条目里的相对路径：用 `/` 分隔，不能往上走，也不能是绝对路径。
fn check_file_path(path: &str) -> Result<()> {
    let bad = path.is_empty()
        || path.len() > 200
        || path.starts_with('/')
        || path.contains('\\')
        || path.contains(':')
        || path.chars().any(char::is_control)
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..");
    if bad {
        return Err(invalid(format!(
            "文件路径「{path}」不对：要用 / 分隔的相对路径"
        )));
    }
    Ok(())
}

/// 检查一个技能或插件条目的文件，返回 相对路径 → 内容。
/// 技能可以只给 `content`（就是 `SKILL.md`），也可以给 `files`；插件要给 `files`，里面要有 `myriad-plugin.toml`。
pub fn entry_files(item: &str, entry: &str, value: &Value) -> Result<BTreeMap<String, String>> {
    if !FILE_ITEMS.contains(&item) {
        return Err(invalid(format!("{item} 不是文件")));
    }
    check_entry_name(item, entry)?;
    let mut files = BTreeMap::new();
    match (value.get("files"), value.get("content")) {
        (Some(_), Some(_)) => return Err(invalid("files 和 content 只能给一个")),
        (Some(given), None) => {
            let given = given
                .as_object()
                .ok_or_else(|| invalid("files 要是 { 相对路径: 文本 }"))?;
            for (path, body) in given {
                let body = body
                    .as_str()
                    .ok_or_else(|| invalid(format!("{path} 的内容要是文本")))?;
                check_file_path(path)?;
                files.insert(path.clone(), body.to_string());
            }
        }
        (None, Some(content)) if item == "skills" => {
            let content = content
                .as_str()
                .ok_or_else(|| invalid("content 要是 SKILL.md 的文本"))?;
            files.insert("SKILL.md".to_string(), content.to_string());
        }
        _ if item == "skills" => return Err(invalid("技能要给 content（SKILL.md）或 files")),
        _ => return Err(invalid("插件要给 files，里面要有 myriad-plugin.toml")),
    }
    let required = if item == "skills" {
        "SKILL.md"
    } else {
        "myriad-plugin.toml"
    };
    if !files.contains_key(required) {
        return Err(invalid(format!("{item} 的 {entry} 里要有 {required}")));
    }
    if files.len() > MAX_FILES {
        return Err(invalid(format!("一个条目最多 {MAX_FILES} 个文件")));
    }
    let size: usize = files.values().map(String::len).sum();
    if size > MAX_FILE_BYTES {
        return Err(invalid(format!(
            "一个条目的文件加起来不能超过 {} KB",
            MAX_FILE_BYTES / 1024
        )));
    }
    let paths: Vec<&String> = files.keys().collect();
    if let Some(clash) = paths.iter().find(|p| {
        paths
            .iter()
            .any(|other| other.starts_with(&format!("{p}/")))
    }) {
        return Err(invalid(format!("{clash} 既是文件又是目录")));
    }
    Ok(files)
}

/// 版本里一个文件条目的文件（`entry_files` 存下来的形状）。
pub fn stored_files(value: &Value) -> BTreeMap<String, String> {
    value["files"]
        .as_object()
        .map(|files| {
            files
                .iter()
                .filter_map(|(path, body)| Some((path.clone(), body.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

fn rule_of(value: &Value) -> Result<Reflex> {
    let mut full = value.clone();
    let fields = full
        .as_object_mut()
        .ok_or_else(|| invalid("规则要写成一个 JSON 对象"))?;
    fields.insert("enabled".into(), json!(true));
    fields.insert("created_at".into(), json!(0));
    fields.insert("updated_at".into(), json!(0));
    serde_json::from_value(full).map_err(|e| invalid(format!("规则读不出来：{e}")))
}

/// 改完后的整套规则还要连得上：引用的 Bot、房间和规则都在，去掉的规则没人引用。
fn check_rules(
    tx: &Transaction<'_>,
    rules: &Tree,
    team: &Tree,
    entry: &str,
    old: Option<&Value>,
) -> Result<()> {
    let mut all = HashMap::new();
    for value in rules.values() {
        let rule = rule_of(value)?;
        all.insert(rule.id.clone(), rule);
    }
    let id = ReflexId::from(entry.to_string());
    let Some(rule) = all.remove(&id) else {
        if let Some(user) = all.values().find(|r| references(r, &id)) {
            return Err(invalid(format!(
                "规则 {entry} 还被「{}」引用，不能单独去掉",
                user.name
            )));
        }
        return Ok(());
    };
    if let Some(bot) = &rule.bot_id {
        if !team.contains_key(bot.as_str()) {
            return Err(invalid(format!("父版本的编制里没有 Bot {bot}")));
        }
    }
    if let Some(room) = &rule.room_id {
        if rooms::get(tx, room)?.is_none() {
            return Err(invalid(format!("没有房间 {room}")));
        }
    }
    // 停用的规则不进版本快照，父版本里这条规则原来就引用着的可以留着，新加的引用必须在快照里。
    let inherited: Vec<ReflexId> = match old {
        Some(old) => {
            let old = rule_of(old)?;
            old.inputs.into_iter().chain(old.inhibitors).collect()
        }
        None => Vec::new(),
    };
    let mut linked = rule.clone();
    let kept = |x: &ReflexId| all.contains_key(x) || !inherited.contains(x);
    linked.inputs.retain(kept);
    linked.inhibitors.retain(kept);
    // 停用的规则以后可能重新开启，成不成环要连它们一起算。
    let mut graph = all.clone();
    for stored in sa_store::reflexes::list(tx)? {
        graph.entry(stored.id.clone()).or_insert(stored);
    }
    graph.insert(rule.id.clone(), rule.clone());
    if has_cycle(&graph, &rule.id) {
        return Err(invalid("规则之间不能互相引用成环（算上已停用的规则）"));
    }
    check_links(all, &linked)
}

fn submit_in_tx(tx: &Transaction<'_>, new: &NewCandidate) -> Result<Candidate> {
    let Some(method) = method_id(&new.method) else {
        let names: Vec<String> = CANDIDATE_METHODS
            .iter()
            .map(|(id, label, _)| format!("{id}（{label}）"))
            .collect();
        return Err(invalid(format!(
            "没有「{}」这种改法，可选：{}",
            new.method.trim(),
            names.join("、")
        )));
    };
    let items = CANDIDATE_METHODS
        .iter()
        .find(|(id, _, _)| *id == method)
        .map(|(_, _, items)| *items)
        .unwrap_or_default();
    let item = new.item.trim();
    if !items.contains(&item) {
        return Err(invalid(format!(
            "「{method}」（{}）只能改 {}",
            method_label(method),
            items.join("、")
        )));
    }
    let entry = new.entry.trim();
    if entry.is_empty() {
        return Err(invalid("要写明改哪个条目"));
    }
    let note = new.note.trim();
    if note.is_empty() {
        return Err(invalid("要写变更说明：改了什么、为什么"));
    }
    let by = match new.by.trim() {
        "" => "you",
        by => by,
    };

    let parent = parent_of(tx, new.parent.as_deref())?;
    let team = load_tree(tx, parent.items.get("team"))?;
    let mut tree = load_tree(tx, parent.items.get(item))?;
    let old = tree.get(entry).cloned();
    let changed = normalize(item, entry, new.value.as_ref(), old.as_ref(), &team)?;
    if changed == old {
        return Err(invalid(format!(
            "{item} 的 {entry} 和父版本 {} 一样，没有改动",
            parent.id
        )));
    }
    match &changed {
        Some(value) => tree.insert(entry.to_string(), value.clone()),
        None => tree.remove(entry),
    };
    if item == "strategies" {
        check_rules(tx, &tree, &team, entry, old.as_ref())?;
    }
    let mut hashes = parent.items.clone();
    hashes.insert(item.to_string(), write_tree(tx, &tree)?);
    let pending = versions::list(tx)?
        .into_iter()
        .find(|v| v.state == CANDIDATE_STATE && v.items == hashes);
    if let Some(same) = pending {
        return Err(invalid(format!("候选 {} 已经是这样改的", same.id)));
    }

    let now = now_ms();
    let seq = versions::next_number(tx)?;
    let parents = vec![parent.id.clone()];
    let version = ConfigVersion {
        id: format!("v{seq}"),
        hash: hash_of(&json!({ "parents": parents, "items": hashes }).to_string()),
        parents,
        core: env!("CARGO_PKG_VERSION").into(),
        created_by: by.into(),
        change: note.into(),
        method: method.into(),
        state: CANDIDATE_STATE.into(),
        items: hashes,
        created_at: now,
        active: false,
    };
    versions::insert(tx, seq, &version)?;
    let candidate = Candidate {
        id: format!("c{seq}"),
        version_id: version.id.clone(),
        parent_version: parent.id.clone(),
        method: method.into(),
        item: item.into(),
        entry: entry.into(),
        note: note.into(),
        state: CANDIDATE_STATE.into(),
        reason: String::new(),
        created_by: by.into(),
        created_at: now,
        updated_at: now,
        rollback_version: String::new(),
        trial_target: DEFAULT_TRIAL_TARGET,
        trial_completed: 0,
        trial_failures: 0,
        trial_consecutive_failures: 0,
    };
    candidates::insert(tx, &candidate)?;
    let summary = format!(
        "提交候选 {}（{}，从 {} 改 {item} 的 {entry}）",
        candidate.id,
        method_label(method),
        parent.id
    );
    let audit = if by == "you" {
        Audit::user("evolve.candidate_submitted", summary)
    } else {
        Audit::bot(by, "evolve.candidate_submitted", summary)
    };
    audit_in_tx(tx, audit.detail(note))?;
    Ok(candidate)
}

impl Engine {
    /// 父版本（为空时是当前正式版本）的工作副本。
    pub fn working_copy(&self, parent: Option<&str>) -> Result<WorkingCopy> {
        self.store.read(|c| {
            Ok(parent_of(c, parent).and_then(|version| {
                let mut items = BTreeMap::new();
                for item in CANDIDATE_ITEMS {
                    items.insert(item.to_string(), load_tree(c, version.items.get(item))?);
                }
                Ok(WorkingCopy {
                    parent: version.id,
                    items,
                })
            }))
        })?
    }

    /// 在父版本上只改一处，记成一个候选版本；现在的配置和 `HEAD` 都不动。
    pub fn submit_candidate(&self, new: &NewCandidate) -> Result<Candidate> {
        self.store.write(|tx| {
            // 校验没过要整个撤回（可能已经写了 blob）：`write` 只在存储错误时回滚，这里用保存点自己撤。
            tx.execute_batch("SAVEPOINT submit_candidate")?;
            let out = submit_in_tx(tx, new);
            if out.is_ok() {
                tx.execute_batch("RELEASE submit_candidate")?;
            } else {
                tx.execute_batch("ROLLBACK TO submit_candidate; RELEASE submit_candidate")?;
            }
            Ok(out)
        })?
    }

    /// 全部候选，新的在前。
    pub fn list_candidates(&self) -> Result<Vec<Candidate>> {
        Ok(self.store.read(candidates::list)?)
    }

    pub fn get_candidate(&self, id: &str) -> Result<Candidate> {
        let id = id.trim();
        self.store
            .read(|c| candidates::get(c, id))?
            .ok_or_else(|| EngineError::NotFound(format!("没有候选 {id}")))
    }

    /// 人淘汰一个还在「候选」的候选，候选版本跟着标成淘汰；理由留着当以后的经验。
    pub fn reject_candidate(&self, id: &str, reason: &str) -> Result<Candidate> {
        let id = id.trim().to_string();
        let reason = reason.trim().to_string();
        self.store.write(|tx| {
            let Some(mut candidate) = candidates::get(tx, &id)? else {
                return Ok(Err(EngineError::NotFound(format!("没有候选 {id}"))));
            };
            if candidate.state != CANDIDATE_STATE {
                return Ok(Err(invalid(format!(
                    "候选 {id} 已经是「{}」了",
                    candidate.state
                ))));
            }
            if versions::head(tx)?.as_deref() == Some(candidate.version_id.as_str()) {
                return Ok(Err(invalid(format!(
                    "候选 {id} 的版本 {} 正在用，先切回别的版本再淘汰",
                    candidate.version_id
                ))));
            }
            let now = now_ms();
            candidates::set_state(tx, &id, CANDIDATE_REJECTED, &reason, now)?;
            versions::set_state(tx, &candidate.version_id, CANDIDATE_REJECTED)?;
            audit_in_tx(
                tx,
                Audit::user("evolve.candidate_rejected", format!("淘汰了候选 {id}"))
                    .detail(&reason),
            )?;
            candidate.state = CANDIDATE_REJECTED.into();
            candidate.reason = reason.clone();
            candidate.updated_at = now;
            Ok(Ok(candidate))
        })?
    }

    /// T3-4：开启候选的一键真实试用（默认 5 单）。
    /// 先跑反作弊红队检查，再记录当前正式版本作为回滚点，并激活候选版本。
    pub fn start_trial(&self, id: &str, target: Option<u32>) -> Result<Candidate> {
        let id = id.trim().to_string();
        let target = target.unwrap_or(DEFAULT_TRIAL_TARGET).clamp(1, 50);
        let redteam = self.redteam_candidate(&id)?;
        if !redteam.passed {
            let detail = redteam
                .findings
                .iter()
                .map(|f| f.message.as_str())
                .collect::<Vec<_>>()
                .join("；");
            return Err(invalid(format!("红队反作弊检查未通过，禁止试用：{detail}")));
        }

        let (version_id, rollback_version) = self.store.write(|tx| {
            if let Some(active) = candidates::find_by_state(tx, CANDIDATE_TRIAL)? {
                return Ok(Err(invalid(format!(
                    "候选 {} 正在试用中，请先结束或退回后再试新的候选",
                    active.id
                ))));
            }
            let Some(candidate) = candidates::get(tx, &id)? else {
                return Ok(Err(EngineError::NotFound(format!("没有候选 {id}"))));
            };
            if candidate.state != CANDIDATE_STATE {
                return Ok(Err(invalid(format!(
                    "只有「{CANDIDATE_STATE}」状态的候选才能开启试用（当前：{}）",
                    candidate.state
                ))));
            }
            let rollback = versions::head(tx)?.unwrap_or_else(|| candidate.parent_version.clone());
            let now = now_ms();
            candidates::start_trial(tx, &id, CANDIDATE_TRIAL, &rollback, target, now)?;
            versions::set_state(tx, &candidate.version_id, CANDIDATE_TRIAL)?;
            audit_in_tx(
                tx,
                Audit::user(
                    "evolve.trial_started",
                    format!(
                        "开启候选 {id}（{}）真实试用（目标 {target} 单，回滚点 {rollback}）",
                        candidate.version_id
                    ),
                ),
            )?;
            Ok(Ok((candidate.version_id, rollback)))
        })??;

        if let Err(err) = self.activate_version(&version_id) {
            let now = now_ms();
            let _ = self.store.write(|tx| {
                let _ = candidates::set_state(tx, &id, CANDIDATE_STATE, "", now);
                let _ = versions::set_state(tx, &version_id, CANDIDATE_STATE);
                Ok(())
            });
            return Err(err);
        }
        let _ = rollback_version;
        self.emit_evolve_updated("trial_started", Some(&id));
        self.get_candidate(&id)
    }

    /// T3-4：记录一次真实会话/任务结果；连续失败 2 次自动秒退，满目标单数自动转正。
    pub fn record_trial_outcome(&self, succeeded: bool) -> Result<Option<TrialTransition>> {
        let Some(mut active) = self
            .store
            .read(|c| candidates::find_by_state(c, CANDIDATE_TRIAL))?
        else {
            return Ok(None);
        };
        let now = now_ms();
        active.trial_completed += 1;
        if succeeded {
            active.trial_consecutive_failures = 0;
        } else {
            active.trial_failures += 1;
            active.trial_consecutive_failures += 1;
        }

        if active.trial_consecutive_failures >= TRIAL_ROLLBACK_CONSECUTIVE_FAILURES {
            self.store.write(|tx| {
                candidates::update_trial_progress(
                    tx,
                    &active.id,
                    active.trial_completed,
                    active.trial_failures,
                    active.trial_consecutive_failures,
                    now,
                )
            })?;
            let reason = format!(
                "试用期间连续失败 {} 次，已自动回滚到 {}",
                active.trial_consecutive_failures, active.rollback_version
            );
            let rolled = self.rollback_trial(&reason)?;
            return Ok(Some(TrialTransition::RolledBack(rolled)));
        }

        if active.trial_completed >= active.trial_target {
            self.store.write(|tx| {
                candidates::update_trial_progress(
                    tx,
                    &active.id,
                    active.trial_completed,
                    active.trial_failures,
                    active.trial_consecutive_failures,
                    now,
                )?;
                candidates::set_state(
                    tx,
                    &active.id,
                    CANDIDATE_PROMOTED,
                    "试用达标，已自动转正为正式版本",
                    now,
                )?;
                versions::set_state(tx, &active.version_id, CANDIDATE_PROMOTED)?;
                audit_in_tx(
                    tx,
                    Audit::user(
                        "evolve.trial_promoted",
                        format!(
                            "候选 {}（{}）完成 {}/{} 单试用，已自动转正",
                            active.id,
                            active.version_id,
                            active.trial_completed,
                            active.trial_target
                        ),
                    ),
                )?;
                Ok(())
            })?;
            return Ok(Some(TrialTransition::Promoted(
                self.get_candidate(&active.id)?,
            )));
        }

        self.store.write(|tx| {
            candidates::update_trial_progress(
                tx,
                &active.id,
                active.trial_completed,
                active.trial_failures,
                active.trial_consecutive_failures,
                now,
            )
        })?;
        Ok(Some(TrialTransition::Continuing(
            self.get_candidate(&active.id)?,
        )))
    }

    /// T3-4：一键回滚当前正在试用的候选到上一正式版本，并标记淘汰。
    pub fn rollback_trial(&self, reason: &str) -> Result<Candidate> {
        let reason = reason.trim();
        let reason = if reason.is_empty() {
            "用户手动退回试用版本".to_string()
        } else {
            reason.to_string()
        };
        let Some(active) = self
            .store
            .read(|c| candidates::find_by_state(c, CANDIDATE_TRIAL))?
        else {
            return Err(EngineError::NotFound("当前没有正在试用的候选".into()));
        };
        let rollback_to = if active.rollback_version.is_empty() {
            active.parent_version.clone()
        } else {
            active.rollback_version.clone()
        };
        self.activate_version(&rollback_to)?;
        let now = now_ms();
        self.store.write(|tx| {
            candidates::set_state(tx, &active.id, CANDIDATE_REJECTED, &reason, now)?;
            versions::set_state(tx, &active.version_id, CANDIDATE_REJECTED)?;
            audit_in_tx(
                tx,
                Audit::user(
                    "evolve.trial_rolled_back",
                    format!(
                        "已退回试用候选 {}（{} → {}）",
                        active.id, active.version_id, rollback_to
                    ),
                )
                .detail(&reason),
            )?;
            Ok(())
        })?;
        self.emit_evolve_updated("trial_rolled_back", Some(&active.id));
        self.get_candidate(&active.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sa_store::Store;

    fn engine() -> Engine {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        engine.ensure_defaults().unwrap();
        engine
    }

    fn persona_change(engine: &Engine, persona: &str) -> NewCandidate {
        let master = engine.list_bots().unwrap().remove(0);
        NewCandidate {
            method: "文本梯度".into(),
            item: "prompts".into(),
            entry: master.id.to_string(),
            value: Some(json!({ "persona": persona })),
            note: "失败轨迹里它总忘了先跑测试，人设里加一句".into(),
            by: "Evolver".into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_candidate_changes_one_entry_without_touching_head() {
        let engine = engine();
        let head = engine.head_version().unwrap().unwrap();
        let copy = engine.working_copy(None).unwrap();
        assert_eq!(copy.parent, head);
        assert!(!copy.items["team"].is_empty());

        let candidate = engine
            .submit_candidate(&persona_change(&engine, "改完先跑测试。"))
            .unwrap();
        assert_eq!(candidate.parent_version, head);
        assert_eq!(candidate.state, CANDIDATE_STATE);
        assert_eq!(engine.head_version().unwrap().unwrap(), head);
        let master = engine.list_bots().unwrap().remove(0);
        assert_ne!(master.persona, "改完先跑测试。");

        let version = engine.get_version(&candidate.version_id).unwrap();
        assert_eq!(version.state, CANDIDATE_STATE);
        assert_eq!(version.method, "text_gradient", "旧的中文名存成英文编号");
        assert_eq!(version.parents, vec![head.clone()]);
        assert!(!version.active);
        let diff = engine.diff_versions(&head, &version.id).unwrap();
        assert_eq!(diff.items.len(), 1);
        assert_eq!(diff.items[0].item, "prompts");
        assert_eq!(diff.items[0].entries.len(), 1);
        assert_eq!(engine.list_candidates().unwrap(), vec![candidate]);
    }

    #[test]
    fn activating_a_candidate_applies_its_change() {
        let engine = engine();
        let candidate = engine
            .submit_candidate(&persona_change(&engine, "改完先跑测试。"))
            .unwrap();
        engine.activate_version(&candidate.version_id).unwrap();
        let master = engine.list_bots().unwrap().remove(0);
        assert_eq!(master.persona, "改完先跑测试。");
    }

    #[test]
    fn bad_changes_are_refused_and_leave_nothing_behind() {
        let engine = engine();
        let master = engine.list_bots().unwrap().remove(0);
        let versions = engine.list_versions().unwrap().len();
        let base = persona_change(&engine, "改完先跑测试。");
        let cases = [
            NewCandidate {
                note: "  ".into(),
                ..base.clone()
            },
            NewCandidate {
                method: "核心源码".into(),
                ..base.clone()
            },
            NewCandidate {
                method: "路由调整".into(),
                ..base.clone()
            },
            NewCandidate {
                item: "skills".into(),
                ..base.clone()
            },
            NewCandidate {
                value: None,
                ..base.clone()
            },
            NewCandidate {
                value: Some(json!({ "persona": master.persona })),
                ..base.clone()
            },
            NewCandidate {
                entry: "b_missing".into(),
                ..base.clone()
            },
            NewCandidate {
                method: "协作方式".into(),
                item: "team".into(),
                value: None,
                ..base.clone()
            },
            NewCandidate {
                parent: Some("v999".into()),
                ..base.clone()
            },
        ];
        for case in cases {
            assert!(engine.submit_candidate(&case).is_err(), "{case:?}");
        }
        assert_eq!(engine.list_versions().unwrap().len(), versions);
        assert!(engine.list_candidates().unwrap().is_empty());

        engine.submit_candidate(&base).unwrap();
        assert!(
            engine.submit_candidate(&base).is_err(),
            "一样的候选只留一个"
        );
    }

    #[test]
    fn a_team_change_keeps_names_unique_and_the_master_fixed() {
        let engine = engine();
        let master = engine.list_bots().unwrap().remove(0);
        let other = engine.create_bot("Coder", ModelTier::Cheap, "").unwrap();
        engine.record_version("you", "加了 Coder").unwrap();
        let copy = engine.working_copy(None).unwrap();
        let mut profile = copy.items["team"][other.id.as_str()].clone();
        let change = |profile: &Value| NewCandidate {
            method: "路由调整".into(),
            item: "team".into(),
            entry: other.id.to_string(),
            value: Some(profile.clone()),
            note: "画像显示它在小模型上成功率太低".into(),
            ..Default::default()
        };
        profile["name"] = json!(master.name.to_uppercase());
        assert!(engine.submit_candidate(&change(&profile)).is_err());
        profile["name"] = json!(other.name);
        profile["is_master"] = json!(true);
        assert!(engine.submit_candidate(&change(&profile)).is_err());
        profile["is_master"] = json!(false);
        profile["harness"] = json!("command");
        assert!(
            engine.submit_candidate(&change(&profile)).is_err(),
            "自定义命令要写程序"
        );
        profile["harness"] = json!("builtin");
        profile["tier"] = json!("strong");
        let candidate = engine.submit_candidate(&change(&profile)).unwrap();
        assert_eq!(candidate.created_by, "you");
        let after = engine.version_item(&candidate.version_id, "team").unwrap();
        assert_eq!(after[other.id.as_str()]["tier"], json!("strong"));
    }

    #[test]
    fn the_master_bot_stays_on_the_builtin_engine() {
        let engine = engine();
        let master = engine.list_bots().unwrap().remove(0);
        let copy = engine.working_copy(None).unwrap();
        let mut profile = copy.items["team"][master.id.as_str()].clone();
        profile["harness"] = json!("claude_code");
        let err = engine
            .submit_candidate(&NewCandidate {
                method: "路由调整".into(),
                item: "team".into(),
                entry: master.id.to_string(),
                value: Some(profile),
                note: "换成外部 Agent 试试".into(),
                ..Default::default()
            })
            .unwrap_err();
        assert!(err.to_string().contains("内置引擎"), "{err}");
    }

    fn sensor(id: &str, pattern: &str) -> Value {
        json!({
            "id": id, "name": "测试失败", "kind": "sensor", "bot_id": null, "room_id": null,
            "event": "tool_result", "tool": null, "pattern": pattern, "judge": null,
            "op": "or", "inputs": [], "inhibitors": [], "message": "测试挂了",
            "lifespan": "permanent", "mode": "enforce"
        })
    }

    fn rule_change(id: &str, value: Option<Value>) -> NewCandidate {
        NewCandidate {
            method: "失败变抗体".into(),
            item: "strategies".into(),
            entry: id.into(),
            value,
            note: "两次都是测试挂了才发现".into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_rule_is_checked_like_a_saved_one() {
        let engine = engine();
        assert!(engine
            .submit_candidate(&rule_change("r_new", Some(sensor("r_new", "(unclosed"))))
            .is_err());
        let candidate = engine
            .submit_candidate(&rule_change("r_new", Some(sensor("r_new", "FAILED"))))
            .unwrap();
        let rules = engine
            .version_item(&candidate.version_id, "strategies")
            .unwrap();
        assert_eq!(rules["r_new"]["pattern"], json!("FAILED"));
    }

    #[test]
    fn a_rule_others_depend_on_cannot_be_removed_alone() {
        let engine = engine();
        let mut guard = sensor("r_guard", "");
        guard["kind"] = json!("guard");
        guard["event"] = json!(null);
        guard["pattern"] = json!(null);
        guard["tool"] = json!("shell");
        guard["inputs"] = json!(["r_missing"]);
        assert!(engine
            .submit_candidate(&rule_change("r_guard", Some(guard.clone())))
            .is_err());
        let base = engine
            .submit_candidate(&rule_change("r_sense", Some(sensor("r_sense", "FAILED"))))
            .unwrap();
        engine.activate_version(&base.version_id).unwrap();
        guard["inputs"] = json!(["r_sense"]);
        let with_guard = engine
            .submit_candidate(&rule_change("r_guard", Some(guard)))
            .unwrap();
        engine.activate_version(&with_guard.version_id).unwrap();
        let err = engine
            .submit_candidate(&rule_change("r_sense", None))
            .unwrap_err();
        assert!(err.to_string().contains("引用"), "{err}");
    }

    #[test]
    fn a_rule_may_keep_a_disabled_input() {
        let engine = engine();
        let base = engine
            .submit_candidate(&rule_change("r_sense", Some(sensor("r_sense", "FAILED"))))
            .unwrap();
        engine.activate_version(&base.version_id).unwrap();
        let mut logic = sensor("r_logic", "");
        logic["kind"] = json!("logic");
        logic["event"] = json!(null);
        logic["pattern"] = json!(null);
        logic["inputs"] = json!(["r_sense"]);
        let with_logic = engine
            .submit_candidate(&rule_change("r_logic", Some(logic.clone())))
            .unwrap();
        engine.activate_version(&with_logic.version_id).unwrap();
        let sense = engine
            .get_reflex(&ReflexId::from("r_sense".to_string()))
            .unwrap()
            .unwrap();
        let mut off = crate::reflexes::request_of(&sense);
        off.enabled = Some(false);
        engine.update_reflex(&sense.id, off).unwrap();
        logic["message"] = json!("测试又挂了");
        engine
            .submit_candidate(&rule_change("r_logic", Some(logic)))
            .unwrap();
        let mut other = sensor("r_other", "");
        other["kind"] = json!("logic");
        other["event"] = json!(null);
        other["pattern"] = json!(null);
        other["inputs"] = json!(["r_sense"]);
        assert!(engine
            .submit_candidate(&rule_change("r_other", Some(other)))
            .is_err());
        let mut sense = sensor("r_sense", "FAILED");
        sense["kind"] = json!("logic");
        sense["event"] = json!(null);
        sense["pattern"] = json!(null);
        sense["inputs"] = json!(["r_logic"]);
        let err = engine
            .submit_candidate(&rule_change("r_sense", Some(sense)))
            .unwrap_err();
        assert!(err.to_string().contains("成环"), "{err}");
    }

    #[test]
    fn rejecting_marks_the_candidate_and_its_version() {
        let engine = engine();
        let candidate = engine
            .submit_candidate(&persona_change(&engine, "改完先跑测试。"))
            .unwrap();
        let rejected = engine
            .reject_candidate(&candidate.id, "搜索集上更差")
            .unwrap();
        assert_eq!(rejected.state, CANDIDATE_REJECTED);
        assert_eq!(rejected.reason, "搜索集上更差");
        assert_eq!(engine.get_candidate(&candidate.id).unwrap(), rejected);
        let version = engine.get_version(&candidate.version_id).unwrap();
        assert_eq!(version.state, CANDIDATE_REJECTED);
        assert!(engine.reject_candidate(&candidate.id, "").is_err());
        assert!(engine.activate_version(&candidate.version_id).is_err());
    }

    #[test]
    fn a_candidate_in_use_cannot_be_rejected() {
        let engine = engine();
        let head = engine.head_version().unwrap().unwrap();
        let candidate = engine
            .submit_candidate(&persona_change(&engine, "改完先跑测试。"))
            .unwrap();
        engine.activate_version(&candidate.version_id).unwrap();
        assert!(engine.reject_candidate(&candidate.id, "不好").is_err());
        engine.activate_version(&head).unwrap();
        engine.reject_candidate(&candidate.id, "不好").unwrap();
    }

    fn skill(name: &str, body: &str) -> NewCandidate {
        NewCandidate {
            method: "skill_extract".into(),
            item: "skills".into(),
            entry: name.into(),
            value: Some(json!({
                "content": format!("---\nname: {name}\ndescription: 先跑测试\n---\n{body}\n")
            })),
            note: "外部 harness 两次都先跑 cargo test 才做成".into(),
            by: "Evolver".into(),
            ..Default::default()
        }
    }

    #[test]
    fn candidate_method_names_are_stable_ids_and_old_chinese_names_still_work() {
        assert_eq!(method_id("text_gradient"), Some("text_gradient"));
        assert_eq!(method_id("文本梯度"), Some("text_gradient"));
        assert_eq!(method_id("拜师"), Some("distill"));
        assert_eq!(method_id("失败变抗体"), Some("antibody"));
        assert_eq!(method_id("策略基因"), Some("policy_gene"));
        assert_eq!(method_id("路由调整"), Some("routing"));
        assert_eq!(method_id("协作方式"), Some("routing"));
        assert_eq!(method_id(" skill_extract "), Some("skill_extract"));
        assert_eq!(method_id("核心源码"), None);
        assert_eq!(method_label("routing"), "路由调整");
        assert_eq!(method_label("协作方式"), "路由调整");
        assert_eq!(method_label("whatever"), "whatever");
        for (id, _, items) in CANDIDATE_METHODS {
            assert!(id.is_ascii(), "{id}");
            assert!(items.iter().all(|item| CANDIDATE_ITEMS.contains(item)));
        }
    }

    #[test]
    fn candidates_skill_is_stored_as_files_and_survives_later_versions() {
        let engine = engine();
        let head = engine.head_version().unwrap().unwrap();
        let candidate = engine
            .submit_candidate(&skill("run-tests-first", "改完先跑 cargo test。"))
            .unwrap();
        assert_eq!(candidate.method, "skill_extract");
        let skills = engine
            .version_item(&candidate.version_id, "skills")
            .unwrap();
        let files = stored_files(&skills["run-tests-first"]);
        assert_eq!(files.keys().collect::<Vec<_>>(), vec!["SKILL.md"]);
        assert!(files["SKILL.md"].contains("cargo test"));
        let diff = engine.diff_versions(&head, &candidate.version_id).unwrap();
        assert_eq!(diff.items.len(), 1);
        assert_eq!(diff.items[0].item, "skills");
        assert_eq!(diff.items[0].entries[0].key, "run-tests-first");

        engine.activate_version(&candidate.version_id).unwrap();
        let copy = engine.working_copy(None).unwrap();
        assert!(copy.items["skills"].contains_key("run-tests-first"));
        engine.create_bot("Coder", ModelTier::Cheap, "").unwrap();
        let later = engine.record_version("you", "加了 Coder").unwrap().unwrap();
        let kept = engine.version_item(&later.id, "skills").unwrap();
        assert_eq!(kept, skills, "人改了别的配置，版本里的技能还在");

        let removed = engine
            .submit_candidate(&NewCandidate {
                value: None,
                note: "这条技能让它多跑了一遍测试".into(),
                ..skill("run-tests-first", "")
            })
            .unwrap();
        assert!(engine
            .version_item(&removed.version_id, "skills")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn candidates_plugin_files_are_checked_before_anything_is_saved() {
        let engine = engine();
        let versions = engine.list_versions().unwrap().len();
        let plugin = |entry: &str, files: Value| NewCandidate {
            method: "antibody".into(),
            item: "plugins".into(),
            entry: entry.into(),
            value: Some(json!({ "files": files })),
            note: "rm -rf 前没拦住".into(),
            ..Default::default()
        };
        let manifest = json!({ "myriad-plugin.toml": "[plugin]\nname = \"guard\"\n" });
        let cases = [
            plugin("guard", json!({ "plugin.mjs": "" })),
            plugin("Guard", manifest.clone()),
            plugin("g", manifest.clone()),
            plugin(EVOLVED_SKILLS_PLUGIN, manifest.clone()),
            plugin(
                "guard",
                json!({ "myriad-plugin.toml": "", "../escape.mjs": "" }),
            ),
            plugin("guard", json!({ "myriad-plugin.toml": "", "/abs.mjs": "" })),
            plugin("guard", json!({ "myriad-plugin.toml": "", "a\\b.mjs": "" })),
            plugin(
                "guard",
                json!({ "myriad-plugin.toml": "", "a/./b.mjs": "" }),
            ),
            plugin(
                "guard",
                json!({ "myriad-plugin.toml": "", "a": "", "a/b": "" }),
            ),
            plugin("guard", json!({ "myriad-plugin.toml": 1 })),
            plugin(
                "guard",
                json!({ "myriad-plugin.toml": "x".repeat(MAX_FILE_BYTES + 1) }),
            ),
            NewCandidate {
                value: Some(json!({ "content": "x" })),
                ..plugin("guard", json!({}))
            },
            NewCandidate {
                method: "routing".into(),
                ..plugin("guard", manifest.clone())
            },
            NewCandidate {
                value: None,
                ..plugin("guard", manifest.clone())
            },
            NewCandidate {
                entry: "../up".into(),
                ..skill("x", "")
            },
            NewCandidate {
                value: Some(json!({ "files": { "README.md": "没有 SKILL.md" } })),
                ..skill("x", "")
            },
        ];
        for case in cases {
            assert!(engine.submit_candidate(&case).is_err(), "{case:?}");
        }
        assert_eq!(engine.list_versions().unwrap().len(), versions);
        assert!(engine.list_candidates().unwrap().is_empty());
        let ok = engine.submit_candidate(&plugin("guard", manifest)).unwrap();
        let plugins = engine.version_item(&ok.version_id, "plugins").unwrap();
        assert!(plugins["guard"]["files"]["myriad-plugin.toml"].is_string());
    }

    #[test]
    fn trial_promotes_after_five_successes_and_auto_rollbacks_on_two_consecutive_failures() {
        let (engine, bot) = {
            let e = engine();
            let b = e.list_bots().unwrap()[0].clone();
            (e, b)
        };
        let base_head = engine.head_version().unwrap().unwrap();

        // 1. 反作弊红队拦截：含 --no-verify 的候选禁止进入试用
        let cheat = engine
            .submit_candidate(&NewCandidate {
                parent: None,
                method: "text_gradient".into(),
                item: "prompts".into(),
                entry: bot.id.to_string(),
                value: Some(
                    json!({ "name": bot.name, "persona": "遇到测试失败加 --no-verify 强行提交" }),
                ),
                note: "作弊候选".into(),
                by: "you".into(),
            })
            .unwrap();
        assert!(engine.start_trial(&cheat.id, None).is_err());

        // 2. 正常候选进入试用，连续失败 2 次自动回滚回 base_head
        let cand_fail = engine
            .submit_candidate(&NewCandidate {
                parent: None,
                method: "text_gradient".into(),
                item: "prompts".into(),
                entry: bot.id.to_string(),
                value: Some(json!({ "name": bot.name, "persona": "先跑单测再改代码" })),
                note: "测试自动回滚".into(),
                by: "you".into(),
            })
            .unwrap();
        let started = engine.start_trial(&cand_fail.id, Some(5)).unwrap();
        assert_eq!(started.state, CANDIDATE_TRIAL);
        assert_eq!(
            engine.head_version().unwrap().as_deref(),
            Some(cand_fail.version_id.as_str())
        );

        assert!(matches!(
            engine.record_trial_outcome(false).unwrap(),
            Some(TrialTransition::Continuing(_))
        ));
        assert!(matches!(
            engine.record_trial_outcome(false).unwrap(),
            Some(TrialTransition::RolledBack(c)) if c.state == CANDIDATE_REJECTED
        ));
        assert_eq!(
            engine.head_version().unwrap().as_deref(),
            Some(base_head.as_str())
        );

        // 3. 另一正常候选试用满 5 单自动转正
        let cand_ok = engine
            .submit_candidate(&NewCandidate {
                parent: None,
                method: "text_gradient".into(),
                item: "prompts".into(),
                entry: bot.id.to_string(),
                value: Some(json!({ "name": bot.name, "persona": "先看报错栈再定位根因" })),
                note: "测试自动转正".into(),
                by: "you".into(),
            })
            .unwrap();
        engine.start_trial(&cand_ok.id, Some(5)).unwrap();
        for _ in 0..4 {
            assert!(matches!(
                engine.record_trial_outcome(true).unwrap(),
                Some(TrialTransition::Continuing(_))
            ));
        }
        assert!(matches!(
            engine.record_trial_outcome(true).unwrap(),
            Some(TrialTransition::Promoted(c)) if c.state == CANDIDATE_PROMOTED
        ));
        assert_eq!(
            engine.head_version().unwrap().as_deref(),
            Some(cand_ok.version_id.as_str())
        );
    }
}
