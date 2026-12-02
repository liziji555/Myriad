import { describe, expect, it } from "vitest";
import {
  capabilityLabel,
  configDraftOf,
  enforcementLabel,
  parseConfigDraft,
  permissionRows,
  pluginDot,
  PLUGIN_STATE_LABEL,
} from "./plugins";
import type { PluginConfigField, PluginPermissionView } from "./types";

describe("plugins helpers", () => {
  it("maps states, dots, capabilities, and enforcement labels cleanly", () => {
    expect(PLUGIN_STATE_LABEL.running).toBe("运行中");
    expect(PLUGIN_STATE_LABEL.incompatible).toBe("不兼容");
    expect(pluginDot("running")).toBe("idle");
    expect(pluginDot("degraded")).toBe("warn");
    expect(pluginDot("failed")).toBe("off");
    expect(capabilityLabel("tools")).toBe("工具 (MCP)");
    expect(capabilityLabel("hook")).toBe("钩子");
    expect(enforcementLabel("declared_only")).toBe("仅声明，未强制");
    expect(enforcementLabel("builtin")).toBe("内置能力");
  });

  it("formats permissions and flags elevated capabilities", () => {
    const perms: PluginPermissionView = {
      read: ["data", "workdir"],
      write: ["data"],
      exec: true,
      network_mode: "domains",
      network_domains: ["api.github.com"],
      secrets: ["GITHUB_TOKEN"],
      trace_read: false,
      enforcement: "declared_only",
    };
    const rows = permissionRows(perms);
    const byLabel = Object.fromEntries(rows.map((r) => [r.label, r]));
    expect(byLabel["读取目录"]?.elevated).toBe(true);
    expect(byLabel["写入目录"]?.elevated).toBe(false);
    expect(byLabel["执行命令"]?.value).toBe("允许");
    expect(byLabel["执行命令"]?.elevated).toBe(true);
    expect(byLabel["网络访问"]?.value).toBe("仅限 api.github.com");
    expect(byLabel["网络访问"]?.elevated).toBe(true);
    expect(byLabel["环境变量密钥"]?.value).toBe("GITHUB_TOKEN");
    expect(byLabel["读取轨迹"]?.value).toBe("禁止");
  });

  it("round-trips and validates typed plugin config drafts", () => {
    const schema: PluginConfigField[] = [
      { key: "greeting", field_type: "string", label: "问候语", description: "", required: true, default_value: "hi" },
      { key: "retries", field_type: "integer", label: "重试次数", description: "", required: false, default_value: 3 },
      { key: "enabled", field_type: "boolean", label: "开关", description: "", required: false, default_value: true },
      { key: "tags", field_type: "array", label: "标签", description: "", required: false, default_value: ["a"] },
    ];
    const draft = configDraftOf(schema, { retries: 5 });
    expect(draft).toEqual({
      greeting: "hi",
      retries: "5",
      enabled: "true",
      tags: '["a"]',
    });

    const parsed = parseConfigDraft(schema, { ...draft, retries: "7", enabled: "false" });
    expect(parsed).toEqual({
      ok: true,
      value: { greeting: "hi", retries: 7, enabled: false, tags: ["a"] },
    });

    const badInt = parseConfigDraft(schema, { ...draft, retries: "3.5" });
    expect(badInt.ok).toBe(false);

    const badArr = parseConfigDraft(schema, { ...draft, tags: "{}" });
    expect(badArr.ok).toBe(false);
  });
});
