export type GrokBotState =
  | "idle"
  | "typing"
  | "working"
  | "done"
  | "alert"
  | "notify"
  | "sleeping"
  | "sad"
  | "listening";

export type GrokBotExpression =
  | "normal"
  | "happy"
  | "squint"
  | "surprised"
  | "round"
  | "sleepy"
  | "sad"
  | "focused";

export interface GrokBotOptions {
  shape?: string;
  color?: string;
  size?: number;
  state?: GrokBotState;
  expression?: GrokBotExpression;
  eyeColor?: string;
  followPointer?: boolean;
  autonomous?: boolean;
  extent?: number;
  still?: boolean;
}

export interface GrokBotShapeMeta {
  name: string;
  label: string;
  pts: Float32Array;
  eye: readonly [number, number, number];
}

export declare class GrokBot {
  static SHAPES: Record<string, GrokBotShapeMeta>;
  static SHAPE_NAMES: string[];
  static PICKER_SHAPES: readonly string[];
  static COLORS: Record<string, string>;
  static PICKER_COLORS: readonly string[];
  static STATES: readonly GrokBotState[];
  static STATE_LABELS: Record<GrokBotState, string>;
  static EXPRESSIONS: readonly GrokBotExpression[];
  static shapePath(name: string): string;
  static toSVG(shape?: string, color?: string, size?: number): string;

  svg: SVGSVGElement;
  baseShape: string;
  color: string;
  state: GrokBotState;
  expression: GrokBotExpression;

  constructor(host: Element, options?: GrokBotOptions);

  setColor(color: string): this;
  setShape(name: string, options?: { boing?: boolean }): this;
  setSize(px: number): this;
  setExpression(name: GrokBotExpression, instant?: boolean): this;
  look(x: number, y: number, hold?: number): this;
  setState(state: GrokBotState): this;
  blink(double?: boolean): this;
  wink(side?: "L" | "R"): this;
  bounce(power?: number): this;
  shake(): this;
  surprise(): this;
  spin(dir?: number, options?: { turns?: number; dur?: number; tilt?: number }): this;
  intro(): this;
  spit(): this;
  morph(name: string): this;
  destroy(): void;
}

export default GrokBot;
