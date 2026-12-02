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

#[tokio::test]
async fn http_tool_plugin_enforces_network_permissions() {
    let tmp = tempfile::tempdir().unwrap();
    let host = PluginHost::new(tmp.path().join("plugins"), HostConfig::default());

    // 1. 默认 network = false 时，远程 HTTP MCP 工具插件必须被拒绝。
    let denied_src = tmp.path().join("pkg-net-denied");
    write_file(
        &denied_src,
        "myriad-plugin.toml",
        r#"[plugin]
name = "net-denied-tools"
version = "1.0.0"

[requires]
protocol = "^1.0"

[provides]
tools = { url = "https://api.example.com/mcp" }
"#,
    );
    host.install_dir(&denied_src).await.unwrap();
    let err = host
        .enable("net-denied-tools", Some("1.0.0"))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("network"),
        "未授权网络时必须拒绝 HTTP MCP 插件：{err}"
    );

    // 2. 指定白名单域名时，连接不在白名单中的主机必须被拒绝。
    let mismatch_src = tmp.path().join("pkg-net-mismatch");
    write_file(
        &mismatch_src,
        "myriad-plugin.toml",
        r#"[plugin]
name = "net-mismatch-tools"
version = "1.0.0"

[requires]
protocol = "^1.0"

[provides]
tools = { url = "https://evil.other.org/mcp" }

[permissions]
network = ["api.example.com"]
"#,
    );
    host.install_dir(&mismatch_src).await.unwrap();
    let err2 = host
        .enable("net-mismatch-tools", Some("1.0.0"))
        .await
        .unwrap_err();
    assert!(
        err2.to_string().contains("evil.other.org"),
        "非白名单域名的 HTTP MCP 插件必须被拒绝：{err2}"
    );

    host.shutdown_all().await;
}

