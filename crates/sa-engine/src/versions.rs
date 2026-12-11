//! 配置版本（框架 04 第 3 节）：十项配置按内容寻址存成 blob 和 tree，
//! 每次配置有变化就记一个新版本；切换版本把配置改回那个版本的样子并移动 `HEAD`。
//!
//! 现在实际收进版本的有三项：`prompts`（Bot 的人设）、`team`（Bot 的名字、档位、职务、
//! 由谁干活、是否主控）、`strategies`（反射规则），外加 `source`（核心版本）。
//! 其余几项先是空 tree，等它们有了落在数据库里的配置再收进来。
//! 停用的 Bot 和规则不算在版本里：切到一个版本时，版本里没有的会被停用。

use crate::audit::{audit_in_tx, Audit};
use crate::{now_ms, to_json, Engine, EngineError, Result};
use sa_protocol::{
    Bot, BotId, BotKind, ConfigVersion, EventKind, Reflex, ReflexId, VersionDiff,
    VersionEntryChange, VersionEntryDiff, VersionItemDiff,
};
use sa_store::{bots, events, reflexes, rooms, versions, Transaction};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// 十项配置，顺序固定。
pub const VERSION_ITEMS: [&str; 10] = [
    "prompts",
    "strategies",
    "skills",
    "memory",
    "routing",
    "team",
    "toolset",
    "params",
    "plugins",
    "source",
];

/// 正式版本的状态名。
pub const VERSION_STATE_ACTIVE: &str = "正式";

pub(crate) type Tree = BTreeMap<String, Value>;

pub(crate) fn hash_of(body: &str) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(body.as_bytes())))
}

/// 现在的配置，按十项分好。
fn snapshot(conn: &sa_store::Connection) -> sa_store::Result<BTreeMap<&'static str, Tree>> {
    let mut items: BTreeMap<&'static str, Tree> = VERSION_ITEMS
        .iter()
        .map(|item| (*item, Tree::new()))
        .collect();
    for bot in bots::list(conn)?.into_iter().filter(|bot| bot.enabled) {
        let key = bot.id.to_string();
        items.get_mut("prompts").expect("prompts").insert(
            key.clone(),
            json!({ "name": bot.name, "persona": bot.persona }),
        );
        items.get_mut("team").expect("team").insert(
            key,
            json!({
                "name": bot.name,
                "tier": bot.tier,
                "role": bot.role,
                "harness": bot.harness,
                "harness_command": bot.harness_command,
                "is_master": bot.is_master,
            }),
        );
    }
    for reflex in reflexes::list(conn)?.into_iter().filter(|r| r.enabled) {
        let mut value = to_json(&reflex);
        if let Some(fields) = value.as_object_mut() {
            for volatile in ["enabled", "created_at", "updated_at"] {
                fields.remove(volatile);
            }
        }
        items
            .get_mut("strategies")
            .expect("strategies")
            .insert(reflex.id.to_string(), value);
    }
    items
        .get_mut("source")
        .expect("source")
        .insert("core".into(), json!(env!("CARGO_PKG_VERSION")));
    Ok(items)
}

/// 把每项写成 tree（条目写成 blob），返回 项 → tree 哈希。
fn write_trees(
    tx: &Transaction<'_>,
    items: &BTreeMap<&'static str, Tree>,
) -> sa_store::Result<BTreeMap<String, String>> {
    let mut hashes = BTreeMap::new();
    for (item, tree) in items {
        hashes.insert((*item).to_string(), write_tree(tx, tree)?);
    }
    Ok(hashes)
}

/// 把一项写成 tree（条目写成 blob），返回 tree 哈希。
pub(crate) fn write_tree(tx: &Transaction<'_>, tree: &Tree) -> sa_store::Result<String> {
    let mut entries = Map::new();
    for (name, value) in tree {
        let body = value.to_string();
        let hash = hash_of(&body);
        versions::put_object(tx, &hash, &body)?;
        entries.insert(name.clone(), Value::String(hash));
    }
    let body = Value::Object(entries).to_string();
    let hash = hash_of(&body);
    versions::put_object(tx, &hash, &body)?;
    Ok(hash)
}

