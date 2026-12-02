//! P2-5 MCP 和技能归位集成测试（总纲 §5.10、02 插件协议 §1.2 & §11）：
//! 1. 用户原始技能目录自动作为内置纯数据插件 `my-skills` 登记，与标准 v1.0 技能插件共同聚合加载、
//!    独立启停与热卸载（撤销表彻底清零）。
//! 2. 标准 v1.0 `[provides.tools]` 插件按标准 MCP 协议启动连接、注册工具、执行调用并在停用时完整撤销与 retire。
//! 3. 老配置 `[mcp.*]` 服务自动作为兼容工具插件 `legacy-mcp-*` 登记到 `PluginHost`，
//!    实时反映健康状态/故障恢复、支持按插件名热停用与代际热重载，且保留名称禁止外部抢注。

use sa_plugin::{
    legacy_mcp_plugin_name, HostConfig, PluginHost, PluginState, MY_SKILLS_PLUGIN_NAME,
};
use sa_protocol::McpState;
use sa_tools::mcp::{run_demo_server, Dialer, McpServer, Pipe};
use sa_tools::{Fence, ToolCtx};
use serde_json::json;
use std::path::Path;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

fn test_plugin_bin() -> &'static str {
    env!("CARGO_BIN_EXE_sa-test-plugin")
}

fn write_file(dir: &Path, rel: &str, content: &str) {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
}

fn demo_mcp_server(name: &str, auto_approve: &[&str]) -> Arc<McpServer> {
    let dialer: Dialer = Box::new(|| {
        Box::pin(async {
            let (ours, theirs) = tokio::io::duplex(64 * 1024);
            let (server_in, server_out) = tokio::io::split(theirs);
            tokio::spawn(run_demo_server(server_in, server_out));
            let (reader, writer) = tokio::io::split(ours);
            Ok(Pipe::new(reader, writer))
        })
    });
    let auto = auto_approve.iter().map(|s| s.to_string()).collect();
    Arc::new(McpServer::with_dialer(name, auto, dialer))
}

#[tokio::test]
async fn my_skills_and_v1_skill_plugin_coexist_and_unwind_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let host = PluginHost::new(tmp.path().join("plugins"), HostConfig::default());

    // 1. 注册内置「我的技能」目录。
    let my_skills_dir = tmp.path().join("skills");
    write_file(
        &my_skills_dir,
        "release/SKILL.md",
        "---\nname: 发版\ndescription: 内置发版流程\n---\n内置发版步骤。\n",
    );
    host.register_my_skills(my_skills_dir.clone());

    let statuses = host.status();
    let builtin = statuses
        .iter()
        .find(|s| s.name == MY_SKILLS_PLUGIN_NAME)
        .expect("my-skills should appear in status()");
    assert_eq!(builtin.state, PluginState::Running);
    assert_eq!(builtin.capabilities, vec!["skills"]);

    // 2. 安装并启用一个纯数据标准 v1.0 技能插件。
    let pkg_src = tmp.path().join("pkg-ops-skills");
    write_file(
        &pkg_src,
        "myriad-plugin.toml",
        r#"[plugin]
name = "ops-skills"
version = "1.0.0"
description = "运维技能包"

[requires]
protocol = "^1.0"

[provides]
skills = "skills/"
"#,
    );
    write_file(
        &pkg_src,
        "skills/deploy/SKILL.md",
        "---\nname: 灰度发布\ndescription: 来自插件的灰度发布指南\n---\n先切 10% 流量。\n",
    );
    write_file(
        &pkg_src,
        "skills/dup.md",
        "---\nname: 发版\ndescription: 不应覆盖内置发版\n---\n重复定义\n",
    );

    host.install_dir(&pkg_src).await.unwrap();
    let st = host.enable("ops-skills", Some("1.0.0")).await.unwrap();
    assert_eq!(st.state, PluginState::Running);
    assert!(st.capabilities.contains(&"skills".to_string()));

    // 合并加载：内置 my-skills 优先，同时包含插件提供的「灰度发布」。
    let merged = host.load_skills();
    let names: Vec<&str> = merged.skills.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["发版", "灰度发布"]);
    assert_eq!(
        merged
            .skills
            .iter()
            .find(|s| s.name == "发版")
            .unwrap()
            .description,
        "内置发版流程"
    );

    // 3. 停用内置 my-skills：仅移除内置技能，v1.0 技能插件照常工作。
    host.disable(MY_SKILLS_PLUGIN_NAME).await.unwrap();
    assert!(!host.registry().has_any_for_plugin(MY_SKILLS_PLUGIN_NAME));
    let only_plugin = host.load_skills();
    let names_after: Vec<&str> = only_plugin.skills.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names_after, ["发版", "灰度发布"]);

    // 4. 停用 v1.0 技能插件：撤销表彻底清零，技能归空。
    host.disable("ops-skills").await.unwrap();
    assert!(!host.registry().has_any_for_plugin("ops-skills"));
    assert!(host.load_skills().skills.is_empty());

    // 5. 外部插件禁止抢注内置保留名称（my-skills / legacy-mcp-*）。
    let bad_skills = tmp.path().join("bad-my-skills");
    write_file(
        &bad_skills,
        "myriad-plugin.toml",
        r#"[plugin]
name = "my-skills"
version = "1.0.0"

[requires]
protocol = "^1.0"

[provides]
skills = "skills/"
"#,
    );
    assert!(host.install_dir(&bad_skills).await.is_err());
    assert!(host.enable(MY_SKILLS_PLUGIN_NAME, None).await.is_err());
    assert!(host.remove(MY_SKILLS_PLUGIN_NAME, false).await.is_err());
    assert!(host.remove("legacy-mcp-demo", false).await.is_err());

    host.shutdown_all().await;
}

