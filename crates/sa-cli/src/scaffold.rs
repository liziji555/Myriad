//! 插件开发脚手架与 `sa plugin test` 本地打包辅助（02 插件协议 第 10 节、05 接口 第 5 节）。
//!
//! - `sa plugin new <名字> --kind <能力> --lang <ts|py|rust>`
//!   在本地目录直接生成含有效 `myriad-plugin.toml`、对应语言 SDK 绑定与最小可运行示例的插件工程，
//!   不改代码即可通过 `sa plugin test`。

use anyhow::{bail, Context, Result};
use clap::ValueEnum;
use regex::Regex;
use sa_protocol::plugin::PLUGIN_NAME_REGEX;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PluginKind {
    Hook,
    Observer,
    Channel,
    Model,
    Memory,
    Tools,
}

impl PluginKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hook => "hook",
            Self::Observer => "observer",
            Self::Channel => "channel",
            Self::Model => "model",
            Self::Memory => "memory",
            Self::Tools => "tools",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PluginLang {
    #[value(alias = "typescript", alias = "js")]
    Ts,
    #[value(alias = "python")]
    Py,
    #[value(alias = "rs")]
    Rust,
}

impl PluginLang {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ts => "ts",
            Self::Py => "py",
            Self::Rust => "rust",
        }
    }
}

fn render_vendored_rust_sdk_cargo() -> String {
    include_str!("../../../sdk/rust/Cargo.toml")
        .replace("[workspace]\n", "")
        .replace("[workspace]\r\n", "")
        .replace("[workspace]", "")
}

const TS_SDK_FILES: &[(&str, &str)] = &[
    (
        "package.json",
        include_str!("../../../sdk/typescript/package.json"),
    ),
    (
        "src/generated.d.ts",
        include_str!("../../../sdk/typescript/src/generated.d.ts"),
    ),
    (
        "src/generated.js",
        include_str!("../../../sdk/typescript/src/generated.js"),
    ),
    (
        "src/validate.d.ts",
        include_str!("../../../sdk/typescript/src/validate.d.ts"),
    ),
    (
        "src/validate.js",
        include_str!("../../../sdk/typescript/src/validate.js"),
    ),
    (
        "src/index.d.ts",
        include_str!("../../../sdk/typescript/src/index.d.ts"),
    ),
    (
        "src/index.js",
        include_str!("../../../sdk/typescript/src/index.js"),
    ),
];

const PY_SDK_FILES: &[(&str, &str)] = &[
    (
        "__init__.py",
        include_str!("../../../sdk/python/src/myriad_plugin/__init__.py"),
    ),
    (
        "_generated.py",
        include_str!("../../../sdk/python/src/myriad_plugin/_generated.py"),
    ),
    (
        "errors.py",
        include_str!("../../../sdk/python/src/myriad_plugin/errors.py"),
    ),
    (
        "validate.py",
        include_str!("../../../sdk/python/src/myriad_plugin/validate.py"),
    ),
    (
        "runtime.py",
        include_str!("../../../sdk/python/src/myriad_plugin/runtime.py"),
    ),
    (
        "mcp.py",
        include_str!("../../../sdk/python/src/myriad_plugin/mcp.py"),
    ),
];

const RUST_SDK_FILES: &[(&str, &str)] = &[
    ("Cargo.toml", include_str!("../../../sdk/rust/Cargo.toml")),
    ("src/lib.rs", include_str!("../../../sdk/rust/src/lib.rs")),
    ("src/json.rs", include_str!("../../../sdk/rust/src/json.rs")),
    (
        "src/generated.rs",
        include_str!("../../../sdk/rust/src/generated.rs"),
    ),
    (
        "src/runtime.rs",
        include_str!("../../../sdk/rust/src/runtime.rs"),
    ),
    ("src/mcp.rs", include_str!("../../../sdk/rust/src/mcp.rs")),
];

