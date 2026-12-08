import type { PresenceState } from "./presence";
import type { Bot } from "./types";

/** DS Bot 角色（见 vendor/ds-bot-avatar），三分之四侧面的立体小模型。 */
export type MascotShapeId =
  | "whale"
  | "star"
  | "moon"
  | "cloud"
  | "spark"
  | "bear"
  | "puppy"
  | "kitty"
  | "bunny"
  | "octopus"
  | "sprout"
  | "bloom"
  | "acorn"
  | "squircle"
  | "gumdrop"
  | "peanut"
  | "saucer"
  | "beacon"
  | "pebbles"
  | "plus";

export type MascotColorId =
  | "black"
  | "brown"
  | "red"
  | "orange"
  | "yellow"
  | "green"
  | "cyan"
  | "blue"
  | "violet"
  | "magenta"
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
  /** 渐变起/中/止色（浅色模式 & 通用）。 */
  stops: readonly [string, string, string];
  /** 深色模式下可选覆盖色（黑色在深色主题下换成白色）。 */
  darkStops?: readonly [string, string, string];
  /** 眼睛颜色（浅色 / 深色）。 */
  eyeLight: string;
  eyeDark: string;
  /** 强调光晕色（用于流光、微粒、选中框）。 */
  accent: string;
}


export const MASCOT_SHAPES: readonly MascotShapeDef[] = [
  { id: "whale", label: "鲸鱼" },
  { id: "star", label: "星星" },
  { id: "moon", label: "月牙" },
  { id: "cloud", label: "云朵" },
  { id: "spark", label: "火苗" },
  { id: "bear", label: "小熊" },
  { id: "puppy", label: "小狗" },
  { id: "kitty", label: "小猫" },
  { id: "bunny", label: "兔子" },
  { id: "octopus", label: "章鱼" },
  { id: "sprout", label: "嫩芽" },
  { id: "bloom", label: "花朵" },
  { id: "acorn", label: "橡果" },
  { id: "squircle", label: "方糖" },
  { id: "gumdrop", label: "软糖" },
  { id: "peanut", label: "花生" },
  { id: "saucer", label: "飞碟" },
  { id: "beacon", label: "灯塔" },
  { id: "pebbles", label: "石子" },
  { id: "plus", label: "十字" },
];

export const MASCOT_COLORS: readonly MascotColorDef[] = [
  {
    id: "black",
    label: "墨黑",
    stops: ["#000000", "#000000", "#000000"],
    darkStops: ["#FFFFFF", "#FFFFFF", "#FFFFFF"],
    eyeLight: "#ffffff",
    eyeDark: "#000000",
    accent: "#475569",
  },
  {
    id: "brown",
    label: "棕",
    stops: ["#A27952", "#A27952", "#A27952"],
    darkStops: ["#855C36", "#855C36", "#855C36"],
    eyeLight: "#ffffff",
    eyeDark: "#ffffff",
    accent: "#A27952",
  },
  {
    id: "red",
    label: "红",
    stops: ["#FF3E51", "#FF3E51", "#FF3E51"],
    darkStops: ["#E02135", "#E02135", "#E02135"],
    eyeLight: "#ffffff",
    eyeDark: "#ffffff",
    accent: "#FF3E51",
  },
  {
    id: "orange",
    label: "橙",
    stops: ["#FF781C", "#FF781C", "#FF781C"],
    darkStops: ["#FF6700", "#FF6700", "#FF6700"],
    eyeLight: "#ffffff",
    eyeDark: "#ffffff",
    accent: "#FF781C",
  },
  {
    id: "yellow",
    label: "黄",
    stops: ["#FFAF38", "#FFAF38", "#FFAF38"],
    darkStops: ["#FF9800", "#FF9800", "#FF9800"],
    eyeLight: "#ffffff",
    eyeDark: "#ffffff",
    accent: "#FFAF38",
  },
  {
    id: "green",
    label: "绿",
    stops: ["#00C972", "#00C972", "#00C972"],
    darkStops: ["#009957", "#009957", "#009957"],
    eyeLight: "#ffffff",
    eyeDark: "#ffffff",
    accent: "#00C972",
  },
  {
    id: "cyan",
    label: "青",
    stops: ["#1CC3B0", "#1CC3B0", "#1CC3B0"],
    darkStops: ["#00A592", "#00A592", "#00A592"],
    eyeLight: "#ffffff",
    eyeDark: "#ffffff",
    accent: "#1CC3B0",
  },
  {
    id: "blue",
    label: "蓝",
    stops: ["#2A92FE", "#2A92FE", "#2A92FE"],
    darkStops: ["#0E74E0", "#0E74E0", "#0E74E0"],
    eyeLight: "#ffffff",
    eyeDark: "#ffffff",
    accent: "#2A92FE",
  },
  {
    id: "violet",
    label: "紫",
    stops: ["#A97EFE", "#A97EFE", "#A97EFE"],
    darkStops: ["#804EE0", "#804EE0", "#804EE0"],
    eyeLight: "#ffffff",
    eyeDark: "#ffffff",
    accent: "#A97EFE",
  },
  {
    id: "magenta",
    label: "品红",
    stops: ["#FF5EB1", "#FF5EB1", "#FF5EB1"],
    darkStops: ["#E02A88", "#E02A88", "#E02A88"],
    eyeLight: "#ffffff",
    eyeDark: "#ffffff",
    accent: "#FF5EB1",
  },
  {
    id: "gray",
    label: "灰",
    stops: ["#959595", "#959595", "#959595"],
    darkStops: ["#777777", "#777777", "#777777"],
    eyeLight: "#ffffff",
    eyeDark: "#ffffff",
    accent: "#959595",
  },
];

