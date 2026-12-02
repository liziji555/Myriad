//! 可逆注册表与撤销表（D7 / Cordis 原则，02 插件协议 第 11 节）：
//!
//! 插件启用期间向宿主注册的每一项资源（钩子、观察器、工具、界面卡片、纯数据技能/提示词/策略）
//! 都必须同步登记进该插件的 `UndoTable`。当插件停用、卸载或启用中途失败时，按 LIFO 倒序执行撤销表，
//! 确保该插件注册的一切从宿主注册表中彻底消失、零残留。

use sa_protocol::plugin::{CardKind, HookEvent};
use sa_tools::Tool;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

/// 已注册的钩子条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredHook {
    pub id: String,
    pub plugin_name: String,
    pub events: Vec<HookEvent>,
    pub priority: i32,
}

/// 已注册的观察器条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredObserver {
    pub id: String,
    pub plugin_name: String,
}

/// 已注册的界面卡片（02 第 4.6 节：插件通过 `card/show` 展示，卸载时自动撤销）。
#[derive(Debug, Clone, PartialEq)]
pub struct RegisteredCard {
    pub id: String,
    pub plugin_name: String,
    pub room: Option<String>,
    pub kind: CardKind,
    pub title: String,
    pub data: Value,
}

/// 纯数据资产类型（不需要独立进程）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataAssetKind {
    Skills,
    Prompts,
    Strategies,
}

/// 已注册的纯数据目录/文件条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredDataAsset {
    pub id: String,
    pub plugin_name: String,
    pub kind: DataAssetKind,
    pub path: PathBuf,
}

/// 撤销表中的单条可逆操作记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoEntry {
    Hook(String),
    Observer(String),
    Tool(String),
    Card(String),
    DataAsset(String),
}

/// 每个插件实例独占的撤销栈（LIFO 倒序撤销）。
#[derive(Debug, Default)]
pub struct UndoTable {
    entries: Vec<UndoEntry>,
}

impl UndoTable {
    pub fn push(&mut self, entry: UndoEntry) {
        self.entries.push(entry);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 倒序清空撤销表，并从宿主注册表中逐一移除所有关联条目，返回撤销条目数。
    pub fn unwind(&mut self, registry: &PluginRegistry) -> usize {
        let mut count = 0;
        while let Some(entry) = self.entries.pop() {
            registry.revert(&entry);
            count += 1;
        }
        count
    }
}

#[derive(Default)]
struct RegistryInner {
    hooks: BTreeMap<String, RegisteredHook>,
    observers: BTreeMap<String, RegisteredObserver>,
    tools: BTreeMap<String, (String, Arc<dyn Tool>)>,
    cards: BTreeMap<String, RegisteredCard>,
    data_assets: BTreeMap<String, RegisteredDataAsset>,
    next_seq: u64,
}

/// 宿主全局能力注册表（线程安全，供核心内核与编排器只读查询，由 `PluginHost` 经由 `UndoTable` 统一增删）。
#[derive(Default)]
pub struct PluginRegistry {
    inner: RwLock<RegistryInner>,
}

impl PluginRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn alloc_id(inner: &mut RegistryInner, prefix: &str) -> String {
        inner.next_seq += 1;
        format!("{prefix}_{:020}", inner.next_seq)
    }

    pub fn register_hook(
        &self,
        plugin_name: &str,
        events: Vec<HookEvent>,
        priority: i32,
        undo: &mut UndoTable,
    ) -> String {
        let mut g = self.inner.write().unwrap();
        let id = Self::alloc_id(&mut g, "hook");
        g.hooks.insert(
            id.clone(),
            RegisteredHook {
                id: id.clone(),
                plugin_name: plugin_name.to_string(),
                events,
                priority,
            },
        );
        undo.push(UndoEntry::Hook(id.clone()));
        id
    }

    pub fn register_observer(&self, plugin_name: &str, undo: &mut UndoTable) -> String {
        let mut g = self.inner.write().unwrap();
        let id = Self::alloc_id(&mut g, "obs");
        g.observers.insert(
            id.clone(),
            RegisteredObserver {
                id: id.clone(),
                plugin_name: plugin_name.to_string(),
            },
        );
        undo.push(UndoEntry::Observer(id.clone()));
        id
    }

    pub fn register_tool(
        &self,
        plugin_name: &str,
        tool: Arc<dyn Tool>,
        undo: &mut UndoTable,
    ) -> String {
        let mut g = self.inner.write().unwrap();
        let id = Self::alloc_id(&mut g, "tool");
        g.tools.insert(id.clone(), (plugin_name.to_string(), tool));
        undo.push(UndoEntry::Tool(id.clone()));
        id
    }

