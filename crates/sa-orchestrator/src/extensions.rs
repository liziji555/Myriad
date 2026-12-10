//! Bot 多出来的本事：技能（纯数据插件 + 内置「我的技能」目录）和 MCP 服务（工具插件 + 老配置 `[mcp.*]` 兼容插件）。
//!
//! P2-5 归位后（总纲 §5.10）：
//! - 技能目录由 `PluginHost` 统一登记为内置纯数据插件 `my-skills`，并与标准 v1.0 清单声明 `[provides] skills = "skills/"` 的技能插件聚合实时读取；
//! - `[mcp.*]` 老配置与标准 v1.0 `[provides.tools]` 插件统一通过 `PluginHost` 注册到 `PluginRegistry` + `UndoTable`，
//!   工具在每轮开始时动态合并，停用/热重载立即撤销、零残留。

use crate::{Orchestrator, Shared};
use sa_protocol::{Extensions, MemoryLink, SkillInfo};
use sa_tools::mcp::{McpError, McpServer, McpSpec};
use sa_tools::{SkillSet, SkillTool, Tool};
use std::path::PathBuf;
use std::sync::Arc;

/// 一个 Bot 这一轮能用的技能：提示词里的那一段，和读全文用的工具。没有技能时两样都没有。
pub(crate) struct BotSkills {
    pub prompt: String,
    pub tool: Option<SkillTool>,
}

impl Shared {
    /// 现在每个 Bot 都有的工具：内置/手动添加工具优先，随后动态合入 `PluginHost` 中全部已启用的 MCP/插件工具。
    pub(crate) fn tools(&self) -> sa_tools::ToolRegistry {
        let mut tools = self.tools.read().unwrap().clone();
        for tool in self.plugins.tools() {
            if tools.get(tool.name()).is_none() {
                tools.register_shared(tool);
            }
        }
        tools
    }

    /// 返回当前全部生效 MCP 服务规格（兼容 `[mcp.*]` 配置 + 已启用标准 v1.0 `[provides.tools]` 插件），
    /// 供外部 CLI Harness（Claude Code / Codex / ACP）统一透传。
    pub(crate) fn mcp_specs(&self) -> Vec<McpSpec> {
        self.plugins.mcp_specs()
    }

    pub(crate) async fn skills_for(&self, bot: &sa_protocol::Bot) -> BotSkills {
        let none = BotSkills {
            prompt: String::new(),
            tool: None,
        };
        let dirs = self.plugins.skill_dirs();
        if dirs.is_empty() {
            return none;
        }
        // 主 Bot 以前默认叫「助手」，从「助手」改成默认名 Butler 后，写给「助手」的技能照样给它。
        let legacy = sa_engine::LEGACY_MASTER_NAME;
        let aliases: Vec<String> = (bot.is_master
            && bot
                .name
                .eq_ignore_ascii_case(sa_engine::DEFAULT_MASTER_NAME))
        .then(|| legacy.to_string())
        .into_iter()
        .collect();
        let names: Vec<String> = std::iter::once(bot.name.clone())
            .chain(aliases.iter().cloned())
            .collect();
        let load_dirs = dirs.clone();
        let read = move || SkillSet::load_many(&load_dirs).prompt_block_for(&names);
        let prompt = tokio::task::spawn_blocking(read).await.unwrap_or_default();
        if prompt.is_empty() {
            return none;
        }
        BotSkills {
            prompt,
            tool: Some(SkillTool::for_dirs(dirs, bot.name.clone()).with_aliases(aliases)),
        }
    }
}

impl Orchestrator {
    /// 技能放在 `dir` 里。目录可以还不存在。
    /// 按 P2-5 归位规则自动作为内置纯数据插件 `my-skills` 登记到 `PluginHost`。
    pub fn use_skills(&self, dir: PathBuf) {
        self.shared.plugins.register_my_skills(dir);
    }

    /// 跨会话持久记忆目录（`memory/`）。启用后自动为每个 Bot 注入记忆索引并注册记忆工具。
    pub fn use_memory(&self, dir: PathBuf) {
        *self.shared.memory.lock().unwrap() = Some(Arc::new(sa_tools::MemoryStore::new(dir)));
    }

