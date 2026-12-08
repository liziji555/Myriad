import type { GrokBotState } from "../vendor/grok-bot-characters/grokbot";
import type { PresenceState } from "./presence";
import type { Bot } from "./types";

/** 开源 Grok Bot 原版 13 种造型（对应 ThePeeps191/grok-bot-characters PICKER_SHAPES）。 */
export type MascotShapeId =
  | "circle"
  | "cloud"
  | "diamond"
  | "sparkle"
  | "clover"
  | "pebble"
  | "flower"
  | "drop"
  | "pill"
  | "triangle"
  | "pentagon"
  | "gear"
  | "hexagon";

/** 开源 Grok Bot 原版 11 种配色（对应 PICKER_COLORS）。 */
export type MascotColorId =
  | "black"
  | "brown"
  | "red"
  | "tangerine"
  | "orange"
  | "green"
  | "teal"
  | "blue"
  | "purple"
  | "pink"
  | "gray";

export type MascotState =
  | "idle"
  | "thinking"
  | "searching"
  | "working"
  | "sending"
  | "waiting"
  | "done"
  | "error"
  | "sleeping";

export interface MascotShapeDef {
  id: MascotShapeId;
  label: string;
}

export interface MascotColorDef {
  id: MascotColorId;
  label: string;
  /** 浅色主题纯色值（原版 Grok Bot 色板）。 */
  hex: string;
  /** 深色主题下可选覆盖色（黑色在深色主题下自动切为珍珠白）。 */
  darkHex?: string;
  /** 兼容旧版调用方的三段色数组。 */
  stops: readonly [string, string, string];
  darkStops?: readonly [string, string, string];
  eyeLight: string;
  eyeDark: string;
  accent: string;
}

export const MASCOT_SHAPES: readonly MascotShapeDef[] = [
  { id: "circle", label: "圆团" },
  { id: "cloud", label: "云朵" },
  { id: "diamond", label: "斜方" },
  { id: "sparkle", label: "星芒" },
  { id: "clover", label: "四叶" },
  { id: "pebble", label: "鹅卵" },
  { id: "flower", label: "花朵" },
  { id: "drop", label: "水滴" },
  { id: "pill", label: "药片" },
  { id: "triangle", label: "三角" },
  { id: "pentagon", label: "五边" },
  { id: "gear", label: "齿轮" },
  { id: "hexagon", label: "六边" },
];

function solidColor(
  id: MascotColorId,
  label: string,
  hex: string,
  opts?: { darkHex?: string; eyeLight?: string; eyeDark?: string; accent?: string },
): MascotColorDef {
  const darkHex = opts?.darkHex;
  return {
    id,
    label,
    hex,
    darkHex,
    stops: [hex, hex, hex],
    darkStops: darkHex ? [darkHex, darkHex, darkHex] : undefined,
    eyeLight: opts?.eyeLight ?? "#FFFFFF",
    eyeDark: opts?.eyeDark ?? "#FFFFFF",
    accent: opts?.accent ?? hex,
  };
}

export const MASCOT_COLORS: readonly MascotColorDef[] = [
  solidColor("black", "墨黑", "#111111", {
    darkHex: "#F4F4F4",
    eyeLight: "#FFFFFF",
    eyeDark: "#1A1A1A",
    accent: "#475569",
  }),
  solidColor("brown", "棕", "#8E5B34"),
  solidColor("red", "红", "#FF263C"),
  solidColor("tangerine", "橘红", "#FF6A00"),
  solidColor("orange", "橙黄", "#FF9800"),
  solidColor("green", "绿", "#00C972"),
  solidColor("teal", "青", "#00B5A6"),
  solidColor("blue", "蓝", "#1084FE"),
  solidColor("purple", "紫", "#9159FE"),
  solidColor("pink", "粉", "#FF2F9A"),
  solidColor("gray", "灰", "#7A7A7A"),
];

/** 兼容历史版本保存的造型与颜色名称。 */
const LEGACY_SHAPES: Record<string, MascotShapeId> = {
  blob: "circle",
  orb: "circle",
  squircle: "diamond",
  tablet: "pill",
  capsule: "pill",
  wedge: "triangle",
  prism: "triangle",
  hex: "hexagon",
  shield: "hexagon",
  teardrop: "drop",
  sprout: "drop",
  star: "sparkle",
  cat: "cloud",
};

