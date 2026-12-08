import type { PresenceState } from "./presence";
import type { Bot } from "./types";

export type MascotShapeId =
  | "blob"
  | "pebble"
  | "squircle"
  | "tablet"
  | "wedge"
  | "hex"
  | "cloud"
  | "teardrop"
  | "bird"
  | "star"
  | "moon"
  | "bear"
  | "cat"
  | "bunny"
  | "octopus"
  | "orange"
  | "clover"
  | "acorn"
  | "ghost"
  | "gourd"
  | "cap"
  | "robot"
  | "plus"
  | "fish"
  | "frog"
  | "gem"
  | "heart"
  | "chick"
  | "mushroom";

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

export interface MascotShapeDef {
  id: MascotShapeId;
  label: string;
  motion: MascotMotionClass;
  /** 224×224（中心 112,112）归一化 SVG 路径。 */
  path?: string;
  /** 由几块拼成的造型；`round` 是描边宽度，用来把尖角磨圆或画出圆头的触手。 */
  parts?: readonly MascotPart[];
  /** 从身体上挖掉的部分（月牙缺口、蘑菇斑点）。 */
  cuts?: readonly string[];
  /** 眼睛中心微调（相对于 112,104）。 */
  eyeOffsetX?: number;
  eyeOffsetY?: number;
  /** 眼睛缩放，造型脸小时用。 */
  eyeScale?: number;
}

