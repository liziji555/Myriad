import { useEffect, useRef, useState, type CSSProperties } from "react";
import {
  grokStateFromMascotState,
  mascotStateFromPresence,
  resolveMascotColor,
  resolveMascotShape,
  type MascotState,
} from "../api/mascotShapes";
import type { PresenceState } from "../api/presence";
import type { Bot } from "../api/types";
import { GrokBot } from "../vendor/grok-bot-characters/grokbot";
import "../styles/mascot.css";

export interface BotMascotProps {
  id: string;
  name: string;
  isMaster?: boolean;
  shape?: string;
  color?: string;
  image?: string;
  state?: PresenceState | "streaming" | MascotState;
  activeTool?: string;
  size?: number;
  /** 是否开启实时鼠标眼神追踪（适合大尺寸中枢卡、档案页与形象预览）。 */
  gaze?: boolean;
  /** 是否允许点击弹跳/眨眼/翻滚互动。 */
  interactive?: boolean;
  /** 是否在右下角显示状态角标。 */
  showBadge?: boolean;
  /** 静态渲染（不启动动画循环，适合极小尺寸拼图或选项预览）。 */
  still?: boolean;
  className?: string;
}

function detectDarkTheme(): boolean {
  if (typeof document === "undefined") return false;
  const scheme = document.documentElement.style.colorScheme;
  if (scheme === "light") return false;
  if (scheme === "dark") return true;
  const t = document.documentElement.dataset.theme;
  if (t === "paper" || t === "light") return false;
  if (t === "obsidian" || t === "slate" || t === "dark") return true;
  return (
    typeof window !== "undefined" &&
    Boolean(window.matchMedia?.("(prefers-color-scheme: dark)").matches)
  );
}

function prefersReducedMotion(): boolean {
  if (typeof window === "undefined") return false;
  return Boolean(window.matchMedia?.("(prefers-reduced-motion: reduce)").matches);
}

/**
 * 开源 Grok Bot 原版动态角色模型（基于 ThePeeps191/grok-bot-characters，MIT）：
 * - 13 种 SDF 无缝变形造型 × 11 种原版纯色
 * - 球面透视斜眼、弹簧果冻物理、自动眨眼与鼠标眼神追踪
 * - 原版 Wait（三点跳动）、Work（变形 + 彩虹轨道）、Alert（感叹号）、Done（笑眼弹跳）、Sleeping（Zzz）动画
 */
