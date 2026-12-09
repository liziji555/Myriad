import { describe, expect, it } from "vitest";
import {
  canTogglePluginEnabled,
  capabilityLabel,
  configDraftOf,
  enforcementLabel,
  parseDirtyConfigDraft,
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
      artifact_read: false,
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
    expect(byLabel["读取产物"]?.value).toBe("只能读自己存的");
    expect(byLabel["读取产物"]?.elevated).toBe(false);
  });

  it("round-trips and validates only dirty config edits without touching hidden or untouched keys", () => {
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

    // 只改了 retries 且清空了可选 tags，未改动的 greeting/enabled 不出现在增量补丁中
    const parsed = parseDirtyConfigDraft(schema, { retries: "7", tags: "" });
    expect(parsed).toEqual({
      ok: true,
      updates: { retries: 7 },
      unset: ["tags"],
    });

    const badInt = parseDirtyConfigDraft(schema, { retries: "3.5" });
    expect(badInt.ok).toBe(false);

    const badArr = parseDirtyConfigDraft(schema, { tags: "{}" });
    expect(badArr.ok).toBe(false);

    expect(canTogglePluginEnabled({ name: "my-skills", builtin: true })).toBe(true);
    expect(canTogglePluginEnabled({ name: "legacy-config-hooks", builtin: true })).toBe(false);
    expect(canTogglePluginEnabled({ name: "demo-kit", builtin: false })).toBe(true);
  });
});