/// 生成插件工程并返回目标根目录路径。
pub fn create_plugin_project(
    name: &str,
    kind: PluginKind,
    lang: PluginLang,
    target_dir: Option<&Path>,
    force: bool,
) -> Result<PathBuf> {
    let re = Regex::new(PLUGIN_NAME_REGEX).expect("valid plugin name regex");
    if !re.is_match(name) {
        bail!(
            "插件名「{name}」不合法：必须符合 `{PLUGIN_NAME_REGEX}`（小写字母开头，仅含小写字母、数字和连字符，长度 2–41）"
        );
    }
    if sa_plugin::is_reserved_builtin_plugin(name) {
        bail!("插件名「{name}」为 Myriad 内置保留名称，请换一个名字");
    }

    let root = target_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(name));

    if root.exists() {
        if !root.is_dir() {
            bail!("目标路径 {} 已存在且不是目录", root.display());
        }
        let non_empty = std::fs::read_dir(&root)?.next().is_some();
        if non_empty && !force {
            bail!(
                "目录 {} 非空；请换一个目录或加 --force 覆盖生成",
                root.display()
            );
        }
    }
    std::fs::create_dir_all(&root)
        .with_context(|| format!("创建插件目录 {} 失败", root.display()))?;

    let command = render_command(name, lang);
    let manifest = render_manifest(name, kind, &command);
    write_project_file(&root, "myriad-plugin.toml", &manifest)?;
    write_project_file(&root, "README.md", &render_readme(name, kind, lang))?;

    match lang {
        PluginLang::Ts => {
            write_project_file(&root, "package.json", &render_ts_package_json(name))?;
            write_project_file(&root, "tsconfig.json", TS_PLUGIN_TSCONFIG)?;
            write_project_file(&root, "src/index.ts", &render_ts_entry(name, kind))?;
            write_embedded_tree(&root.join("node_modules/@myriad/plugin-sdk"), TS_SDK_FILES)?;
        }
        PluginLang::Py => {
            write_project_file(&root, "pyproject.toml", &render_py_pyproject(name))?;
            write_project_file(&root, "plugin.py", &render_py_entry(name, kind))?;
            write_embedded_tree(&root.join("vendor/myriad_plugin"), PY_SDK_FILES)?;
        }
        PluginLang::Rust => {
            write_project_file(&root, "Cargo.toml", &render_rust_cargo_toml(name))?;
            write_project_file(&root, "src/main.rs", &render_rust_entry(name, kind))?;
            let sdk_root = root.join("vendor/myriad-plugin-sdk");
            write_embedded_tree(&sdk_root, RUST_SDK_FILES)?;
            write_project_file(&sdk_root, "Cargo.toml", &render_vendored_rust_sdk_cargo())?;
        }
    }

    Ok(root)
}

/// 若插件目录包含未预构建的 `Cargo.toml` Rust 工程，将其复制到临时目录（排除 `target/` 与 `.git/`），
/// 执行 `cargo build` 并把产物放到清单期望的相对路径后返回该可测目录与临时守卫。
pub fn prepare_dir_for_compat_test(
    plugin_dir: &Path,
) -> Result<(PathBuf, Option<tempfile::TempDir>)> {
    let cargo_toml = plugin_dir.join("Cargo.toml");
    let manifest_toml = plugin_dir.join("myriad-plugin.toml");
    if !cargo_toml.is_file() || !manifest_toml.is_file() {
        return Ok((plugin_dir.to_path_buf(), None));
    }

    let manifest = sa_plugin::load_manifest(plugin_dir)?;
    let Some(rel_cmd) = primary_relative_bin(&manifest) else {
        return Ok((plugin_dir.to_path_buf(), None));
    };

    // 安全边界：严格校验清单相对命令路径，拒绝任何 `..`、绝对根目录或盘符，防止覆盖暂存目录之外的文件。
    let safe_rel = validate_safe_rel_bin_path(&rel_cmd)?;

    // 若开发者目录里已经存在打包后的可执行文件，直接原样测它，绝不用调试构建覆盖掉已发布产物。
    if existing_packaged_binary(plugin_dir, &safe_rel).is_some() {
        return Ok((plugin_dir.to_path_buf(), None));
    }

    let tmp = tempfile::tempdir().context("创建 Rust 插件兼容测试临时目录失败")?;
    let staged_src = tmp.path().join("staged");
    let target_dir = tmp.path().join("target");
    copy_dir_skipping_build(plugin_dir, &staged_src)?;

    let mut cmd = Command::new("cargo");
    cmd.arg("build")
        .arg("--offline")
        .arg("--manifest-path")
        .arg(staged_src.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target_dir);
    let output = cmd
        .output()
        .context("调用 `cargo build` 构建 Rust 插件失败")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        bail!("Rust 插件编译失败：\n{stdout}\n{stderr}");
    }

    let bin_name = format!("{}{}", manifest.plugin.name, std::env::consts::EXE_SUFFIX);
    let built_bin = target_dir.join("debug").join(&bin_name);
    if !built_bin.is_file() {
        bail!("未找到编译产物 {}", built_bin.display());
    }

    let mut dest_path = staged_src.join(&safe_rel);
    if !std::env::consts::EXE_SUFFIX.is_empty() && dest_path.extension().is_none() {
        dest_path.set_extension("exe");
    }
    if !dest_path.starts_with(&staged_src) {
        bail!("非法插件命令路径「{rel_cmd}」超出暂存目录边界");
    }
    if let Some(parent) = dest_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::copy(&built_bin, &dest_path)
        .with_context(|| format!("复制编译产物到 {} 失败", dest_path.display()))?;

    Ok((staged_src, Some(tmp)))
}