export function BotMascot({
  id,
  name,
  isMaster = false,
  shape,
  color,
  image,
  state,
  activeTool,
  size = 28,
  gaze = false,
  interactive = false,
  showBadge = true,
  still,
  className,
}: BotMascotProps) {
  const hostRef = useRef<HTMLSpanElement>(null);
  const botRef = useRef<GrokBot | null>(null);
  const pokeCountRef = useRef(0);
  const [isDark, setIsDark] = useState(detectDarkTheme);

  // 监听 2.0 主题切换（Obsidian / Paper / Slate / 跟随系统 / 自定义底色）
  useEffect(() => {
    if (typeof document === "undefined" || typeof MutationObserver === "undefined") return;
    const sync = () => setIsDark(detectDarkTheme());
    sync();
    const obs = new MutationObserver(sync);
    obs.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme", "style"],
    });
    const mq =
      typeof window !== "undefined" ? window.matchMedia?.("(prefers-color-scheme: dark)") : null;
    mq?.addEventListener?.("change", sync);
    return () => {
      obs.disconnect();
      mq?.removeEventListener?.("change", sync);
    };
  }, []);

  const canonicalState = mascotStateFromPresence(state, activeTool);
  const grokState = grokStateFromMascotState(canonicalState);
  const shapeDef = resolveMascotShape(id, shape, isMaster);
  const colorDef = resolveMascotColor(id, color, isMaster);
  const effectiveHex = isDark && colorDef.darkHex ? colorDef.darkHex : colorDef.hex;
  const renderStill = Boolean(still || size <= 20 || prefersReducedMotion());
  // 静态模式下 GrokBot 仅在构造时绘制一次，视觉属性变化时重建实例；动态模式下为空串，走原生方法平滑过渡。
  const stillKey = renderStill ? `${shapeDef.id}|${effectiveHex}|${size}|${grokState}` : "";

  // 挂载 / 销毁原版 GrokBot 实例
  useEffect(() => {
    if (image) return;
    const host = hostRef.current;
    if (!host) return;
    host.innerHTML = "";
    const instance = new GrokBot(host, {
      shape: shapeDef.id,
      color: effectiveHex,
      size,
      state: grokState,
      followPointer: gaze && !renderStill,
      autonomous: !renderStill,
      still: renderStill,
      extent: 1.18,
    });
    botRef.current = instance;
    return () => {
      instance.destroy();
      botRef.current = null;
    };
  }, [image, gaze, renderStill, stillKey]);

  // 造型变化：弹簧果冻无缝变形
  useEffect(() => {
    const inst = botRef.current;
    if (!inst) return;
    if (inst.baseShape !== shapeDef.id) {
      inst.setShape(shapeDef.id, { boing: !renderStill });
    }
  }, [shapeDef.id, renderStill]);

  // 颜色 / 主题变化
  useEffect(() => {
    const inst = botRef.current;
    if (!inst) return;
    if (inst.color !== effectiveHex) {
      inst.setColor(effectiveHex);
    }
  }, [effectiveHex]);

  // 尺寸变化
  useEffect(() => {
    botRef.current?.setSize(size);
  }, [size]);

  // 状态变化
  useEffect(() => {
    const inst = botRef.current;
    if (!inst) return;
    if (inst.state !== grokState) {
      inst.setState(grokState);
    }
  }, [grokState]);

  const handlePoke = () => {
    if (!interactive || canonicalState === "sleeping" || renderStill) return;
    const inst = botRef.current;
    if (!inst) return;
    pokeCountRef.current += 1;
    if (pokeCountRef.current % 3 === 0) {
      inst.spin(1);
    } else {
      inst.bounce(1.05);
      inst.wink(pokeCountRef.current % 2 === 0 ? "L" : "R");
    }
  };

  const style: CSSProperties = {
    "--sa-mascot-size": `${size}px`,
  } as CSSProperties;

  const badge =
    showBadge && size >= 22
      ? canonicalState === "waiting"
        ? { cls: "sa-mascot-badge--waiting", text: "?" }
        : canonicalState === "error"
          ? { cls: "sa-mascot-badge--error", text: "" }
          : canonicalState === "working" ||
              canonicalState === "thinking" ||
              canonicalState === "searching" ||
              canonicalState === "sending"
            ? { cls: "sa-mascot-badge--working", text: "" }
            : canonicalState === "done"
              ? { cls: "sa-mascot-badge--done", text: "" }
              : null
      : null;

  return (
    <span
      className={className ? `sa-mascot ${className}` : "sa-mascot"}
      style={style}
      data-state={canonicalState}
      data-shape={shapeDef.id}
      data-color={colorDef.id}
      data-interactive={interactive ? "true" : undefined}
      onClick={interactive ? handlePoke : undefined}
      aria-hidden="true"
    >
      {image ? (
        <img className="sa-mascot-photo" src={image} alt={name} draggable={false} />
      ) : (
        <span ref={hostRef} className="sa-grok-host" />
      )}

      {badge && <span className={`sa-mascot-badge ${badge.cls}`}>{badge.text}</span>}
    </span>
  );
}

/** 协作房间（群聊）多 Bot 拼图头像：展示前 3~4 位成员的专属 Grok Bot 模型。 */
export function RoomMascotCollage({
  members,
  size = 28,
}: {
  members: readonly Bot[];
  size?: number;
}) {
  const shown = members.slice(0, members.length > 4 ? 3 : 4);
  const extra = members.length > 4 ? members.length - 3 : 0;
  const count = Math.min(Math.max(members.length, 2), 4);
  const cell = Math.max(10, Math.floor((size - 6) / 2));
  return (
    <span
      className="sa-room-collage"
      data-count={count}
      style={{ "--sa-collage-size": `${size}px` } as CSSProperties}
      aria-hidden="true"
    >
      {shown.map((bot) => (
        <BotMascot
          key={bot.id}
          id={bot.id}
          name={bot.name}
          isMaster={bot.is_master}
          shape={bot.avatar_shape}
          color={bot.avatar_color}
          image={bot.avatar_image}
          size={cell}
          showBadge={false}
          still
        />
      ))}
      {extra > 0 && <span className="sa-room-collage-more">+{extra}</span>}
    </span>
  );
}

/** 主 Bot 头像右下角的星标。 */
export function MasterStar({ className }: { className?: string }) {
  return (
    <svg
      className={className ? `sa-master-star ${className}` : "sa-master-star"}
      viewBox="0 0 24 24"
      role="img"
      aria-label="主 Bot"
    >
      <path d="M12 2.6l2.9 5.9 6.5.9-4.7 4.6 1.1 6.5L12 17.4l-5.8 3.1 1.1-6.5L2.6 9.4l6.5-.9L12 2.6z" />
    </svg>
  );
}
