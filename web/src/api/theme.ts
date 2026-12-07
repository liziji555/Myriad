/**
 * Myriad 2.0 主题引擎：
 * - 支持 3 套官方预设（Obsidian / Paper / Slate）+ 跟随系统明暗（深色 Obsidian、浅色 Paper）；
 * - 支持“底色 + 强调色”双色 DIY 覆盖，其余层次色与边框由 CSS `color-mix()` 自动派生；
 * - 兼容旧版 `"light"` / `"dark"` 存储值，老用户升级无缝衔接。
 */
export type Theme = "system" | "obsidian" | "paper" | "slate";

export interface CustomTheme {
  bg?: string;
  accent?: string;
}

export interface ThemePresetMeta {
  id: Theme;
  label: string;
  description: string;
  bg: string;
  accent: string;
}

const KEY = "sa.theme";
const CUSTOM_KEY = "sa.theme.custom";
const ORDER: readonly Theme[] = ["system", "obsidian", "paper", "slate"];

export const THEME_PRESETS: readonly ThemePresetMeta[] = [
  {
    id: "system",
    label: "跟随系统",
    description: "深色用 Obsidian，浅色用 Paper",
    bg: "#0c0c0e",
    accent: "#3b82f6",
  },
  {
    id: "obsidian",
    label: "Obsidian（黑曜石）",
    description: "T3 极简深色 · 高对比零毛玻璃",
    bg: "#0c0c0e",
    accent: "#3b82f6",
  },
  {
    id: "paper",
    label: "Paper（纸感）",
    description: "干净暖白浅色 · 适合白天阅读",
    bg: "#faf9f7",
    accent: "#2563eb",
  },
  {
    id: "slate",
    label: "Slate（石板）",
    description: "柔和冷蓝灰深色 · 低视觉疲劳",
    bg: "#11151c",
    accent: "#14b8a6",
  },
];

export const THEME_LABEL: Record<Theme, string> = {
  system: "跟随系统",
  obsidian: "Obsidian 深色",
  paper: "Paper 浅色",
  slate: "Slate 冷灰",
};

/** 兼容旧版 light/dark 与新版 4 种模式；未知值回落到跟随系统。 */
export function parseTheme(stored: string | null): Theme {
  if (stored === "dark") return "obsidian";
  if (stored === "light") return "paper";
  return ORDER.find((theme) => theme === stored) ?? "system";
}

/** 依次轮换：跟随系统 → Obsidian → Paper → Slate → 跟随系统。 */
export function nextTheme(theme: Theme): Theme {
  return ORDER[(ORDER.indexOf(theme) + 1) % ORDER.length]!;
}

/** 根据 6 位十六进制底色自动判定最清晰的前景文字色（黑或白）。 */
export function isLightHex(hex: string): boolean {
  const m = /^#([0-9a-fA-F]{6})$/.exec(hex.trim());
  if (!m) return false;
  const n = Number.parseInt(m[1]!, 16);
  const r = (n >> 16) & 255;
  const g = (n >> 8) & 255;
  const b = n & 255;
  return (0.299 * r + 0.587 * g + 0.114 * b) / 255 > 0.55;
}

export function isValidHex(value: unknown): value is string {
  return typeof value === "string" && /^#[0-9a-fA-F]{6}$/.test(value.trim());
}

export function parseCustomTheme(stored: string | null): CustomTheme {
  if (!stored) return {};
  try {
    const raw: unknown = JSON.parse(stored);
    if (typeof raw !== "object" || raw === null) return {};
    const { bg, accent } = raw as Record<string, unknown>;
    const out: CustomTheme = {};
    if (isValidHex(bg)) out.bg = bg.trim().toLowerCase();
    if (isValidHex(accent)) out.accent = accent.trim().toLowerCase();
    return out;
  } catch {
    return {};
  }
}

export function loadTheme(): Theme {
  try {
    return parseTheme(localStorage.getItem(KEY));
  } catch {
    return "system";
  }
}

export function loadCustomTheme(): CustomTheme {
  try {
    return parseCustomTheme(localStorage.getItem(CUSTOM_KEY));
  } catch {
    return {};
  }
}

function applyCustomVars(custom: CustomTheme): void {
  const root = document.documentElement;
  if (custom.bg && isValidHex(custom.bg)) {
    const light = isLightHex(custom.bg);
    root.style.setProperty("--sa-bg", custom.bg);
    root.style.setProperty("--sa-fg", light ? "#18181b" : "#ededef");
    root.style.setProperty(
      "--sa-bg-side",
      `color-mix(in srgb, var(--sa-fg) ${light ? "3.5%" : "4%"}, var(--sa-bg))`,
    );
    root.style.setProperty(
      "--sa-bg-raised",
      `color-mix(in srgb, var(--sa-fg) ${light ? "0%" : "6%"}, var(--sa-bg))`,
    );
    root.style.setProperty("color-scheme", light ? "light" : "dark");
  } else {
    root.style.removeProperty("--sa-bg");
    root.style.removeProperty("--sa-fg");
    root.style.removeProperty("--sa-bg-side");
    root.style.removeProperty("--sa-bg-raised");
    root.style.removeProperty("color-scheme");
  }

  if (custom.accent && isValidHex(custom.accent)) {
    root.style.setProperty("--sa-accent", custom.accent);
    root.style.setProperty("--sa-on-accent", isLightHex(custom.accent) ? "#111114" : "#ffffff");
  } else {
    root.style.removeProperty("--sa-accent");
    root.style.removeProperty("--sa-on-accent");
  }
}

/** 写入并立即应用预设主题（同时保留或应用自定义双色覆盖）。 */
export function applyTheme(theme: Theme, custom?: CustomTheme): void {
  const root = document.documentElement;
  if (theme === "system") delete root.dataset.theme;
  else root.dataset.theme = theme;
  applyCustomVars(custom ?? loadCustomTheme());
  try {
    localStorage.setItem(KEY, theme);
  } catch {
    // 隐私模式存不了时只管这一次。
  }
}

/** 保存并立即应用双色 DIY 主题覆盖（传 `{}` 即恢复官方预设）。 */
export function applyCustomTheme(custom: CustomTheme): void {
  const clean: CustomTheme = {};
  if (isValidHex(custom.bg)) clean.bg = custom.bg.trim().toLowerCase();
  if (isValidHex(custom.accent)) clean.accent = custom.accent.trim().toLowerCase();
  applyCustomVars(clean);
  try {
    if (!clean.bg && !clean.accent) localStorage.removeItem(CUSTOM_KEY);
    else localStorage.setItem(CUSTOM_KEY, JSON.stringify(clean));
  } catch {
    // 隐私模式忽略持久化失败。
  }
}