pub(crate) fn load_tree(
    conn: &sa_store::Connection,
    hash: Option<&String>,
) -> sa_store::Result<Tree> {
    let Some(hash) = hash else {
        return Ok(Tree::new());
    };
    let corrupt =
        |what: &str| sa_store::StoreError::Corrupt(format!("版本对象 {what} 坏了或不见了"));
    let body = versions::get_object(conn, hash)?.ok_or_else(|| corrupt(hash))?;
    let entries: BTreeMap<String, String> =
        serde_json::from_str(&body).map_err(|_| corrupt(hash))?;
    let mut tree = Tree::new();
    for (name, blob) in entries {
        let body = versions::get_object(conn, &blob)?.ok_or_else(|| corrupt(&blob))?;
        tree.insert(
            name,
            serde_json::from_str(&body).map_err(|_| corrupt(&blob))?,
        );
    }
    Ok(tree)
}

/// 配置和 `HEAD` 不一样时记一个新版本并让它成为 `HEAD`；一样就返回 `None`。
pub(crate) fn record_in_tx(
    tx: &Transaction<'_>,
    by: &str,
    change: &str,
) -> sa_store::Result<Option<ConfigVersion>> {
    let mut items = write_trees(tx, &snapshot(tx)?)?;
    let head = versions::head(tx)?;
    if let Some(current) = head
        .as_deref()
        .map(|h| versions::get(tx, h))
        .transpose()?
        .flatten()
    {
        // 技能和插件只在版本里，现在的数据库里没有：照 HEAD 带过去。
        for item in crate::candidates::FILE_ITEMS {
            if let Some(hash) = current.items.get(item) {
                items.insert(item.to_string(), hash.clone());
            }
        }
        if current.items == items {
            return Ok(None);
        }
    }
    let parents: Vec<String> = head.into_iter().collect();
    let seq = versions::next_number(tx)?;
    let hash = hash_of(&json!({ "parents": parents, "items": items }).to_string());
    let version = ConfigVersion {
        id: format!("v{seq}"),
        hash,
        parents,
        core: env!("CARGO_PKG_VERSION").into(),
        created_by: by.into(),
        change: change.trim().into(),
        method: String::new(),
        state: VERSION_STATE_ACTIVE.into(),
        items,
        created_at: now_ms(),
        active: true,
    };
    versions::insert(tx, seq, &version)?;
    versions::set_head(tx, &version.id)?;
    Ok(Some(version))
}

/// 还没有任何版本、但已经有 Bot 时，把现在的配置记成第一个版本。
pub(crate) fn ensure_baseline(tx: &Transaction<'_>, change: &str) -> sa_store::Result<()> {
    if versions::head(tx)?.is_none() && bots::count(tx)? > 0 {
        record_in_tx(tx, "auto", change)?;
    }
    Ok(())
}

fn label_of(key: &str, value: Option<&Value>) -> String {
    value
        .and_then(|v| v.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| key.to_string())
}

impl Engine {
    /// 配置有变化就记一个新版本（`by`：`you`、`import`、Bot 的名字）。没变化时返回 `None`。
    pub fn record_version(&self, by: &str, change: &str) -> Result<Option<ConfigVersion>> {
        Ok(self.store.write(|tx| record_in_tx(tx, by, change))?)
    }

    /// 全部版本，新的在前；`HEAD` 那个的 `active` 为真。
    pub fn list_versions(&self) -> Result<Vec<ConfigVersion>> {
        Ok(self.store.read(|c| {
            let head = versions::head(c)?;
            let mut all = versions::list(c)?;
            for version in &mut all {
                version.active = head.as_deref() == Some(version.id.as_str());
            }
            Ok(all)
        })?)
    }

    pub fn get_version(&self, id: &str) -> Result<ConfigVersion> {
        let id = id.trim();
        self.store
            .read(|c| {
                let head = versions::head(c)?;
                Ok(versions::get(c, id)?.map(|mut v| {
                    v.active = head.as_deref() == Some(id);
                    v
                }))
            })?
            .ok_or_else(|| EngineError::NotFound(format!("没有版本 {id}")))
    }

    /// 当前正式版本的编号。还没有任何版本时为 `None`。
    pub fn head_version(&self) -> Result<Option<String>> {
        Ok(self.store.read(versions::head)?)
    }

    /// 一个版本里某一项的全部条目。
    pub fn version_item(&self, id: &str, item: &str) -> Result<BTreeMap<String, Value>> {
        let version = self.get_version(id)?;
        if !VERSION_ITEMS.contains(&item) {
            return Err(EngineError::Invalid(format!(
                "没有「{item}」这一项，可选：{}",
                VERSION_ITEMS.join("、")
            )));
        }
        Ok(self.store.read(|c| load_tree(c, version.items.get(item)))?)
    }