fn validate_safe_rel_bin_path(raw: &str) -> Result<PathBuf> {
    let stripped = raw.trim_start_matches("./").trim_start_matches(".\\");
    if stripped.is_empty() {
        bail!("插件命令相对路径不能为空：「{raw}」");
    }
    let mut clean = PathBuf::new();
    for comp in Path::new(stripped).components() {
        match comp {
            std::path::Component::Normal(part) => clean.push(part),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir
            | std::path::Component::RootDir
            | std::path::Component::Prefix(_) => {
                bail!("插件命令路径「{raw}」包含不允许的父目录或绝对路径成分");
            }
        }
    }
    if clean.as_os_str().is_empty() {
        bail!("插件命令相对路径无效：「{raw}」");
    }
    Ok(clean)
}

fn existing_packaged_binary(plugin_dir: &Path, safe_rel: &Path) -> Option<PathBuf> {
    let direct = plugin_dir.join(safe_rel);
    if direct.is_file() {
        return Some(direct);
    }
    if !std::env::consts::EXE_SUFFIX.is_empty() && safe_rel.extension().is_none() {
        let with_exe = direct.with_extension("exe");
        if with_exe.is_file() {
            return Some(with_exe);
        }
    }
    None
}

fn primary_relative_bin(manifest: &sa_protocol::plugin::PluginManifest) -> Option<String> {
    let ep_cmds = [
        manifest
            .provides
            .hooks
            .as_ref()
            .and_then(|e| e.command.as_ref()),
        manifest
            .provides
            .observer
            .as_ref()
            .and_then(|e| e.command.as_ref()),
        manifest
            .provides
            .channel
            .as_ref()
            .and_then(|e| e.command.as_ref()),
        manifest
            .provides
            .model
            .as_ref()
            .and_then(|e| e.command.as_ref()),
        manifest
            .provides
            .memory
            .as_ref()
            .and_then(|e| e.command.as_ref()),
        manifest
            .provides
            .tools
            .as_ref()
            .and_then(|e| e.command.as_ref()),
    ];
    for cmd in ep_cmds.into_iter().flatten() {
        if let Some(first) = cmd.first() {
            if first.starts_with("./") || first.starts_with("bin/") || first.starts_with("target/")
            {
                return Some(first.clone());
            }
        }
    }
    None
}

fn copy_dir_skipping_build(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(name_str.as_ref(), "target" | ".git") {
            continue;
        }
        let from = entry.path();
        let to = dst.join(&name);
        let ft = entry.file_type()?;
        if ft.is_dir() {
            copy_dir_skipping_build(&from, &to)?;
        } else if ft.is_file() {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

fn write_project_file(root: &Path, rel: &str, content: &str) -> Result<()> {
    let full = root.join(rel);
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&full, content).with_context(|| format!("写入 {} 失败", full.display()))?;
    Ok(())
}

fn write_embedded_tree(base: &Path, files: &[(&str, &str)]) -> Result<()> {
    for (rel, content) in files {
        write_project_file(base, rel, content)?;
    }
    Ok(())
}

fn probe_python_command() -> &'static str {
    let candidates = if cfg!(windows) {
        ["python", "python3"]
    } else {
        ["python3", "python"]
    };
    for cand in candidates {
        if Command::new(cand)
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return cand;
        }
    }
    if cfg!(windows) {
        "python"
    } else {
        "python3"
    }
}

