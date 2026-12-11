//! 进化 Bot 的硬隔离：工具清单在代码里写死，不靠提示词，也不靠 `MYRIAD_ROLE`。
//! 只能看工作目录里的文件（围栏照旧挡着数据目录），再加上读、交候选版本的两个工具；
//! 执行命令、写文件、派活、联网、MCP 一概不给，外部 harness 自带 shell，也不让它跑。

use crate::Shared;
use sa_protocol::Bot;
use sa_tools::{GlobTool, GrepTool, ListDirTool, ReadTool, ToolRegistry};

pub(crate) const EXTERNAL_HARNESS_REFUSED: &str =
    "进化 Bot 只能用内置 harness：外部 harness 自带执行命令，拦不住它去读受保护的目录。";

pub(crate) fn is_evolution_bot(bot: &Bot) -> bool {
    bot.role.trim() == sa_engine::EVOLUTION_ROLE
}

/// 只看工作目录里的文件：读、列目录、按名字找、搜内容。
pub(crate) fn read_tools() -> ToolRegistry {
    let mut tools = ToolRegistry::new();
    tools.register(ReadTool);
    tools.register(ListDirTool);
    tools.register(GlobTool);
    tools.register(GrepTool);
    tools
}

/// 进化 Bot 这一轮能用的全部工具。`candidates` 为假时（比如接了外面的房间）不给候选工具：
/// 外面的人不能借它读到别的 Bot 的人设，也不能借它交候选。
#[cfg_attr(not(feature = "evolution"), allow(unused_variables, unused_mut))]
pub(crate) fn evolution_tools(shared: &Shared, bot: &Bot, candidates: bool) -> ToolRegistry {
    let mut tools = read_tools();
    #[cfg(feature = "evolution")]
    if candidates {
        tools.register(crate::evolve::CandidateWorkcopyTool {
            engine: shared.engine.clone(),
        });
        tools.register(crate::evolve::CandidateSubmitTool {
            engine: shared.engine.clone(),
            plugins: shared.plugins.clone(),
            root: crate::evolved::data_root(shared),
            bot_name: bot.name.clone(),
        });
    }
    tools
}