    /// 某个版本里的主 Bot（人设、档位、职责都按那个版本），不切换版本、不写数据库。
    /// 那个版本里有好几个主 Bot 时，`prefer` 是其中之一就用它，不然用编号最小的那个。
    pub fn version_master(&self, id: &str, prefer: Option<&BotId>) -> Result<Bot> {
        let version = self.get_version(id)?;
        let (found, existing) = self.store.read(|c| {
            let team = load_tree(c, version.items.get("team"))?;
            let prompts = load_tree(c, version.items.get("prompts"))?;
            let masters: Vec<_> = team
                .iter()
                .filter(|(_, p)| p.get("is_master").and_then(Value::as_bool) == Some(true))
                .collect();
            let found = masters
                .iter()
                .copied()
                .find(|(key, _)| prefer.is_some_and(|p| p.as_str() == key.as_str()))
                .or(masters.first().copied())
                .map(|(key, profile)| {
                    let persona = prompts
                        .get(key)
                        .and_then(|p| p.get("persona"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    (key.clone(), profile.clone(), persona)
                });
            let existing = match &found {
                Some((key, ..)) => bots::get(c, &BotId::from(key.clone()))?,
                None => None,
            };
            Ok((found, existing))
        })?;
        let (key, profile, persona) = found
            .ok_or_else(|| EngineError::NotFound(format!("版本 {} 里没有主 Bot", version.id)))?;
        bot_in_version(&key, &profile, &persona, existing, now_ms())
    }

    /// 从 `from` 到 `to` 逐项比较，只列有变化的项和条目。
    pub fn diff_versions(&self, from: &str, to: &str) -> Result<VersionDiff> {
        let a = self.get_version(from)?;
        let b = self.get_version(to)?;
        let mut items = vec![];
        for item in VERSION_ITEMS {
            let (ha, hb) = (a.items.get(item), b.items.get(item));
            if ha == hb {
                continue;
            }
            let (before, after) = self
                .store
                .read(|c| Ok((load_tree(c, ha)?, load_tree(c, hb)?)))?;
            let mut keys: Vec<&String> = before.keys().chain(after.keys()).collect();
            keys.sort();
            keys.dedup();
            let entries: Vec<VersionEntryDiff> = keys
                .into_iter()
                .filter_map(|key| {
                    let (old, new) = (before.get(key), after.get(key));
                    let change = match (old, new) {
                        (None, Some(_)) => VersionEntryChange::Added,
                        (Some(_), None) => VersionEntryChange::Removed,
                        (Some(x), Some(y)) if x != y => VersionEntryChange::Changed,
                        _ => return None,
                    };
                    Some(VersionEntryDiff {
                        key: key.clone(),
                        label: label_of(key, new.or(old)),
                        change,
                        before: old.cloned(),
                        after: new.cloned(),
                    })
                })
                .collect();
            if !entries.is_empty() {
                items.push(VersionItemDiff {
                    item: item.into(),
                    entries,
                });
            }
        }
        Ok(VersionDiff {
            from: a.id,
            to: b.id,
            items,
        })
    }

    /// 切到一个版本（回滚也用它）：把 Bot 和规则改回那个版本的样子，`HEAD` 指向它，
    /// 发 `version.activated`。正在跑的节点不受影响，下一个节点用这个版本的配置。
    pub fn activate_version(&self, id: &str) -> Result<ConfigVersion> {
        let id = id.trim().to_string();
        let (version, seq) = self.store.write(|tx| {
            let now = now_ms();
            // 中途发现恢复不了（比如重名）要整个撤回：`write` 只在返回存储错误时回滚，这里用保存点自己撤。
            tx.execute_batch("SAVEPOINT activate_version")?;
            let out = activate_in_tx(tx, &id, now);
            if matches!(out, Ok(Ok(_))) {
                tx.execute_batch("RELEASE activate_version")?;
            } else {
                tx.execute_batch("ROLLBACK TO activate_version; RELEASE activate_version")?;
            }
            out
        })??;
        self.publish(seq);
        Ok(version)
    }
}

fn activate_in_tx(
    tx: &Transaction<'_>,
    id: &str,
    now: sa_protocol::Millis,
) -> sa_store::Result<Result<(ConfigVersion, i64)>> {
    let Some(mut version) = versions::get(tx, id)? else {
        return Ok(Err(EngineError::NotFound(format!("没有版本 {id}"))));
    };
    if version.state == crate::CANDIDATE_REJECTED {
        return Ok(Err(EngineError::Invalid(format!(
            "版本 {id} 是淘汰的候选，不能切过去"
        ))));
    }
    // 正在跑的节点不受这次切换影响：切换前的规则存一份给它们用，它们都结束后清掉。
    match sa_store::nodes::oldest_active_start(tx)? {
        Some(oldest) => {
            reflexes::prune_snapshots(tx, oldest)?;
            reflexes::push_snapshot(tx, now, &reflexes::list(tx)?)?;
        }
        None => reflexes::prune_snapshots(tx, now)?,
    }
    let prompts = load_tree(tx, version.items.get("prompts"))?;
    let team = load_tree(tx, version.items.get("team"))?;
    let strategies = load_tree(tx, version.items.get("strategies"))?;
    let mut changed_bots = vec![];
    let mut created_bots = vec![];

    for mut bot in bots::list(tx)? {
        if bot.enabled && !team.contains_key(bot.id.as_str()) {
            bot.enabled = false;
            bots::update(tx, &bot)?;
            changed_bots.push(bot);
        }
    }
    // 名字唯一是数据库约束：要改名的 Bot 先挪到临时名字，互换名字时中间不会撞车。
    for mut bot in bots::list(tx)? {
        let target = team
            .get(bot.id.as_str())
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str);
        if target.is_some_and(|name| name != bot.name) {
            bot.name = format!("\u{1}restoring-{}", bot.id);
            bots::update(tx, &bot)?;
        }
    }
    for (key, profile) in &team {
        let persona = prompts
            .get(key)
            .and_then(|p| p.get("persona"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let restored = match restore_bot(tx, key, profile, persona, now) {
            Ok(restored) => restored,
            Err(e) => return Ok(Err(e)),
        };
        match restored {
            Restored::Created(bot) => created_bots.push(bot),
            Restored::Changed(bot) => changed_bots.push(bot),
            Restored::Same => {}
        }
    }
    // 数据库只拦一模一样的名字；名字只差大小写也算重名，等全部 Bot 都恢复完再查，互换名字的不会误报。
    let mut names = std::collections::HashSet::new();
    for bot in bots::list(tx)? {
        if !names.insert(bot.name.to_lowercase()) {
            return Ok(Err(EngineError::Invalid(format!(
                "恢复后会有两个 Bot 都叫「{}」（不分大小写）",
                bot.name
            ))));
        }
    }

    for mut reflex in reflexes::list(tx)? {
        if reflex.enabled && !strategies.contains_key(reflex.id.as_str()) {
            reflex.enabled = false;
            reflex.updated_at = now;
            reflexes::update(tx, &reflex)?;
            reflexes::reset_state(tx, &reflex.id)?;
        }
    }
    for (key, stored) in &strategies {
        let existing = reflexes::get(tx, &ReflexId::from(key.clone()))?;
        let mut value = stored.clone();
        if let Some(fields) = value.as_object_mut() {
            fields.insert("enabled".into(), json!(true));
            fields.insert(
                "created_at".into(),
                json!(existing.as_ref().map_or(now, |r| r.created_at)),
            );
            fields.insert("updated_at".into(), json!(now));
        }
        let Ok(reflex) = serde_json::from_value::<Reflex>(value) else {
            return Ok(Err(EngineError::Invalid(format!(
                "版本 {id} 里的规则 {key} 读不出来"
            ))));
        };
        // 规则所在的房间已经删了：规则跟着房间没了，不再恢复。
        // 同一条规则后来挪到了别的房间，也按版本里的样子停掉。
        if let Some(room) = &reflex.room_id {
            if rooms::get(tx, room)?.is_none() {
                if let Some(mut moved) = existing.filter(|r| r.enabled) {
                    moved.enabled = false;
                    moved.updated_at = now;
                    reflexes::update(tx, &moved)?;
                    reflexes::reset_state(tx, &moved.id)?;
                }
                continue;
            }
        }
        match existing {
            Some(old) if same_reflex(&old, &reflex) => {}
            Some(_) => {
                reflexes::update(tx, &reflex)?;
                reflexes::reset_state(tx, &reflex.id)?;
            }
            None => reflexes::insert(tx, &reflex)?,
        }
    }

    versions::set_head(tx, &version.id)?;
    version.active = true;
    for bot in &created_bots {
        events::append(tx, None, EventKind::BotCreated, &to_json(bot), now)?;
    }
    for bot in &changed_bots {
        events::append(tx, None, EventKind::BotUpdated, &to_json(bot), now)?;
    }
    let seq = events::append(
        tx,
        None,
        EventKind::VersionActivated,
        &to_json(&version),
        now,
    )?;
    audit_in_tx(
        tx,
        Audit::user(
            "version.activated",
            format!("切换到配置版本 {}", version.id),
        )
        .detail(&version.change),
    )?;
    Ok(Ok((version, seq)))
}

enum Restored {
    Created(Bot),
    Changed(Bot),
    Same,
}

/// 按版本里的样子拼出一个 Bot，不写数据库。`base` 是数据库里现有的那个：头像这些版本里不存的字段沿用它。
fn bot_in_version(
    key: &str,
    profile: &Value,
    persona: &str,
    base: Option<Bot>,
    now: sa_protocol::Millis,
) -> std::result::Result<Bot, EngineError> {
    let field = |name: &str| profile.get(name).cloned().unwrap_or(Value::Null);
    let parse = |name: &str| EngineError::Invalid(format!("版本里 Bot {key} 的 {name} 读不出来"));
    let name = field("name").as_str().unwrap_or_default().to_string();
    let tier = serde_json::from_value(field("tier")).map_err(|_| parse("tier"))?;
    let harness = serde_json::from_value(field("harness")).map_err(|_| parse("harness"))?;
    let role = field("role").as_str().unwrap_or_default().to_string();
    let harness_command = field("harness_command")
        .as_str()
        .unwrap_or_default()
        .to_string();
    let is_master = field("is_master").as_bool().unwrap_or(false);
    let mut bot = base.unwrap_or(Bot {
        id: BotId::from(key.to_string()),
        name: name.clone(),
        kind: BotKind::Assistant,
        tier,
        persona: String::new(),
        enabled: true,
        created_at: now,
        harness,
        harness_command: String::new(),
        is_master,
        role: String::new(),
        avatar_shape: String::new(),
        avatar_color: String::new(),
        avatar_image: String::new(),
    });
    bot.name = name;
    bot.tier = tier;
    bot.persona = persona.to_string();
    bot.role = role;
    bot.harness = harness;
    bot.harness_command = harness_command;
    bot.is_master = is_master;
    bot.enabled = true;
    Ok(bot)
}

fn restore_bot(
    tx: &Transaction<'_>,
    key: &str,
    profile: &Value,
    persona: &str,
    now: sa_protocol::Millis,
) -> std::result::Result<Restored, EngineError> {
    let existing = bots::get(tx, &BotId::from(key.to_string()))?;
    let bot = bot_in_version(key, profile, persona, existing.clone(), now)?;
    let unique = |e: sa_store::StoreError| {
        if e.is_unique_violation() {
            EngineError::Invalid(format!("恢复 Bot「{}」时和现有的 Bot 重名了", bot.name))
        } else {
            EngineError::Store(e)
        }
    };
    match existing {
        None => {
            bots::insert(tx, &bot).map_err(unique)?;
            Ok(Restored::Created(bot))
        }
        Some(old) if old == bot => Ok(Restored::Same),
        Some(_) => {
            bots::update(tx, &bot).map_err(unique)?;
            Ok(Restored::Changed(bot))
        }
    }
}

fn same_reflex(a: &Reflex, b: &Reflex) -> bool {
    let mut b = b.clone();
    b.created_at = a.created_at;
    b.updated_at = a.updated_at;
    *a == b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BotPatch, NewNode};
    use sa_protocol::{NodeSourceKind, NodeState, ReflexKind, ReflexMode, SaveReflexRequest};
    use sa_store::Store;

    fn engine() -> Engine {
        let engine = Engine::new(Store::open_in_memory().unwrap()).unwrap();
        engine.ensure_defaults().unwrap();
        engine
    }

    fn master(engine: &Engine) -> Bot {
        engine.list_bots().unwrap().remove(0)
    }

    fn set_persona(engine: &Engine, persona: &str) {
        let patch = BotPatch {
            persona: Some(persona.into()),
            ..Default::default()
        };
        engine.update_bot(&master(engine).id, patch).unwrap();
    }

    fn start_node(engine: &Engine) -> String {
        let bot = master(engine);
        let room = engine.list_rooms().unwrap().remove(0);
        engine
            .create_node(NewNode {
                source_kind: NodeSourceKind::RoomTurn,
                source_id: "m_1".into(),
                room_id: room.id,
                task_id: None,
                step_id: None,
                bot_id: bot.id,
                version_id: String::new(),
                model_tier: None,
                retry_of: None,
                state: NodeState::Running,
            })
            .unwrap()
            .version_id
    }

    fn guard(name: &str) -> SaveReflexRequest {
        SaveReflexRequest {
            name: name.into(),
            kind: ReflexKind::Guard,
            bot_id: None,
            room_id: None,
            event: None,
            tool: Some("shell".into()),
            pattern: Some("rm -rf".into()),
            judge: None,
            op: None,
            inputs: None,
            inhibitors: None,
            message: Some("不许删".into()),
            lifespan: None,
            enabled: None,
            mode: Some(ReflexMode::Enforce),
        }
    }

    #[test]
    fn a_fresh_team_starts_at_v1() {
        let engine = engine();
        let all = engine.list_versions().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, "v1");
        assert!(all[0].active);
        assert_eq!(all[0].items.len(), VERSION_ITEMS.len());
        assert_eq!(engine.version_item("v1", "prompts").unwrap().len(), 1);
        assert!(engine.version_item("v1", "nope").is_err());
    }

    #[test]
    fn rolling_back_a_prompt_gives_the_next_node_the_old_prompt() {
        let engine = engine();
        set_persona(&engine, "改完代码先跑测试");
        let v2 = engine.record_version("you", "改了人设").unwrap().unwrap();
        assert_eq!(
            (v2.id.as_str(), v2.parents.as_slice()),
            ("v2", &["v1".to_string()][..])
        );
        assert!(engine.record_version("you", "没改").unwrap().is_none());
        assert_eq!(start_node(&engine), "v2");

        let diff = engine.diff_versions("v1", "v2").unwrap();
        assert_eq!(diff.items.len(), 1);
        assert_eq!(diff.items[0].item, "prompts");
        let entry = &diff.items[0].entries[0];
        assert_eq!(entry.change, VersionEntryChange::Changed);
        assert_eq!(entry.label, master(&engine).name);
        assert_eq!(entry.before.as_ref().unwrap()["persona"], "");
        assert_eq!(entry.after.as_ref().unwrap()["persona"], "改完代码先跑测试");

        let back = engine.activate_version("v1").unwrap();
        assert!(back.active);
        assert_eq!(master(&engine).persona, "");
        assert_eq!(engine.head_version().unwrap().as_deref(), Some("v1"));
        assert_eq!(start_node(&engine), "v1");
        assert_eq!(engine.list_versions().unwrap().len(), 2);
        assert!(engine.activate_version("v9").is_err());
    }

    #[test]
    fn a_running_node_keeps_the_rules_it_started_with() {
        let engine = engine();
        engine.create_reflex(guard("别删")).unwrap();
        engine.record_version("you", "加规则").unwrap();
        start_node(&engine);
        let scope = |started_at| crate::ReflexScope {
            room_id: engine.list_rooms().unwrap().remove(0).id,
            bot_id: master(&engine).id,
            session: "s1".into(),
            started_at,
        };
        let running = scope(Some(crate::now_ms()));
        std::thread::sleep(std::time::Duration::from_millis(2));

        engine.activate_version("v1").unwrap();
        let blocked = |scope: &crate::ReflexScope| {
            engine
                .reflex_guard(scope, "shell", "rm -rf build")
                .unwrap()
                .blocked
                .is_some()
        };
        assert!(blocked(&running));
        assert!(!blocked(&scope(Some(crate::now_ms()))));
        assert!(!blocked(&scope(None)));
    }

    #[test]
    fn an_old_rule_a_running_node_still_uses_does_not_count_toward_the_new_one() {
        let engine = engine();
        let observe = |pattern: &str| SaveReflexRequest {
            pattern: Some(pattern.into()),
            mode: Some(ReflexMode::Observe),
            ..guard("别删")
        };
        let rule = engine.create_reflex(observe("rm -rf")).unwrap();
        engine.record_version("you", "加规则").unwrap();
        engine.update_reflex(&rule.id, observe("drop")).unwrap();
        engine.record_version("you", "改规则").unwrap();
        start_node(&engine);
        let scope = |started_at| crate::ReflexScope {
            room_id: engine.list_rooms().unwrap().remove(0).id,
            bot_id: master(&engine).id,
            session: "s1".into(),
            started_at,
        };
        let running = scope(Some(crate::now_ms()));
        std::thread::sleep(std::time::Duration::from_millis(2));

        engine.activate_version("v2").unwrap();
        for _ in 0..3 {
            engine
                .reflex_guard(&running, "shell", "drop table")
                .unwrap();
        }
        engine.reflex_guard(&scope(None), "shell", "ls").unwrap();
        let rule = engine.get_reflex(&rule.id).unwrap().unwrap();
        assert_eq!(
            (rule.pattern.as_deref(), rule.mode),
            (Some("rm -rf"), ReflexMode::Observe)
        );
    }

    #[test]
    fn an_old_rule_deleted_while_a_node_still_uses_it_does_not_break_evaluation() {
        let engine = engine();
        let sensor = engine
            .create_reflex(SaveReflexRequest {
                name: "打招呼".into(),
                kind: ReflexKind::Sensor,
                event: Some(sa_protocol::ReflexEvent::UserMessage),
                tool: None,
                pattern: Some("hi".into()),
                message: Some("先问好".into()),
                mode: None,
                ..guard("打招呼")
            })
            .unwrap();
        engine.record_version("you", "加规则").unwrap();
        start_node(&engine);
        let running = crate::ReflexScope {
            room_id: engine.list_rooms().unwrap().remove(0).id,
            bot_id: master(&engine).id,
            session: "s1".into(),
            started_at: Some(crate::now_ms()),
        };
        std::thread::sleep(std::time::Duration::from_millis(2));

        engine.activate_version("v1").unwrap();
        engine.delete_reflex(&sensor.id).unwrap();
        let notes = engine
            .reflex_sense(&running, sa_protocol::ReflexEvent::UserMessage, None, "hi")
            .unwrap();
        assert!(notes.iter().any(|n| n.contains("先问好")), "{notes:?}");
    }

    #[test]
    fn rolling_back_turns_off_rules_and_bots_the_version_did_not_have() {
        let engine = engine();
        let rule = engine.create_reflex(guard("别删")).unwrap();
        assert_eq!(engine.head_version().unwrap().as_deref(), Some("v2"));
        let coder = engine
            .create_bot("Coder", sa_protocol::ModelTier::Mid, "写代码")
            .unwrap();
        engine
            .record_version("you", "新建了 Coder")
            .unwrap()
            .unwrap();

        let diff = engine.diff_versions("v1", "v3").unwrap();
        let changed: Vec<(&str, VersionEntryChange)> = diff
            .items
            .iter()
            .flat_map(|i| i.entries.iter().map(move |e| (i.item.as_str(), e.change)))
            .collect();
        assert!(changed.contains(&("strategies", VersionEntryChange::Added)));
        assert!(changed.contains(&("team", VersionEntryChange::Added)));

        engine.activate_version("v1").unwrap();
        assert!(!engine.get_reflex(&rule.id).unwrap().unwrap().enabled);
        assert!(!engine.get_bot(&coder.id).unwrap().enabled);

        engine.delete_reflex(&rule.id).unwrap();
        engine.activate_version("v3").unwrap();
        let restored = engine.get_reflex(&rule.id).unwrap().unwrap();
        assert!(restored.enabled);
        assert_eq!(restored.pattern.as_deref(), Some("rm -rf"));
        assert!(engine.get_bot(&coder.id).unwrap().enabled);
        assert_eq!(start_node(&engine), "v3");
    }

    #[test]
    fn a_rollback_that_cannot_finish_changes_nothing() {
        let engine = engine();
        let coder = engine
            .create_bot("Coder", sa_protocol::ModelTier::Mid, "写代码")
            .unwrap();
        engine.record_version("you", "新建了 Coder").unwrap();
        engine.delete_bot(&coder.id).unwrap();
        engine.record_version("you", "删除了 Coder").unwrap();
        let other = engine
            .create_bot("coder", sa_protocol::ModelTier::Mid, "")
            .unwrap();
        let head = engine
            .record_version("you", "新建了 coder")
            .unwrap()
            .unwrap();

        let err = engine.activate_version("v2").unwrap_err();
        assert!(err.to_string().contains("不分大小写"), "{err}");
        assert!(engine.get_bot(&other.id).unwrap().enabled);
        assert_eq!(engine.head_version().unwrap(), Some(head.id));
    }

    #[test]
    fn rules_of_a_deleted_room_do_not_block_a_rollback() {
        let engine = engine();
        let room = engine.create_room("临时").unwrap();
        let mut request = guard("别删");
        request.room_id = Some(room.id.clone());
        let rule = engine.create_reflex(request).unwrap();
        let with_rule = engine.head_version().unwrap().unwrap();
        engine.delete_room(&room.id).unwrap();
        set_persona(&engine, "只说中文");
        engine.record_version("you", "改了人设").unwrap();

        engine.activate_version(&with_rule).unwrap();
        assert_eq!(master(&engine).persona, "");
        assert!(engine.get_reflex(&rule.id).unwrap().is_none());
    }

    #[test]
    fn a_rule_moved_out_of_a_deleted_room_is_turned_off_by_a_rollback() {
        let engine = engine();
        let old_room = engine.create_room("旧房间").unwrap();
        let new_room = engine.create_room("新房间").unwrap();
        let mut request = guard("别删");
        request.room_id = Some(old_room.id.clone());
        let rule = engine.create_reflex(request.clone()).unwrap();
        let with_rule = engine.head_version().unwrap().unwrap();
        request.room_id = Some(new_room.id.clone());
        engine.update_reflex(&rule.id, request).unwrap();
        engine.delete_room(&old_room.id).unwrap();

        engine.activate_version(&with_rule).unwrap();
        assert!(!engine.get_reflex(&rule.id).unwrap().unwrap().enabled);
    }

    #[test]
    fn bots_that_swapped_names_by_case_can_be_rolled_back() {
        let engine = engine();
        let rename = |id: &BotId, name: &str| {
            let patch = BotPatch {
                name: Some(name.into()),
                ..Default::default()
            };
            engine.update_bot(id, patch).unwrap();
        };
        let coder = engine
            .create_bot("Coder", sa_protocol::ModelTier::Mid, "")
            .unwrap();
        let alice = engine
            .create_bot("Alice", sa_protocol::ModelTier::Mid, "")
            .unwrap();
        let before = engine.record_version("you", "两个 Bot").unwrap().unwrap();
        rename(&coder.id, "tmp");
        rename(&alice.id, "coder");
        rename(&coder.id, "alice");
        engine.record_version("you", "互换名字").unwrap();

        engine.activate_version(&before.id).unwrap();
        assert_eq!(engine.get_bot(&coder.id).unwrap().name, "Coder");
        assert_eq!(engine.get_bot(&alice.id).unwrap().name, "Alice");
    }

    #[test]
    fn bots_that_swapped_names_exactly_can_be_rolled_back() {
        let engine = engine();
        let rename = |id: &BotId, name: &str| {
            let patch = BotPatch {
                name: Some(name.into()),
                ..Default::default()
            };
            engine.update_bot(id, patch).unwrap();
        };
        let coder = engine
            .create_bot("Coder", sa_protocol::ModelTier::Mid, "")
            .unwrap();
        let alice = engine
            .create_bot("Alice", sa_protocol::ModelTier::Mid, "")
            .unwrap();
        let before = engine.record_version("you", "两个 Bot").unwrap().unwrap();
        rename(&coder.id, "tmp");
        rename(&alice.id, "Coder");
        rename(&coder.id, "Alice");
        engine.record_version("you", "互换名字").unwrap();

        engine.activate_version(&before.id).unwrap();
        assert_eq!(engine.get_bot(&coder.id).unwrap().name, "Coder");
        assert_eq!(engine.get_bot(&alice.id).unwrap().name, "Alice");
    }

    #[test]
    fn a_change_nobody_recorded_is_caught_when_the_next_node_starts() {
        let engine = engine();
        set_persona(&engine, "只说中文");
        assert_eq!(start_node(&engine), "v2");
        let v2 = engine.get_version("v2").unwrap();
        assert_eq!(v2.created_by, "auto");
        assert_eq!(start_node(&engine), "v2");
    }
}
