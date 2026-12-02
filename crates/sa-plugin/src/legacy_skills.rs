//! P2-5 技能目录归位为内置纯数据插件（总纲 §5.10）：
//!
//! 用户的原始技能目录（`<数据目录>/skills/`）自动作为内置纯数据插件「`my-skills`」（我的技能）
//! 登记到 `PluginHost` 的注册表与撤销表中，与标准 v1.0 清单声明 `[provides] skills = "skills/"`
//! 的第三方技能插件统一聚合读取与按需热卸载。

use crate::undo::UndoTable;

/// 内置「我的技能」纯数据插件保留名。
pub const MY_SKILLS_PLUGIN_NAME: &str = "my-skills";
/// 内置「我的技能」插件版本号。
pub const MY_SKILLS_VERSION: &str = "1.0.0";

/// 宿主内登记的内置「我的技能」纯数据插件条目。
pub(crate) struct LegacySkillsEntry {
    pub undo: UndoTable,
}