fn render_command(name: &str, lang: PluginLang) -> Vec<String> {
    match lang {
        PluginLang::Ts => vec!["node".into(), "src/index.ts".into()],
        PluginLang::Py => vec![probe_python_command().into(), "plugin.py".into()],
        PluginLang::Rust => vec![format!("./bin/{name}{}", std::env::consts::EXE_SUFFIX)],
    }
}

fn render_manifest(name: &str, kind: PluginKind, command: &[String]) -> String {
    let cmd_toml = format!(
        "[{}]",
        command
            .iter()
            .map(|c| format!("{c:?}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let provides_line = match kind {
        PluginKind::Hook => format!(
            "hooks = {{ command = {cmd_toml}, events = [\"pre_tool_use\", \"post_tool_use\", \"turn_end\", \"node_end\", \"task_end\", \"plan_updated\"], priority = 100 }}"
        ),
        PluginKind::Observer => format!("observer = {{ command = {cmd_toml} }}"),
        PluginKind::Channel => format!("channel = {{ command = {cmd_toml} }}"),
        PluginKind::Model => format!("model = {{ command = {cmd_toml} }}"),
        PluginKind::Memory => format!("memory = {{ command = {cmd_toml} }}"),
        PluginKind::Tools => format!("tools = {{ command = {cmd_toml} }}"),
    };

    format!(
        r#"[plugin]
name = "{name}"
version = "0.1.0"
description = "Myriad {kind_str} 插件"
license = "MIT"
origin = "human"

[requires]
protocol = "^1.0"

[provides]
{provides_line}

[permissions]
read = ["data"]
write = ["data"]
exec = false
network = false
secrets = []
trace = {{ read = false }}

[limits]
memory_mb = 256
timeout_secs = 30
max_processes = 8

[config]
greeting = {{ type = "string", default = "hello-from-{name}", label = "问候语", description = "脚手架生成的示例配置项" }}
"#,
        kind_str = kind.as_str()
    )
}

fn render_readme(name: &str, kind: PluginKind, lang: PluginLang) -> String {
    let run_hint = match lang {
        PluginLang::Ts => "运行 `sa plugin test .`（直接由 Node.js 运行 `src/index.ts`）。",
        PluginLang::Py => "运行 `sa plugin test .`（直接使用 Python 3 运行 `plugin.py`）。",
        PluginLang::Rust => {
            "开发期直接运行 `sa plugin test .` 会自动编译测试；打包发布前请执行 `cargo build --release` 并复制产物到 `bin/`。"
        }
    };
    format!(
        "# {name}\n\n使用 `sa plugin new` 生成的 Myriad 插件（能力：`{}`，语言：`{}`）。\n\n## 本地验证\n\n{}\n\n## 安装到本机 Myriad\n\n```bash\nsa plugin install .\n```\n",
        kind.as_str(),
        lang.as_str(),
        run_hint
    )
}

fn render_ts_package_json(name: &str) -> String {
    format!(
        r#"{{
  "name": "myriad-plugin-{name}",
  "version": "0.1.0",
  "private": true,
  "type": "module",
  "scripts": {{
    "start": "node src/index.ts"
  }},
  "dependencies": {{
    "@myriad/plugin-sdk": "0.1.0"
  }}
}}
"#
    )
}

const TS_PLUGIN_TSCONFIG: &str = r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "NodeNext",
    "moduleResolution": "NodeNext",
    "strict": true,
    "noEmit": true,
    "skipLibCheck": true,
    "erasableSyntaxOnly": true
  },
  "include": ["src/**/*.ts"]
}
"#;