    /// 启用轮次级文件检查点（`checkpoints/`），自动快照内置 Bot 修改前的文件内容并支持安全回滚。
    pub fn use_checkpoints(&self, dir: PathBuf) {
        *self.shared.checkpoints.lock().unwrap() =
            Some(Arc::new(sa_tools::CheckpointStore::new(dir)));
    }

    /// 启用产物库（04 第 2 节）：超长的工具结果全文归档进 `dir`，Bot 用 `artifact_read` 取，插件用 `host/artifact/*`。
    pub fn use_artifacts(&self, dir: PathBuf) {
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        let store = Arc::new(sa_tools::ArtifactStore::new(dir));
        *self.shared.artifacts.lock().unwrap() = Some(store.clone());
        self.shared.plugins.set_artifacts(store);
    }

    /// 任务结束后要不要从它身上学（提炼经验、给经验记成绩、验证免疫草稿，节点结果算不算进画像、免疫草稿和规则退休）。默认要；回放时关掉。
    pub fn use_learning(&self, enabled: bool) {
        self.shared.engine.set_learning(enabled);
        self.shared
            .learning
            .store(enabled, std::sync::atomic::Ordering::Relaxed);
    }

    /// 启用模型响应的录制与回放（04 第 6 节）。之后开始的模型调用都经过它。
    pub fn use_cassettes(&self, cassettes: sa_llm::Cassettes) {
        *self.shared.cassettes.lock().unwrap() = Some(Arc::new(cassettes));
    }

    pub fn artifacts(&self) -> Option<Arc<sa_tools::ArtifactStore>> {
        self.shared.artifacts.lock().unwrap().clone()
    }

    /// 启用节点轨迹（04 第 5 节）：任务节点结束时写进 `dir`，插件的 `host/trace/query` 也从这里查。
    pub fn use_traces(&self, dir: PathBuf) {
        // 节点里存的是轨迹的完整路径：数据目录写成相对路径时，换个目录启动也要找得到。
        let dir = std::path::absolute(&dir).unwrap_or(dir);
        *self.shared.traces.lock().unwrap() = Some(dir.clone());
        self.shared.engine.use_traces(dir);
        let engine = self.shared.engine.clone();
        self.shared.plugins.set_trace_source(Arc::new(
            move |p: sa_protocol::plugin::HostTraceQueryParams| {
                let code = match p.failure_code.as_deref() {
                    Some(raw) => match sa_protocol::FailureCode::parse(raw) {
                        Some(code) => Some(code),
                        None => return vec![],
                    },
                    None => None,
                };
                let query = sa_engine::TraceQuery {
                    node: p.node.map(sa_protocol::NodeId::from),
                    task: p.task.map(sa_protocol::TaskId::from),
                    code,
                    since_ms: p.since_ms,
                    text: None,
                    limit: p.limit,
                    // 插件只能查任务节点的轨迹，房间里的对话不给。
                    ..Default::default()
                };
                engine.search_traces(&query).unwrap_or_default()
            },
        ));
    }

    /// 启用生命周期钩子（`PreToolUse` / `PostToolUse` / `Stop`）：
    /// 按 P2-4 归位规则自动作为兼容内置插件 `legacy-config-hooks` 登记到 `PluginHost`。
    pub fn use_hooks(&self, rules: Vec<sa_tools::HookRule>) {
        let workdir = self.shared.settings.fence.root().to_path_buf();
        self.shared.plugins.register_legacy_hooks(rules, workdir);
    }

    /// 设置回复因 `MaxTokens` 截断时的自动续写次数上限。
    pub fn use_truncated_recoveries(&self, count: usize) {
        self.shared
            .max_truncated_recoveries
            .store(count, std::sync::atomic::Ordering::Relaxed);
    }

    /// 记录当前配置的 MCP 服务规格（透传注入到 Claude Code / Codex / ACP 等外部 CLI Harness）。
    pub fn set_mcp_specs(&self, specs: Vec<McpSpec>) {
        self.shared.plugins.set_legacy_mcp_specs(specs);
    }

