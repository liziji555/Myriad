//! 进化 Bot 的两个工具（P7-1）：`candidate_workcopy` 读父版本的工作副本，
//! `candidate_submit` 只改一处、写清变更说明，提交成候选版本。候选不会自动上线。

use crate::room::db;
use async_trait::async_trait;
use sa_engine::{Engine, NewCandidate, CANDIDATE_ITEMS, CANDIDATE_METHODS};
use sa_plugin::PluginHost;
use sa_tools::{Permission, Tool, ToolCtx, ToolError, ToolResult};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

fn methods() -> String {
    CANDIDATE_METHODS
        .iter()
        .map(|(method, label, items)| format!("{method}（{label}，改 {}）", items.join("、")))
        .collect::<Vec<_>>()
        .join("；")
}

pub(crate) struct CandidateWorkcopyTool {
    pub engine: Arc<Engine>,
}

#[async_trait]
impl Tool for CandidateWorkcopyTool {
    fn name(&self) -> &'static str {
        "candidate_workcopy"
    }

    fn description(&self) -> String {
        format!(
            "读父版本的工作副本：{} 这几项的全部条目（项 → 条目 → 内容）。不给 parent 时用当前正式版本。\
             skills 和 plugins 的条目是文件：{{\"files\": {{相对路径: 文本}}}}。\
             照着它挑一处改，再用 candidate_submit 提交。",
            CANDIDATE_ITEMS.join("、")
        )
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "parent": { "type": "string", "description": "父版本号，例如 v3；不填用当前正式版本" }
            }
        })
    }

    fn title(&self, input: &Value) -> String {
        match input["parent"].as_str().filter(|p| !p.trim().is_empty()) {
            Some(parent) => format!("读 {parent} 的工作副本"),
            None => "读当前版本的工作副本".into(),
        }
    }

    fn is_read_only(&self, _input: &Value) -> bool {
        true
    }

    fn is_concurrency_safe(&self, _input: &Value) -> bool {
        true
    }

    async fn check_permission(&self, _input: &Value, _ctx: &ToolCtx) -> Permission {
        Permission::Allow
    }

    async fn call(&self, input: Value, _ctx: &ToolCtx) -> ToolResult {
        let parent = input["parent"].as_str().map(str::to_string);
        let engine = self.engine.clone();
        let copy = db(move || engine.working_copy(parent.as_deref()))
            .await
            .map_err(|e| ToolError(e.to_string()))?;
        Ok(serde_json::to_string_pretty(&copy).unwrap_or_default())
    }
}

pub(crate) struct CandidateSubmitTool {
    pub engine: Arc<Engine>,
    pub plugins: Arc<PluginHost>,
    /// 数据目录，提交的技能和插件文件放在它的 `versions/staging/` 下。
    pub root: PathBuf,
    /// 提交的 Bot 的名字，记进候选和审计。
    pub bot_name: String,
}

#[derive(Deserialize)]
struct SubmitInput {
    #[serde(default)]
    parent: Option<String>,
    method: String,
    item: String,
    entry: String,
    #[serde(default)]
    value: Option<Value>,
    note: String,
}

#[async_trait]
impl Tool for CandidateSubmitTool {
    fn name(&self) -> &'static str {
        "candidate_submit"
    }

    fn description(&self) -> String {
        format!(
            "在父版本的工作副本上只改一处，提交成候选版本。现在的配置不动，候选要过门才会上线。\
             item 是 {}；entry 是条目（Bot ID、规则 ID、技能目录名或插件名）；value 是改成的完整内容（和工作副本里那条同样的形状），\
             null 表示去掉这个条目。技能给 {{\"content\": SKILL.md 的文本}}；插件给 {{\"files\": {{相对路径: 文本}}}}，\
             里面要有 myriad-plugin.toml，插件名和 entry 一样；note 写清改了什么、为什么（引用哪次失败或哪段轨迹）。\
             改法和能改的项：{}。",
            CANDIDATE_ITEMS.join("、"),
            methods()
        )
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "parent": { "type": "string", "description": "父版本号；不填用当前正式版本" },
                "method": {
                    "type": "string",
                    "enum": CANDIDATE_METHODS.iter().map(|(m, _, _)| *m).collect::<Vec<_>>()
                },
                "item": { "type": "string", "enum": CANDIDATE_ITEMS },
                "entry": { "type": "string", "description": "改哪个条目：Bot ID、规则 ID、技能目录名或插件名" },
                "value": {
                    "type": ["object", "null"],
                    "description": "改成的完整内容；null 表示去掉"
                },
                "note": { "type": "string", "description": "变更说明：改了什么、为什么" }
            },
            "required": ["method", "item", "entry", "value", "note"]
        })
    }

    fn title(&self, input: &Value) -> String {
        format!(
            "提交候选：{} 改 {} 的 {}",
            input["method"].as_str().unwrap_or("?"),
            input["item"].as_str().unwrap_or("?"),
            input["entry"].as_str().unwrap_or("?")
        )
    }

    async fn check_permission(&self, _input: &Value, _ctx: &ToolCtx) -> Permission {
        Permission::Allow
    }

    async fn call(&self, input: Value, _ctx: &ToolCtx) -> ToolResult {
        let input: SubmitInput =
            serde_json::from_value(input).map_err(|e| ToolError(format!("参数不对：{e}")))?;
        let new = NewCandidate {
            parent: input.parent,
            method: input.method,
            item: input.item,
            entry: input.entry,
            value: input.value.filter(|v| !v.is_null()),
            note: input.note,
            by: self.bot_name.clone(),
        };
        let candidate =
            crate::evolved::submit_candidate(&self.engine, &self.plugins, &self.root, new, false)
                .await
                .map_err(|e| ToolError(e.to_string()))?;
        Ok(format!(
            "已提交候选 {}：候选版本 {}，父版本 {}。现在的配置没有变，候选要过门才会上线。",
            candidate.id, candidate.version_id, candidate.parent_version
        ))
    }
}