fn render_ts_entry(name: &str, kind: PluginKind) -> String {
    match kind {
        PluginKind::Hook => format!(
            r#"import {{ definePlugin, HOOK_EVENTS }} from "@myriad/plugin-sdk";

const server = definePlugin({{
  name: "{name}",
  version: "0.1.0",
  hook: {{
    events: [...HOOK_EVENTS],
    async run(params, ctx) {{
      const greeting = typeof ctx.config.greeting === "string"
        ? ctx.config.greeting
        : "hello-from-{name}";
      return {{
        decision: "annotate",
        message: `${{greeting}} (${{params.event}})`,
      }};
    }},
  }},
}});

await server.serve();
"#
        ),
        PluginKind::Observer => format!(
            r#"import {{ definePlugin }} from "@myriad/plugin-sdk";

const server = definePlugin({{
  name: "{name}",
  version: "0.1.0",
  observer: {{
    async judge(params) {{
      if (params.objective.verdict === "failure") {{
        return {{
          verdict: "failure",
          signatures: [],
          score: 0.0,
          notes: "objective check failed",
        }};
      }}
      return {{
        verdict: "success",
        signatures: [],
        score: 1.0,
        notes: "node passed observer check",
      }};
    }},
  }},
}});

await server.serve();
"#
        ),
        PluginKind::Channel => format!(
            r#"import {{ definePlugin }} from "@myriad/plugin-sdk";

let seq = 0;

const server = definePlugin({{
  name: "{name}",
  version: "0.1.0",
  channel: {{
    async status() {{
      return {{ state: "connected", detail: "{name} channel ready" }};
    }},
    async send(params) {{
      seq += 1;
      return {{ message_id: `{name}-${{params.conversation}}-${{seq}}` }};
    }},
  }},
}});

await server.serve();
"#
        ),
        PluginKind::Model => format!(
            r#"import {{ definePlugin }} from "@myriad/plugin-sdk";

const server = definePlugin({{
  name: "{name}",
  version: "0.1.0",
  model: {{
    async list() {{
      return {{
        models: [
          {{ id: "{name}-demo", context: 32768, tools: false, vision: false }},
        ],
      }};
    }},
    async complete(params, ctx) {{
      const lastUser = [...params.messages].reverse().find((m) => m.role === "user");
      const reply = `[{name}] echo: ${{lastUser?.content ?? ""}}`;
      ctx.progress({{ delta: {{ text: reply }} }});
      return {{
        text: reply,
        stop: "end_turn",
        tool_calls: [],
        usage: {{ input: 8, output: 8 }},
      }};
    }},
  }},
}});

await server.serve();
"#
        ),
        PluginKind::Memory => format!(
            r#"import {{ definePlugin }} from "@myriad/plugin-sdk";

const store = new Map<string, {{ id: string; kind: string; text: string; meta: Record<string, unknown> }}>();

const server = definePlugin({{
  name: "{name}",
  version: "0.1.0",
  memory: {{
    async put(params) {{
      store.set(params.id, {{
        id: params.id,
        kind: params.kind,
        text: params.text,
        meta: params.meta ?? {{}},
      }});
    }},
    async query(params) {{
      const needle = params.text.toLowerCase();
      const items = [...store.values()]
        .filter((item) => (!params.kind || item.kind === params.kind))
        .filter((item) => item.text.toLowerCase().includes(needle) || needle.length === 0)
        .slice(0, params.k)
        .map((item) => ({{
          id: item.id,
          text: item.text,
          score: 0.95,
          meta: item.meta,
        }}));
      return {{ items }};
    }},
    async delete(params) {{
      store.delete(params.id);
    }},
  }},
}});

await server.serve();
"#
        ),
        PluginKind::Tools => {
            let fn_name = format!("{}_echo", name.replace('-', "_"));
            format!(
                r#"import {{ defineMcpServer }} from "@myriad/plugin-sdk";

const server = defineMcpServer({{
  name: "{name}",
  version: "0.1.0",
  tools: [
    {{
      name: "{fn_name}",
      description: "示例 MCP 工具：原样回显输入文本",
      inputSchema: {{
        type: "object",
        properties: {{
          text: {{ type: "string", description: "要回显的文本" }},
        }},
        required: ["text"],
      }},
      annotations: {{
        readOnlyHint: true,
        destructiveHint: false,
        idempotentHint: true,
        openWorldHint: false,
      }},
      handler(args) {{
        const text = typeof args.text === "string" ? args.text : "";
        return `{name}: ${{text}}`;
      }},
    }},
  ],
}});

await server.serve();
"#
            )
        }
    }
}