/** 以前存过的造型名，换成现在最接近的一个。 */
const LEGACY_SHAPES: Record<string, MascotShapeId> = {
  blob: "gumdrop",
  pebble: "pebbles",
  tablet: "peanut",
  wedge: "spark",
  hex: "bloom",
  teardrop: "spark",
  orb: "gumdrop",
  capsule: "peanut",
  prism: "spark",
  shield: "bloom",
  // Grok Bot 角色引擎用过的造型名
  circle: "gumdrop",
  diamond: "star",
  sparkle: "star",
  flower: "bloom",
  drop: "spark",
  pill: "peanut",
  triangle: "spark",
  pentagon: "bloom",
  gear: "bloom",
  hexagon: "bloom",
  cat: "kitty",
};
const LEGACY_COLORS: Record<string, MascotColorId> = {
  obsidian: "black",
  cobalt: "blue",
  emerald: "green",
  amber: "yellow",
  coral: "red",
  rose: "magenta",
  indigo: "violet",
  mint: "cyan",
  slate: "gray",
  aurora: "blue",
  // Grok Bot 角色引擎用过的颜色名
  tangerine: "orange",
  teal: "cyan",
  purple: "violet",
  pink: "magenta",
};

const CHROMATIC_COLORS = MASCOT_COLORS.filter((c) => c.id !== "black");

/** FNV-1a 确定性哈希，保证每个 Bot 拥有稳定专属造型、配色与错峰动画相位。 */
export function hashSeed(seed: string): number {
  let h = 2166136261 >>> 0;
  for (let i = 0; i < seed.length; i++) {
    h ^= seed.charCodeAt(i);
    h = Math.imul(h, 16777619) >>> 0;
  }
  return h >>> 0;
}

/** 没存造型的 Bot 从这些里按 id 挑一个；鲸鱼留给用户自己选。 */
const DEFAULT_SHAPES: readonly MascotShapeId[] = [
  "star", "moon", "cloud", "octopus", "spark", "bear", "puppy", "sprout",
  "bloom", "squircle", "gumdrop", "peanut", "bunny", "kitty", "acorn",
];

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
  const fallback = DEFAULT_SHAPES[h % DEFAULT_SHAPES.length]!;
  return MASCOT_SHAPES.find((item) => item.id === fallback)!;
}

export function resolveMascotColor(
  id: string,
  color?: string | null,
  isMaster?: boolean,
): MascotColorDef {
  if (isMaster) return MASCOT_COLORS[0]!;
  if (color) {
    const wanted = LEGACY_COLORS[color] ?? color;
    const exact = MASCOT_COLORS.find((item) => item.id === wanted);
    if (exact) return exact;
  }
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

/** 根据 Myriad 运行状态与当前正在执行的工具名，映射到具体的动态角色状态。 */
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

export function botLookOf(bot: Pick<Bot, "id" | "is_master" | "avatar_shape" | "avatar_color" | "avatar_image">) {
  return {
    shape: resolveMascotShape(bot.id, bot.avatar_shape, bot.is_master),
    color: resolveMascotColor(bot.id, bot.avatar_color, bot.is_master),
    image: bot.avatar_image || "",
  };
}
