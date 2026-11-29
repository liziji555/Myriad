import type { PresenceState } from "./presence";
import type { Bot } from "./types";

/**
 * Myriad 角色形象（v2「墨团」设计语言）：
 * - 主控固定为「鲲鹏」——北冥之鲲，化而为鹏：鲸身、白腹、鹏翼与羽尾，用「沧溟」深海→天青渐变；
 * - 其余 Bot 是同一家族的 12 种造型，统一画法：纯色剪影 + 右下错位的体积面 + 左上一道边缘高光 +
 *   镂空的胶囊双眼（透出底色），只靠「造型 × 颜色」区分，不再叠渐变、星光、徽章。
 *
 * 坐标系：100×100，主体大致落在 [4..93] 之间；渲染时 viewBox 四周各留 6 个单位给体积面与动效。
 * 老数据里的造型、配色代号全部保留，只换了画法。
 */
export type MascotShapeId =
  | "kunpeng"
  | "orb"
  | "pebble"
  | "squircle"
  | "cloud"
  | "teardrop"
  | "hex"
  | "capsule"
  | "star"
  | "sprout"
  | "cat"
  | "shield"
  | "prism";

export type MascotColorId =
  | "abyss"
  | "obsidian"
  | "cobalt"
  | "cyan"
  | "emerald"
  | "amber"
  | "coral"
  | "rose"
  | "violet"
  | "indigo"
  | "mint"
  | "slate"
  | "aurora";

export type MascotMotionClass = "soft" | "bouncy" | "angular";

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

/** 一只眼睛：中心 x、中心 y、宽、高（统一向左倾 8°）。 */
export type MascotEye = readonly [number, number, number, number];

export interface MascotShapeDef {
  id: MascotShapeId;
  label: string;
  motion: MascotMotionClass;
  /** 100×100 坐标系里的闭合剪影。 */
  path: string;
  /** 两只镂空的胶囊眼：先是靠左的那只。 */
  eyes: readonly [MascotEye, MascotEye];
  /** 画在剪影上面的固定色块（鲲鹏的白腹、翼面、鳍）。 */
  paints?: readonly { d: string; fill: string; opacity: number }[];
}

export interface MascotColorDef {
  id: MascotColorId;
  label: string;
  /** 浅色 / 深色主题下的墨色（也是名字、色票的颜色）。 */
  ink: readonly [string, string];
  /** 只有「沧溟」和「极光」是渐变：从左上到右下。 */
  gradient?: {
    light: readonly (readonly [number, string])[];
    dark: readonly (readonly [number, string])[];
  };
}