fn render_py_pyproject(name: &str) -> String {
    format!(
        r#"[project]
name = "{name}"
version = "0.1.0"
description = "Myriad plugin {name}"
requires-python = ">=3.10"
dependencies = ["myriad-plugin>=0.1.0"]
"#
    )
}

fn render_py_entry(name: &str, kind: PluginKind) -> String {
    let prelude = r#"from __future__ import annotations

import os
import sys

try:
    import myriad_plugin  # noqa: F401
except ModuleNotFoundError:
    sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "vendor"))
"#;

    let body = match kind {
        PluginKind::Hook => format!(
            r#"from myriad_plugin import HOOK_EVENTS, PluginServer

server = PluginServer("{name}", "0.1.0")


def handle_hook(params, ctx):
    greeting = ctx.config.get("greeting", "hello-from-{name}")
    return {{
        "decision": "annotate",
        "message": f"{{greeting}} ({{params['event']}})",
    }}


server.on_hook(list(HOOK_EVENTS), handle_hook)

if __name__ == "__main__":
    server.serve()
"#
        ),
        PluginKind::Observer => format!(
            r#"from myriad_plugin import PluginServer

server = PluginServer("{name}", "0.1.0")


def handle_judge(params, _ctx):
    if params["objective"]["verdict"] == "failure":
        return {{
            "verdict": "failure",
            "signatures": [],
            "score": 0.0,
            "notes": "objective check failed",
        }}
    return {{
        "verdict": "success",
        "signatures": [],
        "score": 1.0,
        "notes": "node passed observer check",
    }}


server.on_observer(handle_judge)

if __name__ == "__main__":
    server.serve()
"#
        ),
        PluginKind::Channel => format!(
            r#"from myriad_plugin import PluginServer

server = PluginServer("{name}", "0.1.0")
_seq = 0


def handle_send(params, _ctx):
    global _seq
    _seq += 1
    return {{"message_id": f"{name}-{{params['conversation']}}-{{_seq}}"}}


def handle_status(_params, _ctx):
    return {{"state": "connected", "detail": "{name} channel ready"}}


server.on_channel(send=handle_send, status=handle_status)

if __name__ == "__main__":
    server.serve()
"#
        ),
        PluginKind::Model => format!(
            r#"from myriad_plugin import PluginServer

server = PluginServer("{name}", "0.1.0")


def list_models(_params, _ctx):
    return {{
        "models": [
            {{"id": "{name}-demo", "context": 32768, "tools": False, "vision": False}}
        ]
    }}


def complete(params, ctx):
    last_user = ""
    for msg in reversed(params.get("messages", [])):
        if msg.get("role") == "user":
            last_user = msg.get("content", "")
            break
    reply = f"[{name}] echo: {{last_user}}"
    ctx.progress({{"delta": {{"text": reply}}}})
    return {{
        "text": reply,
        "stop": "end_turn",
        "tool_calls": [],
        "usage": {{"input": 8, "output": 8}},
    }}


server.on_model(list_models=list_models, complete=complete)

if __name__ == "__main__":
    server.serve()
"#
        ),
        PluginKind::Memory => format!(
            r#"from myriad_plugin import PluginServer

server = PluginServer("{name}", "0.1.0")
_store: dict[str, dict] = {{}}


def put_item(params, _ctx):
    _store[params["id"]] = {{
        "id": params["id"],
        "kind": params["kind"],
        "text": params["text"],
        "meta": params.get("meta") or {{}},
    }}
    return {{}}


def query_items(params, _ctx):
    needle = params["text"].lower()
    kind = params.get("kind")
    hits = []
    for item in _store.values():
        if kind and item["kind"] != kind:
            continue
        if needle and needle not in item["text"].lower():
            continue
        hits.append(
            {{
                "id": item["id"],
                "text": item["text"],
                "score": 0.95,
                "meta": item["meta"],
            }}
        )
    return {{"items": hits[: params["k"]]}}


def delete_item(params, _ctx):
    _store.pop(params["id"], None)
    return {{}}


server.on_memory(put=put_item, query=query_items, delete=delete_item)

if __name__ == "__main__":
    server.serve()
"#
        ),
        PluginKind::Tools => {
            let fn_name = format!("{}_echo", name.replace('-', "_"));
            format!(
                r#"from myriad_plugin import McpServer

mcp = McpServer("{name}", "0.1.0")
mcp.add_tool(
    "{fn_name}",
    "示例 MCP 工具：原样回显输入文本",
    {{
        "type": "object",
        "properties": {{"text": {{"type": "string", "description": "要回显的文本"}}}},
        "required": ["text"],
    }},
    lambda args: f"{name}: {{args.get('text', '')}}",
    annotations={{
        "readOnlyHint": True,
        "destructiveHint": False,
        "idempotentHint": True,
        "openWorldHint": False,
    }},
)

if __name__ == "__main__":
    mcp.serve()
"#
            )
        }
    };

    format!("{prelude}\n{body}")
}