    pub fn register_card(
        &self,
        plugin_name: &str,
        room: Option<String>,
        kind: CardKind,
        title: String,
        data: Value,
        undo: &mut UndoTable,
    ) -> RegisteredCard {
        let mut g = self.inner.write().unwrap();
        let id = Self::alloc_id(&mut g, "card");
        let card = RegisteredCard {
            id: id.clone(),
            plugin_name: plugin_name.to_string(),
            room,
            kind,
            title,
            data,
        };
        g.cards.insert(id.clone(), card.clone());
        undo.push(UndoEntry::Card(id));
        card
    }

    /// 更新已有卡片数据（仅允许卡片所属插件更新自己的卡片）。
    pub fn update_card(&self, plugin_name: &str, card_id: &str, data: Value) -> bool {
        let mut g = self.inner.write().unwrap();
        let Some(card) = g.cards.get_mut(card_id) else {
            return false;
        };
        if card.plugin_name != plugin_name {
            return false;
        }
        card.data = data;
        true
    }

    pub fn register_data_asset(
        &self,
        plugin_name: &str,
        kind: DataAssetKind,
        path: PathBuf,
        undo: &mut UndoTable,
    ) -> String {
        let mut g = self.inner.write().unwrap();
        let id = Self::alloc_id(&mut g, "asset");
        g.data_assets.insert(
            id.clone(),
            RegisteredDataAsset {
                id: id.clone(),
                plugin_name: plugin_name.to_string(),
                kind,
                path,
            },
        );
        undo.push(UndoEntry::DataAsset(id.clone()));
        id
    }

    pub fn revert(&self, entry: &UndoEntry) {
        let mut g = self.inner.write().unwrap();
        match entry {
            UndoEntry::Hook(id) => {
                g.hooks.remove(id);
            }
            UndoEntry::Observer(id) => {
                g.observers.remove(id);
            }
            UndoEntry::Tool(id) => {
                g.tools.remove(id);
            }
            UndoEntry::Card(id) => {
                g.cards.remove(id);
            }
            UndoEntry::DataAsset(id) => {
                g.data_assets.remove(id);
            }
        }
    }

    /// 按 `priority` 从小到大返回订阅了指定事件的钩子列表（02 第 4.1 节）。
    pub fn hooks_for_event(&self, event: HookEvent) -> Vec<RegisteredHook> {
        let g = self.inner.read().unwrap();
        let mut matched: Vec<RegisteredHook> = g
            .hooks
            .values()
            .filter(|h| h.events.contains(&event))
            .cloned()
            .collect();
        matched.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
        matched
    }

    pub fn hooks(&self) -> Vec<RegisteredHook> {
        let g = self.inner.read().unwrap();
        let mut out: Vec<_> = g.hooks.values().cloned().collect();
        out.sort_by(|a, b| a.priority.cmp(&b.priority).then_with(|| a.id.cmp(&b.id)));
        out
    }

    pub fn observers(&self) -> Vec<RegisteredObserver> {
        self.inner
            .read()
            .unwrap()
            .observers
            .values()
            .cloned()
            .collect()
    }

    /// 返回全部已注册工具：与 `PluginHost::mcp_specs()` 保持一致的冲突优先级——
    /// 老配置 `[mcp.*]` 兼容插件优先于标准 v1.0 插件，同类内严格保持注册先后顺序。
    pub fn tools(&self) -> Vec<Arc<dyn Tool>> {
        let g = self.inner.read().unwrap();
        let mut legacy = Vec::new();
        let mut standard = Vec::new();
        for (plugin_name, tool) in g.tools.values() {
            if plugin_name.starts_with(crate::legacy_mcp::LEGACY_MCP_PLUGIN_PREFIX) {
                legacy.push(tool.clone());
            } else {
                standard.push(tool.clone());
            }
        }
        legacy.extend(standard);
        legacy
    }

    pub fn cards(&self) -> Vec<RegisteredCard> {
        self.inner.read().unwrap().cards.values().cloned().collect()
    }

    pub fn data_assets(&self) -> Vec<RegisteredDataAsset> {
        self.inner
            .read()
            .unwrap()
            .data_assets
            .values()
            .cloned()
            .collect()
    }

    /// 检查某插件是否仍在注册表里残留任何条目（卸载验收断言用）。
    pub fn has_any_for_plugin(&self, plugin_name: &str) -> bool {
        let g = self.inner.read().unwrap();
        g.hooks.values().any(|h| h.plugin_name == plugin_name)
            || g.observers.values().any(|o| o.plugin_name == plugin_name)
            || g.tools.values().any(|(name, _)| name == plugin_name)
            || g.cards.values().any(|c| c.plugin_name == plugin_name)
            || g.data_assets.values().any(|a| a.plugin_name == plugin_name)
    }
}