/** 主控专属的鲲鹏，加上子 Bot 的 12 种造型。 */
export const MASCOT_SHAPES: readonly MascotShapeDef[] = [
  {
    id: "kunpeng",
    label: "鲲鹏",
    motion: "soft",
    path: "M 93 52 C 93 67 80 78 62 79 C 51 80 42 77 34 72 C 30 76 23 82 13 84 C 16 78 18 73 18 69 C 13 71 8 71 3 69 C 8 65 14 62 19 61 C 13 58 9 53 7 47 C 15 48 23 52 30 57 C 32 52 35 48 39 45 C 33 44 27 43 20 41 C 27 37 33 36 37 35 C 30 32 24 28 19 23 C 27 23 33 24 38 25 C 32 19 28 12 25 4 C 41 8 55 20 63 35 C 67 34 70 34 73 34 C 85 35 93 42 93 52 Z",
    eyes: [
      [74, 50, 6.4, 12.5],
      [85, 47, 6.4, 11.5],
    ],
    paints: [
      { d: "M 39 45 C 33 44 27 43 20 41 C 27 37 33 36 37 35 C 30 32 24 28 19 23 C 27 23 33 24 38 25 C 32 19 28 12 25 4 C 41 8 55 20 63 35 C 56 38 46 41 39 45 Z", fill: "#ffffff", opacity: 0.16 },
      { d: "M 91 59 C 87 70 75 77 61 77 C 51 77 44 74 38 70 C 47 71 59 71 70 67 C 79 64 86 62 91 59 Z", fill: "#ffffff", opacity: 0.88 },
      { d: "M 60 64 C 56 69 50 72 44 73 C 48 68 53 64 60 61 Z", fill: "#000000", opacity: 0.16 },
    ],
  },
  {
    id: "orb",
    label: "圆团",
    motion: "soft",
    path: "M 47 12 C 69 12 85 28 85 50 C 85 72 69 87 47 87 C 25 87 10 72 10 50 C 10 28 25 12 47 12 Z",
    eyes: [
      [52, 50, 7.6, 17],
      [65, 46, 7.6, 15.5],
    ],
  },
  {
    id: "pebble",
    label: "鹅卵",
    motion: "soft",
    path: "M 50 13 C 73 14 87 33 84 56 C 81 77 64 88 44 87 C 22 86 9 70 11 48 C 13 27 29 12 50 13 Z",
    eyes: [
      [53, 51, 7.6, 17],
      [66, 47, 7.6, 15.5],
    ],
  },
  {
    id: "squircle",
    label: "方糖",
    motion: "bouncy",
    path: "M 84 50 L 83.9 62.8 L 83.8 67.3 L 83.4 70.6 L 83 73.2 L 82.5 75.4 L 81.8 77.4 L 80.9 79.1 L 80 80.5 L 78.8 81.8 L 77.5 83 L 76.1 83.9 L 74.4 84.8 L 72.4 85.5 L 70.2 86 L 67.6 86.4 L 64.3 86.8 L 59.8 86.9 L 47 87 L 34.2 86.9 L 29.7 86.8 L 26.4 86.4 L 23.8 86 L 21.6 85.5 L 19.6 84.8 L 17.9 83.9 L 16.5 83 L 15.2 81.8 L 14 80.5 L 13.1 79.1 L 12.2 77.4 L 11.5 75.4 L 11 73.2 L 10.6 70.6 L 10.2 67.3 L 10.1 62.8 L 10 50 L 10.1 37.2 L 10.2 32.7 L 10.6 29.4 L 11 26.8 L 11.5 24.6 L 12.2 22.6 L 13.1 20.9 L 14 19.5 L 15.2 18.2 L 16.5 17 L 17.9 16.1 L 19.6 15.2 L 21.6 14.5 L 23.8 14 L 26.4 13.6 L 29.7 13.2 L 34.2 13.1 L 47 13 L 59.8 13.1 L 64.3 13.2 L 67.6 13.6 L 70.2 14 L 72.4 14.5 L 74.4 15.2 L 76.1 16.1 L 77.5 17 L 78.8 18.2 L 80 19.5 L 80.9 20.9 L 81.8 22.6 L 82.5 24.6 L 83 26.8 L 83.4 29.4 L 83.8 32.7 L 83.9 37.2 Z",
    eyes: [
      [52, 50, 7.6, 17],
      [65, 46, 7.6, 15.5],
    ],
  },
  {
    id: "cloud",
    label: "云团",
    motion: "soft",
    path: "M 27 37 C 28 23 40 15 52 18 C 60 11 75 14 79 26 C 89 29 92 41 87 50 C 92 60 87 74 76 76 C 71 87 57 90 47 85 C 35 90 20 84 18 72 C 8 67 7 52 15 46 C 13 41 18 36 27 37 Z",
    eyes: [
      [51, 54, 7.6, 17],
      [64, 50, 7.6, 15.5],
    ],
  },
  {
    id: "teardrop",
    label: "水滴",
    motion: "soft",
    path: "M 30 10 C 47 15 84 33 84 60 C 84 77 69 88 50 88 C 29 88 13 75 13 55 C 13 40 21 25 30 10 Z",
    eyes: [
      [51, 58, 7.6, 17],
      [64, 54, 7.6, 15.5],
    ],
  },
  {
    id: "hex",
    label: "六棱",
    motion: "angular",
    path: "M 81 58.7 L 71.5 75.1 Q 66.5 83.8 56.5 83.8 L 37.5 83.8 Q 27.5 83.8 22.5 75.1 L 13 58.7 Q 8 50 13 41.3 L 22.5 24.9 Q 27.5 16.2 37.5 16.2 L 56.5 16.2 Q 66.5 16.2 71.5 24.9 L 81 41.3 Q 86 50 81 58.7 Z",
    eyes: [
      [51, 50, 7.6, 17],
      [64, 46, 7.6, 15.5],
    ],
  },
  {
    id: "capsule",
    label: "胶囊",
    motion: "bouncy",
    path: "M 47 10 C 64 10 74 21 74 38 L 74 62 C 74 79 64 89 47 89 C 30 89 20 79 20 62 L 20 38 C 20 21 30 10 47 10 Z",
    eyes: [
      [51, 44, 7, 16],
      [63, 40, 7, 14.5],
    ],
  },
  {
    id: "star",
    label: "星芒",
    motion: "angular",
    path: "M 49.9 16.8 L 56.5 30.2 Q 59.3 36 65.8 36.9 L 80.5 39.1 Q 86.9 40 82.3 44.6 L 71.6 55 Q 67 59.5 68.1 65.9 L 70.6 80.6 Q 71.7 87 65.9 84 L 52.8 77 Q 47 74 41.2 77 L 28.1 84 Q 22.3 87 23.4 80.6 L 25.9 65.9 Q 27 59.5 22.4 55 L 11.7 44.6 Q 7.1 40 13.5 39.1 L 28.2 36.9 Q 34.7 36 37.5 30.2 L 44.1 16.8 Q 47 11 49.9 16.8 Z",
    eyes: [
      [50, 56, 6.8, 14],
      [62, 52, 6.8, 13],
    ],
  },
  {
    id: "sprout",
    label: "萌芽",
    motion: "bouncy",
    path: "M 47 26 C 44 14 52 5 64 6 C 66 17 59 25 49 27 C 70 28 85 42 85 60 C 85 77 69 89 47 89 C 25 89 10 77 10 60 C 10 42 25 27 45 27 Z",
    eyes: [
      [51, 60, 7.6, 17],
      [64, 56, 7.6, 15.5],
    ],
  },
  {
    id: "cat",
    label: "猫耳",
    motion: "bouncy",
    path: "M 17 15 C 21 12 32 20 37 26 C 44 24 52 24 59 26 C 64 20 75 12 79 15 C 83 19 83 34 82 41 C 86 48 87 54 87 60 C 87 78 70 89 48 89 C 26 89 9 78 9 60 C 9 54 10 48 14 41 C 13 34 13 19 17 15 Z",
    eyes: [
      [53, 58, 7.6, 17],
      [66, 54, 7.6, 15.5],
    ],
  },
  {
    id: "shield",
    label: "盾牌",
    motion: "angular",
    path: "M 47 10 C 56 15 70 18 82 18 C 84 50 75 76 47 90 C 19 76 10 50 12 18 C 24 18 38 15 47 10 Z",
    eyes: [
      [51, 46, 7, 15],
      [63, 42, 7, 14],
    ],
  },
  {
    id: "prism",
    label: "晶体",
    motion: "angular",
    path: "M 53.5 14.6 L 77.5 31.4 Q 84 36 81.8 43.7 L 72.2 78.3 Q 70 86 62 86 L 32 86 Q 24 86 21.8 78.3 L 12.2 43.7 Q 10 36 16.5 31.4 L 40.5 14.6 Q 47 10 53.5 14.6 Z",
    eyes: [
      [51, 52, 7.6, 17],
      [64, 48, 7.6, 15.5],
    ],
  },
];