fn render_rust_cargo_toml(name: &str) -> String {
    format!(
        r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2021"

[workspace]

[dependencies]
myriad-plugin-sdk = {{ path = "vendor/myriad-plugin-sdk" }}
"#
    )
}

fn render_rust_entry(name: &str, kind: PluginKind) -> String {
    match kind {
        PluginKind::Hook => format!(
            r#"use myriad_plugin_sdk::{{HookDecision, HookEvent, HookRunResult, JsonValue, PluginServer}};

fn main() {{
    let server = PluginServer::new("{name}", "0.1.0").on_hook(
        vec![
            HookEvent::PreToolUse,
            HookEvent::PostToolUse,
            HookEvent::TurnEnd,
            HookEvent::NodeEnd,
            HookEvent::TaskEnd,
            HookEvent::PlanUpdated,
        ],
        |params, ctx| {{
            let greeting = ctx
                .config
                .get("greeting")
                .and_then(JsonValue::as_str)
                .unwrap_or("hello-from-{name}");
            Ok(HookRunResult {{
                decision: HookDecision::Annotate,
                message: Some(format!("{{greeting}} ({{}})", params.event.as_str())),
            }})
        }},
    );
    server.serve().expect("plugin server exited unexpectedly");
}}
"#
        ),
        PluginKind::Observer => format!(
            r#"use myriad_plugin_sdk::{{ObserverJudgeResult, ObserverVerdict, PluginServer}};

fn main() {{
    let server = PluginServer::new("{name}", "0.1.0").on_observer(|params, _ctx| {{
        if params.objective.verdict == ObserverVerdict::Failure {{
            return Ok(ObserverJudgeResult {{
                verdict: ObserverVerdict::Failure,
                signatures: vec![],
                score: Some(0.0),
                notes: Some("objective check failed".into()),
            }});
        }}
        Ok(ObserverJudgeResult {{
            verdict: ObserverVerdict::Success,
            signatures: vec![],
            score: Some(1.0),
            notes: Some("node passed observer check".into()),
        }})
    }});
    server.serve().expect("plugin server exited unexpectedly");
}}
"#
        ),
        PluginKind::Channel => format!(
            r#"use myriad_plugin_sdk::{{
    ChannelConnectionState, ChannelSendResult, ChannelStatusResult, PluginServer,
}};
use std::sync::atomic::{{AtomicU64, Ordering}};

fn main() {{
    let seq = AtomicU64::new(0);
    let server = PluginServer::new("{name}", "0.1.0").on_channel(
        move |params, _ctx| {{
            let id = seq.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(ChannelSendResult {{
                message_id: format!("{name}-{{}}-{{id}}", params.conversation),
            }})
        }},
        |_ctx| {{
            Ok(ChannelStatusResult {{
                state: ChannelConnectionState::Connected,
                detail: Some("{name} channel ready".into()),
            }})
        }},
    );
    server.serve().expect("plugin server exited unexpectedly");
}}
"#
        ),
        PluginKind::Model => format!(
            r#"use myriad_plugin_sdk::{{
    ModelCompleteResult, ModelDelta, ModelDescriptor, ModelListResult, ModelProgressData,
    ModelRole, ModelStopReason, ModelUsage, PluginServer,
}};