    /// 给每个 Bot 多加一个工具。已经有同名的就不加，返回 `false`。
    pub fn add_tool(&self, tool: impl Tool + 'static) -> bool {
        let mut tools = self.shared.tools.write().unwrap();
        if tools.get(tool.name()).is_some() {
            return false;
        }
        tools.register(tool);
        true
    }

    /// 连一个外部 MCP 服务并作为兼容工具插件登记到 `PluginHost`。返回加了哪些工具（服务自己的工具名）。
    pub async fn connect_mcp(&self, server: Arc<McpServer>) -> Result<Vec<String>, McpError> {
        self.shared
            .plugins
            .connect_legacy_mcp(server, self.shared.shutdown.clone())
            .await
    }

    /// 在后台把配置里的 MCP 服务都作为兼容工具插件连上。马上返回；哪个没连上只记下原因，不耽误别的。
    pub fn start_mcp(self: &Arc<Self>, specs: Vec<McpSpec>) {
        let gen = self.shared.plugins.legacy_mcp_generation();
        self.set_mcp_specs(specs.clone());
        for spec in specs {
            let this = self.clone();
            tokio::spawn(async move {
                let _ = this
                    .shared
                    .plugins
                    .connect_legacy_mcp_in_gen(
                        Arc::new(McpServer::new(spec)),
                        gen,
                        this.shared.shutdown.clone(),
                    )
                    .await;
            });
        }
    }

    /// 热重载外部 MCP 服务：递增代际并经由插件撤销表原子清理旧工具、永久退役旧连接再并行重连新配置，返回最新扩展状态。
    pub async fn reload_mcp(self: &Arc<Self>, specs: Vec<McpSpec>) -> Extensions {
        let _guard = self.shared.mcp_reload_lock.lock().await;
        let (gen, previous) = self.shared.plugins.begin_legacy_mcp_reload(specs.clone());
        for server in previous {
            server.retire().await;
        }
        // MCP 变更后驱逐常驻 ACP / Codex / Claude 进程，让下轮重新带上最新 mcpServers。
        self.shared.acp_pool.evict_all();
        self.shared.codex_pool.evict_all();
        self.shared.claude_pool.evict_all();

        let futs = specs.into_iter().map(|spec| {
            let this = self.clone();
            async move {
                let _ = this
                    .shared
                    .plugins
                    .connect_legacy_mcp_in_gen(
                        Arc::new(McpServer::new(spec)),
                        gen,
                        this.shared.shutdown.clone(),
                    )
                    .await;
            }
        });
        futures_util::future::join_all(futs).await;
        self.extensions()
    }

    /// 插件启停/切换版本/卸载后驱逐常驻外部 Harness 会话池，使下轮对话自动携带最新插件工具与 MCP 服务。
    pub fn evict_harness_pools(&self) {
        self.shared.acp_pool.evict_all();
        self.shared.codex_pool.evict_all();
        self.shared.claude_pool.evict_all();
    }

    /// 现在有哪些技能（内置「我的技能」+ 技能插件）、哪些 MCP 服务（老配置 + 工具插件）。要读磁盘，别在异步线程上直接调。
    /// 持久记忆之间常一起读的关联。没开记忆目录时是空的。
    pub fn memory_links(&self) -> Vec<MemoryLink> {
        let Some(store) = self.shared.memory.lock().unwrap().clone() else {
            return vec![];
        };
        store
            .links()
            .into_iter()
            .map(|l| MemoryLink {
                a: l.a,
                b: l.b,
                count: l.count,
                weight: l.weight,
                last_at: l.last_at as _,
                recommended: l.recommended,
            })
            .collect()
    }

    pub fn extensions(&self) -> Extensions {
        let set = self.shared.plugins.load_skills();
        let skills = set.skills.into_iter().map(|skill| SkillInfo {
            name: skill.name,
            description: skill.description,
            bots: skill.bots,
        });
        Extensions {
            skills: skills.collect(),
            skill_problems: set.problems,
            mcp: self.shared.plugins.mcp_infos(),
        }
    }
}