/** 主控专属造型。 */
export const MASTER_SHAPE_ID: MascotShapeId = "kunpeng";
/** 主控专属配色。 */
export const MASTER_COLOR_ID: MascotColorId = "abyss";

/** 子 Bot 可选、可自动分配的造型（鲲鹏留给主控）。 */
export const SUB_BOT_SHAPES: readonly MascotShapeDef[] = MASCOT_SHAPES.filter(
  (shape) => shape.id !== MASTER_SHAPE_ID,
);

export const MASCOT_COLORS: readonly MascotColorDef[] = [
  { id: "abyss", label: "沧溟", ink: ["#2F6BD8", "#6E9BF2"],
    gradient: { light: [[0, "#1B2E7A"], [0.55, "#2F6BD8"], [1, "#1FB4D2"]], dark: [[0, "#5B7CFA"], [0.55, "#4FA3F7"], [1, "#5EE0EC"]] }, },
  { id: "obsidian", label: "墨黑", ink: ["#26252B", "#ECEAE6"], },
  { id: "cobalt", label: "钴蓝", ink: ["#2F6BD8", "#6E9BF2"], },
  { id: "cyan", label: "青瓷", ink: ["#0EA5C6", "#38C6E4"], },
  { id: "emerald", label: "翠绿", ink: ["#16A06C", "#3CCB8F"], },
  { id: "amber", label: "琥珀", ink: ["#F0A21B", "#F6B845"], },
  { id: "coral", label: "珊瑚", ink: ["#F0643A", "#F6875E"], },
  { id: "rose", label: "樱粉", ink: ["#E83E72", "#F2678F"], },
  { id: "violet", label: "紫罗兰", ink: ["#8257E6", "#A285F2"], },
  { id: "indigo", label: "靛蓝", ink: ["#4B4FD8", "#7B7FF0"], },
  { id: "mint", label: "薄荷", ink: ["#2BB5A0", "#4FD1BC"], },
  { id: "slate", label: "银灰", ink: ["#64748B", "#94A3B8"], },
  { id: "aurora", label: "极光", ink: ["#13B4C9", "#38CFE0"],
    gradient: { light: [[0, "#7BE3A6"], [0.45, "#13C3CF"], [1, "#2F82E8"]], dark: [[0, "#8FF0B6"], [0.45, "#2ED6E0"], [1, "#5C9DF2"]] }, },
];