fn main() {{
    let server = PluginServer::new("{name}", "0.1.0").on_model(
        |_ctx| {{
            Ok(ModelListResult {{
                models: vec![ModelDescriptor {{
                    id: "{name}-demo".into(),
                    context: 32768,
                    tools: Some(false),
                    vision: Some(false),
                }}],
            }})
        }},
        |params, ctx| {{
            let prompt = params
                .messages
                .iter()
                .rev()
                .find(|m| m.role == ModelRole::User)
                .map(|m| m.content.as_str())
                .unwrap_or("");
            let reply = format!("[{name}] echo: {{prompt}}");
            ctx.progress_model(&ModelProgressData {{
                delta: ModelDelta {{
                    reasoning: None,
                    text: Some(reply.clone()),
                    tool_call: None,
                }},
            }})?;
            Ok(ModelCompleteResult {{
                reasoning: None,
                stop: ModelStopReason::EndTurn,
                text: Some(reply),
                tool_calls: vec![],
                usage: ModelUsage {{
                    cache_write: None,
                    cached_input: None,
                    input: 8,
                    output: 8,
                }},
            }})
        }},
    );
    server.serve().expect("plugin server exited unexpectedly");
}}
"#
        ),
        PluginKind::Memory => format!(
            r#"use myriad_plugin_sdk::{{
    JsonValue, MemoryItem, MemoryKind, MemoryQueryResult, PluginServer,
}};
use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Clone)]
struct Entry {{
    id: String,
    kind: MemoryKind,
    text: String,
    meta: BTreeMap<String, JsonValue>,
}}

fn main() {{
    let store: &'static Mutex<BTreeMap<String, Entry>> =
        Box::leak(Box::new(Mutex::new(BTreeMap::new())));

    let server = PluginServer::new("{name}", "0.1.0").on_memory(
        move |params, _ctx| {{
            store.lock().unwrap().insert(
                params.id.clone(),
                Entry {{
                    id: params.id,
                    kind: params.kind,
                    text: params.text,
                    meta: params.meta,
                }},
            );
            Ok(())
        }},
        move |params, _ctx| {{
            let needle = params.text.to_lowercase();
            let guard = store.lock().unwrap();
            let mut items = Vec::new();
            for item in guard.values() {{
                if let Some(ref k) = params.kind {{
                    if &item.kind != k {{
                        continue;
                    }}
                }}
                if !needle.is_empty() && !item.text.to_lowercase().contains(&needle) {{
                    continue;
                }}
                items.push(MemoryItem {{
                    id: item.id.clone(),
                    text: item.text.clone(),
                    score: 0.95,
                    meta: item.meta.clone(),
                }});
                if items.len() >= params.k as usize {{
                    break;
                }}
            }}
            Ok(MemoryQueryResult {{ items }})
        }},
        move |params, _ctx| {{
            store.lock().unwrap().remove(&params.id);
            Ok(())
        }},
    );
    server.serve().expect("plugin server exited unexpectedly");
}}
"#
        ),
        PluginKind::Tools => {
            let fn_name = format!("{}_echo", name.replace('-', "_"));
            format!(
                r#"use myriad_plugin_sdk::{{JsonObject, JsonValue, McpAnnotations, McpServer}};

fn main() {{
    let mut text_prop = JsonObject::new();
    text_prop.insert("type".into(), "string".into());
    text_prop.insert("description".into(), "要回显的文本".into());

    let mut props = JsonObject::new();
    props.insert("text".into(), JsonValue::Object(text_prop));

    let mut schema = JsonObject::new();
    schema.insert("type".into(), "object".into());
    schema.insert("properties".into(), JsonValue::Object(props));
    schema.insert("required".into(), JsonValue::Array(vec!["text".into()]));

    let server = McpServer::new("{name}", "0.1.0").add_tool(
        "{fn_name}",
        "示例 MCP 工具：原样回显输入文本",
        JsonValue::Object(schema),
        Some(McpAnnotations {{
            read_only_hint: Some(true),
            destructive_hint: Some(false),
            idempotent_hint: Some(true),
            open_world_hint: Some(false),
        }}),
        |args| {{
            let text = args.get("text").and_then(JsonValue::as_str).unwrap_or("");
            Ok(format!("{name}: {{text}}"))
        }},
    );
    server.serve().expect("mcp server exited unexpectedly");
}}
"#
            )
        }
    }
}