const LEGACY_COLORS: Record<string, MascotColorId> = {
  obsidian: "black",
  yellow: "orange",
  amber: "orange",
  cyan: "teal",
  mint: "teal",
  violet: "purple",
  indigo: "purple",
  magenta: "pink",
  rose: "pink",
  coral: "red",
  cobalt: "blue",
  aurora: "blue",
  emerald: "green",
  slate: "gray",
};

const CHROMATIC_COLORS = MASCOT_COLORS.filter((c) => c.id !== "black");

/** FNV-1a 确定性哈希，保证每个 Bot 拥有稳定专属造型与配色。 */
export function hashSeed(seed: string): number {
  let h = 2166136261 >>> 0;
  for (let i = 0; i < seed.length; i++) {
    h ^= seed.charCodeAt(i);
    h = Math.imul(h, 16777619) >>> 0;
  }
  return h >>> 0;
}

export function resolveMascotShape(
  id: string,
  shape?: string | null,
  isMaster?: boolean,
): MascotShapeDef {
  if (shape) {
    const wanted = LEGACY_SHAPES[shape] ?? shape;
    const exact = MASCOT_SHAPES.find((item) => item.id === wanted);
    if (exact) return exact;
  }
  if (isMaster) return MASCOT_SHAPES[0]!;
  const h = hashSeed(`shape:${id}`);
  return MASCOT_SHAPES[h % MASCOT_SHAPES.length]!;
}

export function resolveMascotColor(
  id: string,
  color?: string | null,
  isMaster?: boolean,
): MascotColorDef {
  if (color) {
    const wanted = LEGACY_COLORS[color] ?? color;
    const exact = MASCOT_COLORS.find((item) => item.id === wanted);
    if (exact) return exact;
  }
  if (isMaster) return MASCOT_COLORS[0]!;
  const h = hashSeed(`color:${id}`);
  return CHROMATIC_COLORS[h % CHROMATIC_COLORS.length]!;
}

export function mascotTimingFor(id: string): {
  delaySec: number;
  speed: number;
  gazeDelayMs: number;
} {
  const h = hashSeed(`timing:${id}`);
  const delaySec = -((h % 40) * 0.11);
  const speed = 0.9 + ((h >>> 8) % 26) * 0.01;
  const gazeDelayMs = 140 + ((h >>> 16) % 220);
  return { delaySec, speed, gazeDelayMs };
}

/** 将 Myriad 实时状态映射为 9 种规范角色状态。 */
export function mascotStateFromPresence(
  state?: PresenceState | "streaming" | MascotState,
  activeTool?: string,
): MascotState {
  if (!state) return "idle";
  if (
    state === "idle" ||
    state === "thinking" ||
    state === "searching" ||
    state === "working" ||
    state === "sending" ||
    state === "waiting" ||
    state === "done" ||
    state === "error" ||
    state === "sleeping"
  ) {
    return state;
  }
  if (state === "off") return "sleeping";
  if (state === "approval" || state === "asking") return "waiting";
  if (state === "queued") return "thinking";
  if (state === "writing" || state === "streaming") return "thinking";
  if (state === "tool") {
    const tool = (activeTool ?? "").toLowerCase();
    if (/read|grep|glob|list|search|fetch|web|memory_read|memory_list/.test(tool)) {
      return "searching";
    }
    if (/ask_bot|create_bot|update_bot|create_room|send_to_bot/.test(tool)) {
      return "sending";
    }
    return "working";
  }
  return "idle";
}

/** 将 Myriad 状态映射到开源 Grok Bot 原版引擎状态。 */
export function grokStateFromMascotState(state: MascotState): GrokBotState {
  switch (state) {
    case "thinking":
      return "typing";
    case "searching":
    case "working":
    case "sending":
      return "working";
    case "waiting":
      return "alert";
    case "done":
      return "done";
    case "error":
      return "sad";
    case "sleeping":
      return "sleeping";
    default:
      return "idle";
  }
}

export function botLookOf(
  bot: Pick<Bot, "id" | "is_master" | "avatar_shape" | "avatar_color" | "avatar_image">,
) {
  return {
    shape: resolveMascotShape(bot.id, bot.avatar_shape, bot.is_master),
    color: resolveMascotColor(bot.id, bot.avatar_color, bot.is_master),
    image: bot.avatar_image || "",
  };
}