export interface MascotPart {
  d: string;
  round?: number;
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


const n1 = (v: number) => Math.round(v * 10) / 10;

function circle(cx: number, cy: number, r: number): string {
  return `M${n1(cx - r)} ${cy}a${r} ${r} 0 1 0 ${2 * r} 0a${r} ${r} 0 1 0 ${-2 * r} 0Z`;
}

function ellipse(cx: number, cy: number, rx: number, ry: number, deg = 0): string {
  const a = (deg * Math.PI) / 180;
  const x = n1(rx * Math.cos(a));
  const y = n1(rx * Math.sin(a));
  return `M${n1(cx + x)} ${n1(cy + y)}A${rx} ${ry} ${deg} 1 0 ${n1(cx - x)} ${n1(cy - y)}A${rx} ${ry} ${deg} 1 0 ${n1(cx + x)} ${n1(cy + y)}Z`;
}

function roundRect(x: number, y: number, w: number, h: number, r: number): string {
  return `M${x + r} ${y}H${x + w - r}A${r} ${r} 0 0 1 ${x + w} ${y + r}V${y + h - r}A${r} ${r} 0 0 1 ${x + w - r} ${y + h}H${x + r}A${r} ${r} 0 0 1 ${x} ${y + h - r}V${y + r}A${r} ${r} 0 0 1 ${x + r} ${y}Z`;
}

function poly(points: readonly (readonly [number, number])[]): string {
  return `M${points.map(([x, y]) => `${n1(x)} ${n1(y)}`).join("L")}Z`;
}

function starPoints(cx: number, cy: number, outer: number, inner: number): [number, number][] {
  return Array.from({ length: 10 }, (_, i) => {
    const r = i % 2 === 0 ? outer : inner;
    const a = -Math.PI / 2 + (i * Math.PI) / 5;
    return [cx + r * Math.cos(a), cy + r * Math.sin(a)] as [number, number];
  });
}

/** 造型，坐标系 viewBox="-18 -18 260 260"，中心 (112,112)。 */
export const MASCOT_SHAPES: readonly MascotShapeDef[] = [
  {
    id: "blob",
    label: "圆团",
    motion: "soft",
    path: "M205 112C205 124.9 202.3 137.9 197 149.7C192.1 160.8 184.9 171 176.1 179.4C145.9 208.1 100 213.2 64.2 191.8C55.7 186.7 48 180.2 41.6 172.7C34.6 164.7 29.1 155.4 25.2 145.5C21.1 134.8 19 123.4 19 112C19 99.1 21.7 86.1 27 74.3C31.9 63.2 39.1 53 47.9 44.6C78.1 15.9 124 10.8 159.8 32.2C168.3 37.3 176 43.8 182.4 51.3C189.4 59.3 194.9 68.6 198.8 78.5C202.9 89.2 205 100.6 205 112Z",
  },
  {
    id: "pebble",
    label: "鹅卵",
    motion: "soft",
    path: "M204.7 112.8C205 116.6 205.1 120.6 204.9 124.5C204.7 128.5 204.3 132.3 203.5 136.2C202.8 140.1 201.8 144.1 200.5 147.8C199 151.5 197.4 155.3 195.5 158.8C193.6 162.3 191.3 165.7 188.8 168.9C186.2 172 183.4 175 180.4 177.7C177.4 180.4 174.1 182.8 170.7 184.9C167.3 187.1 163.6 188.9 159.9 190.5C156.2 191.9 152.4 193.2 148.5 194.1C144.7 195 140.9 195.7 137 196C133.1 196.4 129.3 196.5 125.5 196.4C121.7 196.4 117.9 196.1 114.2 195.6C110.5 195.2 106.9 194.5 103.3 193.8C99.8 193 96.3 192.1 92.8 191.1C89.4 190.1 85.9 189 82.5 187.7C79.1 186.5 75.8 185.2 72.5 183.7C69.1 182.2 65.8 180.6 62.6 178.8C59.3 177 56 175 53 172.8C49.8 170.7 46.8 168.3 43.9 165.7C41 163.1 38.2 160.3 35.6 157.2C33.1 154.2 30.7 150.9 28.7 147.6C26.7 144.1 24.9 140.4 23.4 136.6C22 132.9 20.8 129 20.1 125C19.3 121 19 116.9 19 112.8C18.9 108.8 19.3 104.7 20.1 100.7C20.8 96.7 21.9 92.7 23.3 88.9C24.7 85.1 26.5 81.4 28.4 78C30.3 74.5 32.6 71.2 35 68C37.4 64.9 40.1 61.9 42.9 59.2C45.6 56.4 48.6 53.8 51.6 51.4C54.6 49 57.8 46.9 61 44.8C64.2 42.8 67.5 40.9 70.8 39.3C74.2 37.5 77.7 36 81.2 34.7C84.7 33.3 88.3 32.2 91.9 31.2C95.5 30.2 99.2 29.3 102.9 28.8C106.6 28.2 110.4 27.8 114.2 27.6C118 27.5 121.8 27.5 125.6 27.9C129.4 28.3 133.2 28.8 137 29.7C140.7 30.5 144.3 31.7 148 33C151.5 34.4 155 36 158.4 37.9C161.7 39.8 164.9 41.8 168 44.1C171 46.5 173.9 48.9 176.6 51.7C179.4 54.3 181.9 57.2 184.3 60.2C186.6 63.2 188.7 66.3 190.7 69.5C192.6 72.8 194.4 76.2 196 79.6C197.6 83.1 198.9 86.6 200.1 90.3C201.3 93.9 202.3 97.6 203 101.3C203.8 105.1 204.3 108.9 204.7 112.8Z",
  },
  {
    id: "squircle",
    label: "方圆",
    motion: "bouncy",
    path: "M205 112C205 123.7 204.8 139.1 204.6 147.2C204.3 155.4 204 156.9 203.4 160.8C202.9 164.8 202.3 167.8 201.5 170.8C200.7 173.8 199.9 176.4 198.8 178.8C197.8 181.3 196.6 183.4 195.3 185.4C194 187.4 192.5 189.2 190.8 190.8C189.2 192.5 187.4 194 185.4 195.3C183.4 196.6 181.3 197.8 178.8 198.8C176.4 199.9 173.8 200.7 170.8 201.5C167.8 202.3 164.8 202.9 160.8 203.4C156.9 204 155.4 204.3 147.2 204.6C139.1 204.8 123.7 205 112 205C100.2 205 84.9 204.8 76.7 204.6C68.5 204.3 67.1 204 63.2 203.4C59.2 202.9 56.1 202.3 53.1 201.5C50.1 200.7 47.5 199.9 45.2 198.8C42.7 197.8 40.6 196.6 38.6 195.3C36.6 194 34.7 192.5 33.1 190.8C31.5 189.2 30 187.4 28.6 185.4C27.3 183.4 26.2 181.3 25.2 178.8C24.1 176.4 23.2 173.8 22.4 170.8C21.6 167.8 21 164.8 20.5 160.8C20 156.9 19.6 155.4 19.3 147.2C19.1 139.1 19 123.7 19 112C19 100.2 19.1 84.9 19.3 76.7C19.6 68.5 20 67.1 20.5 63.2C21 59.2 21.6 56.1 22.4 53.1C23.2 50.1 24.1 47.5 25.2 45.2C26.2 42.7 27.3 40.6 28.6 38.6C30 36.6 31.5 34.7 33.1 33.1C34.7 31.5 36.6 30 38.6 28.6C40.6 27.3 42.7 26.2 45.2 25.2C47.5 24.1 50.1 23.2 53.1 22.4C56.1 21.6 59.2 21 63.2 20.5C67.1 20 68.5 19.6 76.7 19.3C84.9 19.1 100.2 19 112 19C123.7 19 139.1 19.1 147.2 19.3C155.4 19.6 156.9 20 160.8 20.5C164.8 21 167.8 21.6 170.8 22.4C173.8 23.2 176.4 24.1 178.8 25.2C181.3 26.2 183.4 27.3 185.4 28.6C187.4 30 189.2 31.5 190.8 33.1C192.5 34.7 194 36.6 195.3 38.6C196.6 40.6 197.8 42.7 198.8 45.2C199.9 47.5 200.7 50.1 201.5 53.1C202.3 56.1 202.9 59.2 203.4 63.2C204 67.1 204.3 68.5 204.6 76.7C204.8 84.9 205 100.2 205 112Z",
  },
  {
    id: "tablet",
    label: "药片",
    motion: "bouncy",
    path: "M79.4 51.6L144.6 51.6C177.9 51.6 205 78.6 205 112C205 145.3 177.9 172.4 144.6 172.4L79.4 172.4C46 172.4 19 145.3 19 112C19 78.6 46 51.6 79.4 51.6Z",
  },
  {
    id: "wedge",
    label: "三角",
    motion: "angular",
    eyeOffsetY: 22,
    path: "M81.8 53.1Q112 0.9 142.2 53.1L195.1 144.7Q225.3 197 164.9 197L59.1 197Q-1.3 197 28.9 144.7Z",
  },
  {
    id: "hex",
    label: "六边",
    motion: "angular",
    path: "M196.3 143.6Q196.3 160.6 181.5 169.2L126.8 200.7Q112 209.3 97.2 200.7L42.6 169.2Q27.7 160.6 27.7 143.6L27.7 80.4Q27.7 63.4 42.6 54.8L97.2 23.3Q112 14.7 126.8 23.3L181.5 54.8Q196.3 63.4 196.3 80.4Z",
  },
  {
    id: "cloud",
    label: "云朵",
    motion: "soft",
    eyeOffsetY: 8,
    path: "M199.7 110.4C201.3 113.2 202.5 116.2 203.4 119.3C204.2 122.3 204.8 125.6 204.9 128.7C205.1 131.9 204.9 135.1 204.4 138.2C203.9 141.3 203 144.4 201.8 147.3C200.6 150.2 199.1 153 197.3 155.6C195.5 158.1 193.4 160.6 191.1 162.7C188.7 164.9 186.1 166.8 183.4 168.3C180.6 169.9 177.6 171.2 174.5 172.1C171.5 173.1 168.2 173.7 164.9 173.9C161.6 174.1 158 173.5 154.9 173.4C151.8 173.3 148.8 172.7 146.4 173.4C144.1 174.2 142.8 176.6 140.8 178C138.8 179.3 136.7 180.6 134.4 181.7C132.2 182.7 129.9 183.7 127.5 184.4C125.1 185.2 122.7 185.8 120.3 186.2C117.8 186.5 115.3 186.7 112.8 186.7C110.3 186.7 107.8 186.5 105.4 186.2C102.9 185.8 100.4 185.2 98 184.4C95.7 183.7 93.4 182.7 91.2 181.7C89 180.6 86.8 179.3 84.9 178C82.8 176.6 81.7 173.8 79.1 173.4C76.6 172.9 72.8 174.8 69.5 175.2C66.3 175.5 62.8 175.7 59.5 175.4C56.2 175.1 52.9 174.4 49.8 173.4C46.7 172.4 43.7 171.1 40.9 169.4C38.1 167.8 35.5 165.8 33.2 163.6C30.8 161.4 28.7 159 26.9 156.4C25.1 153.7 23.5 150.8 22.3 147.9C21.1 144.9 20.2 141.8 19.7 138.6C19.1 135.5 18.9 132.2 19 129C19.2 125.8 19.7 122.6 20.6 119.5C21.4 116.4 22.6 113.3 24.1 110.4C25.6 107.5 27.5 104.7 29.6 102.2C31.8 99.7 34.5 97.4 37 95.3C39.5 93.3 43.3 91.9 44.6 89.7C45.8 87.5 44.4 84.7 44.6 82.2C44.9 79.7 45.3 77.1 45.9 74.7C46.5 72.2 47.3 69.7 48.4 67.3C49.3 65 50.6 62.7 51.9 60.4C53.3 58.3 54.9 56.1 56.6 54.2C58.3 52.2 60.2 50.3 62.2 48.7C64.2 47.1 66.3 45.5 68.6 44.2C70.8 42.9 73.2 41.7 75.6 40.7C78 39.8 80.5 39.1 83 38.5C85.5 37.9 88.1 37.5 90.7 37.4C93.2 37.2 95.8 37.2 98.3 37.5C100.8 37.7 103.4 38.2 105.8 38.7C108.1 39.4 110.5 40.2 112.8 41.1C115.1 42.1 117.3 43.2 119.3 44.5C121.3 45.7 123.1 47.9 125.1 48.6C127.1 49.2 129.3 48.6 131.7 48.4C134 48.1 136.6 47.2 139.1 47C141.6 46.8 144.1 46.8 146.7 47C149.2 47.2 151.8 47.6 154.3 48.4C156.8 49 159.2 49.9 161.5 51.1C163.9 52.2 166.2 53.5 168.2 55C170.3 56.5 172.3 58.3 174.1 60.1C175.9 62 177.5 64.1 178.9 66.2C180.3 68.4 181.6 70.8 182.6 73.1C183.6 75.5 184.4 78 184.9 80.5C185.5 83.1 185.6 85.7 185.9 88.3C186.2 90.8 185.1 93.4 186.5 95.7C187.9 98.1 191.8 99.9 194.1 102.4C196.2 104.9 198.1 107.6 199.7 110.4Z",
  },
  {
    id: "teardrop",
    label: "水滴",
    motion: "soft",
    eyeOffsetY: 22,
    path: "M121.5 24.9Q112 13.1 102.5 24.9L54.3 84.4C29.9 114.6 33 158.7 61.5 185.1C90 211.6 134.1 211.6 162.5 185.1C191 158.7 194.1 114.6 169.6 84.4Z",
  },
  {
    id: "bird",
    label: "小鸟",
    motion: "bouncy",
    eyeOffsetX: 10,
    parts: [
      { d: circle(122, 118, 80) },
      { d: poly([[56, 98], [20, 118], [56, 136]]), round: 20 },
      { d: poly([[184, 66], [214, 50], [206, 94]]), round: 18 },
    ],
  },
  {
    id: "star",
    label: "星星",
    motion: "angular",
    eyeOffsetY: 14,
    eyeScale: 0.82,
    parts: [{ d: poly(starPoints(112, 122, 88, 44)), round: 30 }],
  },
  {
    id: "moon",
    label: "月牙",
    motion: "soft",
    eyeOffsetX: 14,
    eyeScale: 0.9,
    parts: [{ d: circle(112, 112, 90) }],
    cuts: [circle(26, 126, 40)],
  },
  {
    id: "bear",
    label: "小熊",
    motion: "soft",
    eyeOffsetY: 18,
    parts: [{ d: circle(52, 56, 30) }, { d: circle(172, 56, 30) }, { d: circle(112, 128, 80) }],
  },
  {
    id: "cat",
    label: "小猫",
    motion: "soft",
    eyeOffsetY: 26,
    parts: [
      { d: poly([[40, 100], [46, 26], [98, 66]]), round: 24 },
      { d: poly([[184, 100], [178, 26], [126, 66]]), round: 24 },
      { d: ellipse(112, 134, 86, 72) },
    ],
  },
  {
    id: "bunny",
    label: "兔子",
    motion: "bouncy",
    eyeOffsetY: 46,
    eyeScale: 0.86,
    parts: [
      { d: ellipse(84, 64, 18, 50, -8) },
      { d: ellipse(140, 64, 18, 50, 8) },
      { d: ellipse(112, 150, 74, 60) },
    ],
  },
  {
    id: "octopus",
    label: "章鱼",
    motion: "soft",
    eyeOffsetY: -6,
    parts: [
      { d: "M66 140Q52 166 44 196", round: 28 },
      { d: "M96 150Q92 178 96 206", round: 28 },
      { d: "M128 150Q132 178 128 206", round: 28 },
      { d: "M158 140Q172 166 180 196", round: 28 },
      { d: ellipse(112, 100, 80, 72) },
    ],
  },
  {
    id: "orange",
    label: "橘子",
    motion: "bouncy",
    eyeOffsetY: 22,
    parts: [
      { d: "M112 50L116 26", round: 12 },
      { d: ellipse(144, 32, 26, 13, -24) },
      { d: circle(112, 128, 80) },
    ],
  },
  {
    id: "clover",
    label: "四叶草",
    motion: "soft",
    eyeOffsetY: 8,
    eyeScale: 0.9,
    parts: [
      { d: circle(112, 62, 44) },
      { d: circle(162, 112, 44) },
      { d: circle(112, 162, 44) },
      { d: circle(62, 112, 44) },
      { d: circle(112, 112, 54) },
    ],
  },
  {
    id: "acorn",
    label: "橡果",
    motion: "bouncy",
    eyeOffsetY: 34,
    eyeScale: 0.9,
    parts: [
      { d: "M112 40L120 18", round: 14 },
      { d: ellipse(112, 138, 72, 68) },
      { d: "M24 96C24 58 64 38 112 38C160 38 200 58 200 96Q112 116 24 96Z", round: 8 },
    ],
  },
  {
    id: "ghost",
    label: "幽灵",
    motion: "soft",
    eyeOffsetY: -8,
    parts: [
      {
        d: "M32 112A80 80 0 0 1 192 112V188Q180 204 166 190Q152 176 139 190Q125 204 112 190Q99 176 85 190Q72 204 58 190Q44 176 32 188Z",
        round: 10,
      },
    ],
  },
  {
    id: "gourd",
    label: "葫芦",
    motion: "bouncy",
    eyeOffsetY: 44,
    eyeScale: 0.86,
    parts: [
      { d: "M112 26L120 12", round: 10 },
      { d: circle(112, 72, 46) },
      { d: circle(112, 148, 64) },
    ],
  },
  {
    id: "cap",
    label: "帽子",
    motion: "bouncy",
    eyeOffsetY: 8,
    eyeScale: 0.8,
    parts: [
      { d: circle(112, 64, 10) },
      { d: ellipse(112, 150, 100, 26) },
      { d: "M38 150A74 74 0 0 1 186 150Z" },
    ],
  },
  {
    id: "robot",
    label: "机器人",
    motion: "angular",
    eyeOffsetY: 22,
    parts: [
      { d: "M112 64V30", round: 10 },
      { d: circle(112, 26, 14) },
      { d: roundRect(16, 106, 26, 46, 10) },
      { d: roundRect(182, 106, 26, 46, 10) },
      { d: roundRect(34, 62, 156, 128, 36) },
    ],
  },
  {
    id: "plus",
    label: "十字",
    motion: "angular",
    eyeOffsetY: 8,
    eyeScale: 0.86,
    parts: [{ d: roundRect(74, 22, 76, 180, 26) }, { d: roundRect(22, 74, 180, 76, 26) }],
  },
  {
    id: "fish",
    label: "小鱼",
    motion: "soft",
    eyeOffsetX: -16,
    eyeOffsetY: 6,
    parts: [
      { d: poly([[160, 112], [212, 70], [212, 154]]), round: 24 },
      { d: ellipse(100, 112, 80, 64) },
    ],
  },
  {
    id: "frog",
    label: "青蛙",
    motion: "bouncy",
    eyeOffsetY: -18,
    eyeScale: 0.76,
    parts: [{ d: circle(84, 84, 32) }, { d: circle(140, 84, 32) }, { d: ellipse(112, 144, 94, 62) }],
  },
  {
    id: "gem",
    label: "宝石",
    motion: "angular",
    eyeOffsetY: -10,
    parts: [{ d: poly([[64, 44], [160, 44], [200, 94], [112, 192], [24, 94]]), round: 28 }],
  },
  {
    id: "heart",
    label: "爱心",
    motion: "bouncy",
    eyeOffsetY: 0,
    eyeScale: 0.9,
    parts: [
      {
        d: "M112 194C44 152 18 116 30 80C42 44 90 38 112 72C134 38 182 44 194 80C206 116 180 152 112 194Z",
        round: 14,
      },
    ],
  },
  {
    id: "chick",
    label: "小鸡",
    motion: "bouncy",
    eyeOffsetY: 16,
    parts: [
      { d: ellipse(100, 42, 11, 24, -20) },
      { d: ellipse(124, 40, 11, 24, 20) },
      { d: circle(112, 126, 80) },
    ],
  },
  {
    id: "mushroom",
    label: "蘑菇",
    motion: "soft",
    eyeOffsetY: 46,
    eyeScale: 0.72,
    parts: [
      { d: roundRect(72, 100, 80, 104, 34) },
      { d: "M22 112C22 58 62 28 112 28C162 28 202 58 202 112Q112 132 22 112Z", round: 8 },
    ],
    cuts: [circle(66, 76, 13), circle(150, 60, 10), circle(170, 98, 8)],
  },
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

/** 旧版造型、配色的名字，换成现在最接近的一个。 */
const LEGACY_SHAPES: Record<string, MascotShapeId> = {
  orb: "blob",
  capsule: "tablet",
  prism: "wedge",
  sprout: "teardrop",
  shield: "hex",
  // Grok Bot 角色引擎用过的造型名
  circle: "blob",
  diamond: "gem",
  sparkle: "star",
  flower: "clover",
  drop: "teardrop",
  pill: "tablet",
  triangle: "wedge",
  pentagon: "hex",
  gear: "hex",
  hexagon: "hex",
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

const DEFAULT_SHAPE_POOL = 8;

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
  // 没存造型的 Bot 只在最早的 8 款里挑，加新造型不会让老 Bot 变样
  const h = hashSeed(`shape:${id}`);
  return MASCOT_SHAPES[h % DEFAULT_SHAPE_POOL]!;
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