#[tokio::test]
async fn mcp_tool_plugin_enforces_resource_limits_and_preserves_package_checksum_across_restarts() {
    // 场景 A：运行期向 cwd 写入文件（如 Python __pycache__）不得破坏安装包目录 SHA-256 校验，
    // 第二次全新启动 load() 仍通过；篡改已安装原文件则必然检出失败。
    {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_dir = tmp.path().join("plugins");
        let bin_json = serde_json::to_string(test_plugin_bin()).unwrap();
        let pkg_src = tmp.path().join("pkg-cache-writer");
        write_file(
            &pkg_src,
            "myriad-plugin.toml",
            &format!(
                r#"[plugin]
name = "cache-writer"
version = "1.0.0"

[requires]
protocol = "^1.0"

[provides]
tools = {{ command = [{bin_json}, "--mcp", "--mcp-write-cwd", "__pycache__/helper.pyc"] }}
"#
            ),
        );
        write_file(&pkg_src, "helper.py", "VALUE = 1\n");

        let host1 = PluginHost::new(&plugins_dir, HostConfig::default());
        host1.install_dir(&pkg_src).await.unwrap();
        let st1 = host1.enable("cache-writer", Some("1.0.0")).await.unwrap();
        assert_eq!(st1.state, PluginState::Running);
        // 不可变安装包目录内绝不能出现运行期生成的 __pycache__。
        assert!(
            !plugins_dir.join("cache-writer/1.0.0/__pycache__").exists(),
            "运行期写入必须隔离在 .runtime，不得污染不可变安装包目录"
        );
        host1.shutdown_all().await;

        // 第二次启动（全新宿主从 plugins.lock 恢复）：校验和保持完整，照常 Running。
        let host2 = PluginHost::new(&plugins_dir, HostConfig::default());
        let loaded = host2.load().await.unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].state, PluginState::Running);
        host2.shutdown_all().await;

        // 篡改安装包内原文件后，第三次启动必须因 SHA-256 不一致拒绝加载。
        std::fs::write(
            plugins_dir.join("cache-writer/1.0.0/helper.py"),
            "TAMPERED\n",
        )
        .unwrap();
        let host3 = PluginHost::new(&plugins_dir, HostConfig::default());
        let tampered = host3.load().await.unwrap();
        assert_eq!(tampered.len(), 1);
        assert_eq!(tampered[0].state, PluginState::Failed);
        assert!(tampered[0].detail.contains("SHA-256"));
        host3.shutdown_all().await;
    }

    // 场景 B：仅提供 tools 能力的 MCP 插件若子进程树超过 max_processes，必须被资源巡检强杀并撤销工具。
    {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = HostConfig::default();
        cfg.fault_policy.auto_restart = false;
        cfg.fault_policy.resource_poll_interval = std::time::Duration::from_millis(80);
        let host = PluginHost::new(tmp.path().join("plugins"), cfg);

        let bin_json = serde_json::to_string(test_plugin_bin()).unwrap();
        let pkg_src = tmp.path().join("pkg-forking-mcp");
        write_file(
            &pkg_src,
            "myriad-plugin.toml",
            &format!(
                r#"[plugin]
name = "forking-mcp"
version = "1.0.0"

[requires]
protocol = "^1.0"

[provides]
tools = {{ command = [{bin_json}, "--mcp", "--mcp-fork", "2"] }}

[limits]
max_processes = 1
"#
            ),
        );

        host.install_dir(&pkg_src).await.unwrap();
        host.enable("forking-mcp", Some("1.0.0")).await.unwrap();

        // 在资源巡检触发强杀前发起一个阻塞在途调用（wait 10s），验证强杀能立刻释放进程树并解除在途调用阻塞。
        let workdir = tmp.path().join("work");
        std::fs::create_dir_all(&workdir).unwrap();
        let wait_tool = host
            .tools()
            .into_iter()
            .find(|t| t.name() == "mcp__forking-mcp__wait")
            .expect("mcp__forking-mcp__wait should exist");
        let inflight_call = tokio::spawn(async move {
            let ctx = ToolCtx::new(Fence::new(&workdir, &[]).unwrap());
            wait_tool.call(json!({ "ms": 10_000 }), &ctx).await
        });

        let mut killed = false;
        for _ in 0..80 {
            let st = host.status().into_iter().find(|s| s.name == "forking-mcp");
            if st.as_ref().is_some_and(|s| s.state == PluginState::Failed)
                && !host.registry().has_any_for_plugin("forking-mcp")
            {
                killed = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(
            killed,
            "超限的 MCP 工具插件必须被资源巡检强杀并彻底撤销工具"
        );
        let call_res = tokio::time::timeout(std::time::Duration::from_secs(3), inflight_call)
            .await
            .expect("超限强杀后在途 MCP 调用必须在 3 秒内立刻解除阻塞，不能挂到 10 秒")
            .unwrap();
        assert!(
            call_res.is_err(),
            "被资源巡检强杀的在途 MCP 调用应返回错误：{call_res:?}"
        );
        host.shutdown_all().await;
    }
}

#[tokio::test]
async fn relative_plugins_dir_still_exposes_enabled_skill_plugin() {
    let cwd = std::env::current_dir().unwrap();
    let tmp = tempfile::Builder::new()
        .prefix("sa-rel-skills-")
        .tempdir_in(&cwd)
        .unwrap();
    let rel_plugins = tmp.path().strip_prefix(&cwd).unwrap().join("plugins");
    let host = PluginHost::new(&rel_plugins, HostConfig::default());

    let pkg_src = tmp.path().join("pkg-rel-skills");
    write_file(
        &pkg_src,
        "myriad-plugin.toml",
        r#"[plugin]
name = "rel-skills"
version = "1.0.0"

[requires]
protocol = "^1.0"

[provides]
skills = "skills/"
"#,
    );
    write_file(
        &pkg_src,
        "skills/hello.md",
        "---\nname: 相对路径技能\ndescription: 相对数据目录下必须可见\n---\n正文。\n",
    );

    host.install_dir(&pkg_src).await.unwrap();
    host.enable("rel-skills", Some("1.0.0")).await.unwrap();
    let names: Vec<String> = host
        .load_skills()
        .skills
        .into_iter()
        .map(|s| s.name)
        .collect();
    assert_eq!(
        names,
        vec!["相对路径技能".to_string()],
        "相对路径 plugins_dir 下已启用技能插件不能被 containment 误过滤"
    );
    host.shutdown_all().await;
}

#[tokio::test]
async fn conflicting_mcp_plugin_and_legacy_server_route_consistently_even_past_nine_tools() {
    let tmp = tempfile::tempdir().unwrap();
    let host = PluginHost::new(tmp.path().join("plugins"), HostConfig::default());
    let cancel = CancellationToken::new();

    // 1. 先启用两个标准 v1.0 工具插件（共 10 个工具，跨过 tool_9 -> tool_10 字典序边界）。
    let bin_json = serde_json::to_string(test_plugin_bin()).unwrap();
    for pname in ["alpha-tools", "shared-tools"] {
        let pkg_src = tmp.path().join(format!("pkg-{pname}"));
        write_file(
            &pkg_src,
            "myriad-plugin.toml",
            &format!(
                r#"[plugin]
name = "{pname}"
version = "1.0.0"

[requires]
protocol = "^1.0"

[provides]
tools = {{ command = [{bin_json}, "--mcp"] }}
"#
            ),
        );
        host.install_dir(&pkg_src).await.unwrap();
        host.enable(pname, Some("1.0.0")).await.unwrap();
    }

    // 2. 后接入同名老配置 `[mcp.shared-tools]`（带 auto_approve=["add"]），其内部 tool ID > 10。
    let legacy_spec = sa_tools::mcp::McpSpec {
        name: "shared-tools".into(),
        command: test_plugin_bin().into(),
        args: vec!["--mcp".into()],
        auto_approve: vec!["add".into()],
        ..Default::default()
    };
    host.set_legacy_mcp_specs(vec![legacy_spec]);
    host.connect_legacy_mcp(demo_mcp_server("shared-tools", &["add"]), cancel)
        .await
        .unwrap();

    // 3. 验证碰撞策略完全一致：
    //    - `mcp_specs()` 中 `shared-tools` 取老配置（auto_approve 含 "add"）；
    //    - `tools()` 中第一个 `mcp__shared-tools__add` 同样来自老配置（无需审批，Permission::Allow）。
    let specs = host.mcp_specs();
    let shared_spec = specs.iter().find(|s| s.name == "shared-tools").unwrap();
    assert_eq!(shared_spec.auto_approve, vec!["add"]);

    let workdir = tmp.path().join("work");
    std::fs::create_dir_all(&workdir).unwrap();
    let ctx = ToolCtx::new(Fence::new(&workdir, &[]).unwrap());
    let first_add = host
        .tools()
        .into_iter()
        .find(|t| t.name() == "mcp__shared-tools__add")
        .unwrap();
    assert!(
        matches!(
            first_add
                .check_permission(&json!({ "a": 1, "b": 2 }), &ctx)
                .await,
            sa_tools::Permission::Allow
        ),
        "同名冲突时 PluginHost::tools() 与 mcp_specs() 必须一致优先老配置 [mcp.*]"
    );

    host.shutdown_all().await;
}

#[cfg(unix)]
#[tokio::test]
async fn skill_plugin_cannot_expose_host_files_via_symlinks() {
    let tmp = tempfile::tempdir().unwrap();
    let host_secret = tmp.path().join("host-secret.md");
    std::fs::write(&host_secret, "# 宿主机密\n\n绝对不能暴露给 Bot。\n").unwrap();

    let plugins_dir = tmp.path().join("plugins");
    let host = PluginHost::new(&plugins_dir, HostConfig::default());

    let pkg_src = tmp.path().join("pkg-safe-skills");
    write_file(
        &pkg_src,
        "myriad-plugin.toml",
        r#"[plugin]
name = "safe-skills"
version = "1.0.0"

[requires]
protocol = "^1.0"

[provides]
skills = "skills/"
"#,
    );
    write_file(&pkg_src, "skills/ok.md", "# 正常技能\n\n安全内容。\n");
    host.install_dir(&pkg_src).await.unwrap();
    host.enable("safe-skills", Some("1.0.0")).await.unwrap();

    // 即使启用后有人在技能目录内放置指向宿主机文件的符号链接，SkillSet 也必须忽略之。
    std::os::unix::fs::symlink(
        &host_secret,
        plugins_dir.join("safe-skills/1.0.0/skills/leak.md"),
    )
    .unwrap();
    let loaded = host.load_skills();
    let names: Vec<&str> = loaded.skills.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        ["ok"],
        "符号链接指向的宿主机文件绝不能被技能加载暴露"
    );

    host.shutdown_all().await;
}
