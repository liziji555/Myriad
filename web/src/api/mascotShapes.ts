import type { PresenceState } from "./presence";
import type { Bot } from "./types";

export type SinShapeId =
  | "sin_pride"
  | "sin_wrath"
  | "sin_envy"
  | "sin_greed"
  | "sin_sloth"
  | "sin_gluttony";

export type VirtueShapeId =
  | "virtue_humility"
  | "virtue_patience"
  | "virtue_kindness"
  | "virtue_charity"
  | "virtue_diligence"
  | "virtue_temperance";

export type ArchetypeShapeId = SinShapeId | VirtueShapeId;

/** Myriad 自己的立体角色（经典 20 款 + 六宗罪 6 款 + 六美德 6 款）。 */
export type MascotShapeId =
  | "ball"
  | "square"
  | "star"
  | "triangle"
  | "hexagon"
  | "drop"
  | "pill"
  | "heart"
  | "cloud"
  | "gem"
  | "moon"
  | "plus"
  | "pebble"
  | "peanut"
  | "slime"
  | "ghost"
  | "chick"
  | "owl"
  | "jelly"
  | "mushroom"
  | ArchetypeShapeId;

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
  group?: "classic" | "sin" | "virtue";
  subtitle?: string;
  specialAction?: string;
  defaultColor?: MascotColorId;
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


export const CLASSIC_SHAPES: readonly MascotShapeDef[] = [
  { id: "ball", label: "圆球", group: "classic" },
  { id: "square", label: "方块", group: "classic" },
  { id: "star", label: "五角星", group: "classic" },
  { id: "triangle", label: "三角", group: "classic" },
  { id: "hexagon", label: "六边形", group: "classic" },
  { id: "drop", label: "水滴", group: "classic" },
  { id: "pill", label: "胶囊", group: "classic" },
  { id: "heart", label: "爱心", group: "classic" },
  { id: "cloud", label: "云朵", group: "classic" },
  { id: "gem", label: "菱形", group: "classic" },
  { id: "moon", label: "月牙", group: "classic" },
  { id: "plus", label: "十字", group: "classic" },
  { id: "pebble", label: "鹅卵石", group: "classic" },
  { id: "peanut", label: "花生", group: "classic" },
  { id: "slime", label: "史莱姆", group: "classic" },
  { id: "ghost", label: "幽灵", group: "classic" },
  { id: "chick", label: "小鸡", group: "classic" },
  { id: "owl", label: "猫头鹰", group: "classic" },
  { id: "jelly", label: "水母", group: "classic" },
  { id: "mushroom", label: "蘑菇", group: "classic" },
];

export const SIN_SHAPES: readonly MascotShapeDef[] = [
  { id: "sin_pride", label: "傲慢", group: "sin", subtitle: "冠冕王座", specialAction: "抬冠仰首 · 王权脉动", defaultColor: "yellow" },
  { id: "sin_wrath", label: "暴怒", group: "sin", subtitle: "炽焰角魔", specialAction: "蓄力怒颤 · 焰角迸火", defaultColor: "red" },
  { id: "sin_envy", label: "嫉妒", group: "sin", subtitle: "翡翠魅影", specialAction: "斜睨扫视 · 幽影摇曳", defaultColor: "green" },
  { id: "sin_greed", label: "贪婪", group: "sin", subtitle: "晶钻聚宝", specialAction: "金晶聚拢 · 贪光闪烁", defaultColor: "orange" },
  { id: "sin_sloth", label: "懒惰", group: "sin", subtitle: "慵懒云枕", specialAction: "慢拍揉扁 · 漂浮打盹", defaultColor: "violet" },
  { id: "sin_gluttony", label: "暴食", group: "sin", subtitle: "星渊吞噬", specialAction: "弹性鼓胀 · 引力吞吐", defaultColor: "magenta" },
];

export const VIRTUE_SHAPES: readonly MascotShapeDef[] = [
  { id: "virtue_humility", label: "谦逊", group: "virtue", subtitle: "晨露玉珠", specialAction: "优雅轻鞠 · 涟漪微漾", defaultColor: "cyan" },
  { id: "virtue_patience", label: "耐心", group: "virtue", subtitle: "禅石沙漏", specialAction: "稳态缓浮 · 禅环公转", defaultColor: "gray" },
  { id: "virtue_kindness", label: "仁慈", group: "virtue", subtitle: "暖阳心翼", specialAction: "羽翼轻扇 · 暖光舒展", defaultColor: "orange" },
  { id: "virtue_charity", label: "慷慨", group: "virtue", subtitle: "星礼光匣", specialAction: "微跃绽星 · 礼光播撒", defaultColor: "blue" },
  { id: "virtue_diligence", label: "勤勉", group: "virtue", subtitle: "星核齿轮", specialAction: "光环疾转 · 充能微振", defaultColor: "blue" },
  { id: "virtue_temperance", label: "节制", group: "virtue", subtitle: "平衡棱镜", specialAction: "钟摆微荡 · 清辉扫光", defaultColor: "cyan" },
];

export const MASCOT_SHAPES: readonly MascotShapeDef[] = [
  ...CLASSIC_SHAPES,
  ...SIN_SHAPES,
  ...VIRTUE_SHAPES,
];

export function isArchetypeShape(id: string): id is ArchetypeShapeId {
  return id.startsWith("sin_") || id.startsWith("virtue_");
}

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
  // 最早的 8 款，顺序与 DEFAULT_SHAPES 一一对应
  blob: "ball",
  squircle: "square",
  tablet: "pill",
  wedge: "triangle",
  hex: "hexagon",
  teardrop: "drop",
  orb: "ball",
  capsule: "pill",
  prism: "triangle",
  sprout: "mushroom",
  cat: "ghost",
  shield: "hexagon",
  // Grok Bot 角色引擎用过的造型名
  circle: "ball",
  diamond: "gem",
  sparkle: "star",
  clover: "cloud",
  flower: "cloud",
  pentagon: "hexagon",
  gear: "hexagon",
  // 预览版用过的造型名
  bird: "chick",
  bear: "ball",
  bunny: "ball",
  octopus: "jelly",
  orange: "ball",
  acorn: "drop",
  gourd: "peanut",
  cap: "mushroom",
  robot: "square",
  fish: "drop",
  whale: "owl",
  spark: "star",
  puppy: "ghost",
  kitty: "ghost",
  bloom: "cloud",
  gumdrop: "drop",
  saucer: "moon",
  beacon: "triangle",
  pebbles: "pebble",
  fox: "chick",
  frog: "slime",
  hamster: "ball",
  penguin: "owl",
  dumpling: "peanut",
  pudding: "pill",
  seal: "owl",
  snail: "pebble",
  rocket: "triangle",
  cactus: "plus",
  duck: "chick",
  tv: "square",
  planet: "ball",
  dino: "slime",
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

/** 没存造型的 Bot 按 id 挑一个；和最早 8 款一一对应，老 Bot 换成对应的新角色。 */
const DEFAULT_SHAPES: readonly MascotShapeId[] = [
  "ball", "pebble", "square", "pill", "triangle", "hexagon", "cloud", "drop",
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
