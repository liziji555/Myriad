import type {
  PluginApiState,
  PluginConfigField,
  PluginPermissionView,
} from "./types";

/** 服务端通过 SSE `plugin.updated` 推送插件状态变化时广播，供插件页实时刷新（零轮询）。 */
export const PLUGINS_CHANGED = "sa:plugins-changed";

export const PLUGIN_STATE_LABEL: Record<PluginApiState, string> = {
  installed: "已安装",
  running: "运行中",
  degraded: "降级",
  disabled: "已停用",
  incompatible: "不兼容",
  failed: "出错",
};

export const PLUGIN_ORIGIN_LABEL: Record<string, string> = {
  human: "人工",
  evolved: "进化产生",
  builtin: "内置",
};

const CAPABILITY_LABELS: Record<string, string> = {
  hook: "钩子",
  observer: "观察器",
  channel: "渠道",
  model: "模型",
  memory: "记忆",
  tools: "工具 (MCP)",
  harness: "Harness",
  skills: "技能",
  prompts: "提示词",
  strategies: "策略",
};

/** 映射插件运行状态到通用状态点样式（与 ExtensionsPanel 保持一致）。 */
export function pluginDot(state: PluginApiState): "idle" | "warn" | "off" {
  if (state === "running") return "idle";
  if (state === "degraded" || state === "installed") return "warn";
  return "off";
}

export function capabilityLabel(cap: string): string {
  return CAPABILITY_LABELS[cap] ?? cap;
}

export function originLabel(origin: string): string {
  return PLUGIN_ORIGIN_LABEL[origin] ?? origin;
}

export function enforcementLabel(enforcement: string): string {
  if (enforcement === "builtin") return "内置能力";
  return "仅声明，未强制";
}

export interface PermissionRow {
  label: string;
  value: string;
  elevated: boolean;
}

/** 将插件声明的权限转成界面易读条目列表，高风险权限标记 `elevated` 以便醒目提示。 */
export function permissionRows(perms: PluginPermissionView): PermissionRow[] {
  const networkValue =
    perms.network_mode === "all"
      ? "允许全部域名"
      : perms.network_mode === "domains" && perms.network_domains.length > 0
        ? `仅限 ${perms.network_domains.join("、")}`
        : "禁止";

  return [
    {
      label: "读取目录",
      value: perms.read.length > 0 ? perms.read.join("、") : "无",
      elevated: perms.read.some((p) => p !== "data" && p !== "skills"),
    },
    {
      label: "写入目录",
      value: perms.write.length > 0 ? perms.write.join("、") : "无",
      elevated: perms.write.some((p) => p !== "data"),
    },
    {
      label: "执行命令",
      value: perms.exec ? "允许" : "禁止",
      elevated: perms.exec,
    },
    {
      label: "网络访问",
      value: networkValue,
      elevated: perms.network_mode === "all" || perms.network_domains.length > 0,
    },
    {
      label: "环境变量密钥",
      value: perms.secrets.length > 0 ? perms.secrets.join("、") : "无",
      elevated: perms.secrets.length > 0,
    },
    {
      label: "读取轨迹",
      value: perms.trace_read ? "允许" : "禁止",
      elevated: perms.trace_read,
    },
    {
      label: "读取产物",
      value: perms.artifact_read ? "允许任意产物" : "只能读自己存的",
      elevated: perms.artifact_read,
    },
  ];
}

/** 根据清单配置项定义与当前值，生成表单编辑字符串映射。 */
export function configDraftOf(
  schema: readonly PluginConfigField[],
  current: Record<string, unknown>,
): Record<string, string> {
  const out: Record<string, string> = {};
  for (const field of schema) {
    const raw = Object.prototype.hasOwnProperty.call(current, field.key)
      ? current[field.key]
      : field.default_value;
    if (raw === undefined || raw === null) {
      out[field.key] = "";
    } else if (field.field_type === "boolean") {
      out[field.key] = raw ? "true" : "false";
    } else if (typeof raw === "string") {
      out[field.key] = raw;
    } else {
      out[field.key] = JSON.stringify(raw);
    }
  }
  return out;
}

/**
 * 仅解析用户实际编辑过的「脏字段」：
 * - 返回 `{ updates, unset }` 供服务端 `PUT /api/plugins/{name}/config` (`merge: true`) 原子合并；
 * - 绝不覆盖表单未展示的 CLI 自定义键，也不覆盖打开表单期间其他端通过 SSE 更新的未修改字段。
 */
export function parseDirtyConfigDraft(
  schema: readonly PluginConfigField[],
  dirty: Record<string, string>,
): { ok: true; updates: Record<string, unknown>; unset: string[] } | { ok: false; error: string } {
  const updates: Record<string, unknown> = {};
  const unset: string[] = [];
  for (const field of schema) {
    if (!Object.prototype.hasOwnProperty.call(dirty, field.key)) {
      continue;
    }
    const raw = (dirty[field.key] ?? "").trim();
    if (raw === "") {
      if (field.required && field.default_value === undefined) {
        return { ok: false, error: `配置项「${field.label}」不能为空` };
      }
      unset.push(field.key);
      continue;
    }
    switch (field.field_type) {
      case "string":
        updates[field.key] = dirty[field.key] ?? "";
        break;
      case "integer": {
        if (!/^-?\d+$/.test(raw)) {
          return { ok: false, error: `配置项「${field.label}」必须是整数` };
        }
        updates[field.key] = Number.parseInt(raw, 10);
        break;
      }
      case "number": {
        const parsed = Number(raw);
        if (!Number.isFinite(parsed)) {
          return { ok: false, error: `配置项「${field.label}」必须是数字` };
        }
        updates[field.key] = parsed;
        break;
      }
      case "boolean":
        updates[field.key] = raw === "true";
        break;
      case "array":
      case "object": {
        try {
          const parsed: unknown = JSON.parse(raw);
          if (field.field_type === "array" && !Array.isArray(parsed)) {
            return { ok: false, error: `配置项「${field.label}」必须是 JSON 数组` };
          }
          if (
            field.field_type === "object" &&
            (parsed === null || typeof parsed !== "object" || Array.isArray(parsed))
          ) {
            return { ok: false, error: `配置项「${field.label}」必须是 JSON 对象` };
          }
          updates[field.key] = parsed;
        } catch {
          return { ok: false, error: `配置项「${field.label}」不是合法 JSON` };
        }
        break;
      }
      default:
        updates[field.key] = dirty[field.key] ?? "";
        break;
    }
  }
  return { ok: true, updates, unset };
}

/** 该插件是否允许在界面里通过 `/enable` 与 `/disable` 往返切换（标准插件 + 内置 `my-skills`）。 */
export function canTogglePluginEnabled(plugin: { name: string; builtin: boolean }): boolean {
  return !plugin.builtin || plugin.name === "my-skills";
}