/** 自动分配给子 Bot 的颜色：不含主控的沧溟、偏暗的墨黑与银灰（这些要手选）。 */
const AUTO_COLORS = MASCOT_COLORS.filter(
  (c) => c.id !== MASTER_COLOR_ID && c.id !== "obsidian" && c.id !== "slate",
);

/** FNV-1a 确定性哈希，保证每个 Bot 拥有稳定专属造型、配色与错峰动画相位。 */
export function hashSeed(seed: string): number {
  let h = 2166136261 >>> 0;
  for (let i = 0; i < seed.length; i++) {
    h ^= seed.charCodeAt(i);
    h = Math.imul(h, 16777619) >>> 0;
  }
  return h >>> 0;
}

/** v1 主控的默认形象（黑白灵珠）：没有手动改过的主控统一换成鲲鹏。 */
function legacyMasterLook(shape?: string | null, color?: string | null): boolean {
  return (!shape || shape === "orb") && (!color || color === "obsidian");
}

export function resolveMascotShape(
  id: string,
  shape?: string | null,
  isMaster?: boolean,
  color?: string | null,
): MascotShapeDef {
  if (isMaster && legacyMasterLook(shape, color)) return MASCOT_SHAPES[0]!;
  if (shape) {
    const exact = MASCOT_SHAPES.find((item) => item.id === shape);
    // 鲲鹏只给主控：主控换人之后，原来的主控回到按 ID 分配的造型。
    if (exact && (isMaster || exact.id !== MASTER_SHAPE_ID)) return exact;
  }
  if (isMaster) return MASCOT_SHAPES[0]!;
  return SUB_BOT_SHAPES[hashSeed(`shape:${id}`) % SUB_BOT_SHAPES.length]!;
}

export function resolveMascotColor(
  id: string,
  color?: string | null,
  isMaster?: boolean,
  shape?: string | null,
): MascotColorDef {
  if (isMaster && legacyMasterLook(shape, color)) return MASCOT_COLORS[0]!;
  if (color) {
    const exact = MASCOT_COLORS.find((item) => item.id === color);
    if (exact) return exact;
  }
  if (isMaster) return MASCOT_COLORS[0]!;
  return AUTO_COLORS[hashSeed(`color:${id}`) % AUTO_COLORS.length]!;
}

/** 色票的 CSS 背景：渐变色用浅色主题的那组。 */
export function colorSwatch(color: MascotColorDef): string {
  if (!color.gradient) return color.ink[0];
  return `linear-gradient(135deg, ${color.gradient.light.map(([at, c]) => `${c} ${at * 100}%`).join(", ")})`;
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
    shape: resolveMascotShape(bot.id, bot.avatar_shape, bot.is_master, bot.avatar_color),
    color: resolveMascotColor(bot.id, bot.avatar_color, bot.is_master, bot.avatar_shape),
    image: bot.avatar_image || "",
  };
}