#[tokio::test]
async fn v1_mcp_tool_plugin_connects_executes_and_unwinds_on_disable() {
    let tmp = tempfile::tempdir().unwrap();
    let workdir = tmp.path().join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let host = PluginHost::new(tmp.path().join("plugins"), HostConfig::default());

    let bin_json = serde_json::to_string(test_plugin_bin()).unwrap();
    let pkg_src = tmp.path().join("pkg-calc-tools");
    write_file(
        &pkg_src,
        "myriad-plugin.toml",
        &format!(
            r#"[plugin]
name = "calc-tools"
version = "1.0.0"
description = "标准 MCP 工具插件"

[requires]
protocol = "^1.0"

[provides]
tools = {{ command = [{bin_json}, "--mcp"] }}
"#
        ),
    );

    host.install_dir(&pkg_src).await.unwrap();
    let st = host.enable("calc-tools", Some("1.0.0")).await.unwrap();
    assert_eq!(st.state, PluginState::Running);
    assert!(st.capabilities.contains(&"tools".to_string()));

    // 工具已通过标准 MCP 协议接入 PluginHost::tools()，且 mcp_infos / mcp_specs 均可观测。
    let tools = host.tools();
    let add_tool = tools
        .iter()
        .find(|t| t.name() == "mcp__calc-tools__add")
        .expect("v1 MCP tool mcp__calc-tools__add should be registered");
    let ctx = ToolCtx::new(Fence::new(&workdir, &[]).unwrap());
    let answer = add_tool
        .call(json!({ "a": 19, "b": 23 }), &ctx)
        .await
        .unwrap();
    assert_eq!(answer, "42");

    let infos = host.mcp_infos();
    assert!(infos.iter().any(|i| i.name == "calc-tools"
        && i.state == McpState::Ready
        && i.tools.contains(&"add".into())));
    assert!(host.mcp_specs().iter().any(|s| s.name == "calc-tools"));

    // 停用插件后：工具立即从注册表消失，旧工具句柄调用直接返回退役错误，零残留。
    host.disable("calc-tools").await.unwrap();
    assert!(!host.registry().has_any_for_plugin("calc-tools"));
    assert!(host.tools().is_empty());
    assert!(host.mcp_infos().is_empty());
    assert!(host.mcp_specs().is_empty());
    let stale_err = add_tool
        .call(json!({ "a": 1, "b": 2 }), &ctx)
        .await
        .unwrap_err();
    assert!(
        stale_err.0.contains("热重载或停用"),
        "退役后的 MCP 工具调用应报错：{stale_err}"
    );

    host.shutdown_all().await;
}

#[tokio::test]
async fn legacy_mcp_servers_register_as_plugins_and_support_disable_and_reload() {
    let tmp = tempfile::tempdir().unwrap();
    let host = PluginHost::new(tmp.path().join("plugins"), HostConfig::default());
    let cancel = CancellationToken::new();

    let server = demo_mcp_server("demo", &["add"]);
    let added = host
        .connect_legacy_mcp(server.clone(), cancel.clone())
        .await
        .unwrap();
    assert_eq!(added, ["echo", "add", "fail", "wait", "quit"]);

    // 老配置 [mcp.demo] 自动以 legacy-mcp-demo 出现在 PluginHost::status() 与 tools() 中。
    let pname = legacy_mcp_plugin_name("demo");
    assert_eq!(pname, "legacy-mcp-demo");
    let st = host
        .status()
        .into_iter()
        .find(|s| s.name == pname)
        .expect("legacy MCP plugin status should exist");
    assert_eq!(st.state, PluginState::Running);
    assert_eq!(st.capabilities, vec!["tools"]);
    assert!(host.tools().iter().any(|t| t.name() == "mcp__demo__add"));

    // 重复连接同名服务被拒，保持原有错误语义。
    let dup = host
        .connect_legacy_mcp(demo_mcp_server("demo", &[]), cancel.clone())
        .await
        .unwrap_err();
    assert!(dup.0.contains("已经有一个叫「demo」"));

    // 停用该兼容 MCP 插件：立即撤销工具、退役连接并更新状态为 Disabled。
    host.disable(&pname).await.unwrap();
    assert!(!host.registry().has_any_for_plugin(&pname));
    assert!(host.tools().is_empty());
    assert!(host.mcp_infos().is_empty());
    let disabled = host.status().into_iter().find(|s| s.name == pname).unwrap();
    assert_eq!(disabled.state, PluginState::Disabled);

    // 模拟热重载：递增代际并清理旧 Disabled 状态，随后新代际可正常重新接入。
    let (new_gen, prev) = host.begin_legacy_mcp_reload(vec![]);
    assert!(prev.is_empty());
    assert!(host.status().iter().all(|s| s.name != pname));
    let readded = host
        .connect_legacy_mcp_in_gen(demo_mcp_server("demo", &[]), new_gen, cancel)
        .await
        .unwrap();
    assert_eq!(readded.len(), 5);
    assert_eq!(host.mcp_infos().len(), 1);

    host.shutdown_all().await;
    assert!(host.tools().is_empty());
}
