import { useEffect, useRef, useState, type CSSProperties } from "react";
import {
  mascotStateFromPresence,
  mascotTimingFor,
  resolveMascotColor,
  resolveMascotShape,
  type MascotState,
} from "../api/mascotShapes";
import type { PresenceState } from "../api/presence";
import type { Bot } from "../api/types";
import { DsMark } from "./DsMark";
import { TaijiMascot } from "./TaijiMascot";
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
  /** 眼睛跟着鼠标看；默认 22px 及以上开启。 */
  gaze?: boolean;
  /** 鼠标放上去时笑成 ^ ^ 并微微歪头，默认开启。 */
  interactive?: boolean;
  /** 是否在右下角显示状态角标或右上角显示主 Bot 金星。 */
  showBadge?: boolean;
  className?: string;
}

/**
 * Bot 形象：多种造型 × 11 种纯色，带各状态的动作。
 * 眼睛跟着鼠标看，鼠标放上去笑成 ^ ^；其余为各运行状态的动作和表情。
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
  gaze,
  interactive = true,
  showBadge = true,
  className,
}: BotMascotProps) {
  const rootRef = useRef<HTMLSpanElement>(null);
  const [hovered, setHovered] = useState(false);
  const detectDark = () => {
    if (typeof document === "undefined") return false;
    const t = document.documentElement.dataset.theme;
    if (t === "paper" || t === "light") return false;
    if (t === "obsidian" || t === "slate" || t === "dark") return true;
    return typeof window !== "undefined" && window.matchMedia?.("(prefers-color-scheme: dark)").matches;
  };
  const [isDark, setIsDark] = useState(detectDark);

  // 监听主题切换（主 Bot 黑白太极在深色模式下自动切珍珠白，浅色模式下为黑曜石）
  useEffect(() => {
    if (typeof document === "undefined" || typeof MutationObserver === "undefined") return;
    const sync = () => setIsDark(detectDark());
    sync();
    const obs = new MutationObserver(sync);
    obs.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme", "style"] });
    const mq = typeof window !== "undefined" ? window.matchMedia?.("(prefers-color-scheme: dark)") : null;
    mq?.addEventListener?.("change", sync);
    return () => {
      obs.disconnect();
      mq?.removeEventListener?.("change", sync);
    };
  }, []);

  const canonicalState = mascotStateFromPresence(state, activeTool);
  const shapeDef = resolveMascotShape(id, shape, isMaster);
  const colorDef = resolveMascotColor(id, color, isMaster);
  const timing = mascotTimingFor(id);

  const tracking = (gaze ?? size >= 22) && canonicalState !== "sleeping" && !image;
  useEffect(() => {
    if (!tracking || !isMaster || image) return;
    return followPointer(rootRef);
  }, [tracking, isMaster, image]);

  const happy = interactive && hovered && canonicalState !== "sleeping";


  const style: CSSProperties = {
    "--sa-mascot-size": `${size}px`,
    "--sa-speed": String(timing.speed),
    "--sa-delay": `${timing.delaySec.toFixed(2)}s`,
    "--sa-gaze-ms": `${timing.gazeDelayMs}ms`,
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
      ref={rootRef}
      className={className ? `sa-mascot ${className}` : "sa-mascot"}
      style={style}
      data-state={canonicalState}
      data-shape={isMaster && !image ? "taiji" : shapeDef.id}
      data-color={colorDef.id}
      data-happy={happy ? "true" : undefined}
      onPointerEnter={interactive ? () => setHovered(true) : undefined}
      onPointerLeave={interactive ? () => setHovered(false) : undefined}
      onClick={interactive && (isMaster || image) ? () => hop(rootRef.current) : undefined}
      aria-hidden="true"
    >
      {image ? (
        <img className="sa-mascot-photo" src={image} alt={name} draggable={false} />
      ) : isMaster ? (
        <TaijiMascot
          state={happy ? "done" : canonicalState}
          dark={isDark}
          small={size < 40}
        />
      ) : (
        <DsMark
          seed={id}
          shape={shapeDef.id}
          color={colorDef}
          size={size}
          state={canonicalState}
          dark={isDark}
          follow={tracking}
          interactive={interactive}
        />
      )}

      {showBadge && isMaster && image && size >= 28 && (
        <span className="sa-mascot-badge sa-mascot-badge--master" title="主 Bot">
          ★
        </span>
      )}
      {badge && <span className={`sa-mascot-badge ${badge.cls}`}>{badge.text}</span>}
    </span>
  );
}

/** 协作房间（群聊）多 Bot 拼图头像：展示前 3~4 位成员的专属角色模型。 */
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

/** 太极和图片头像被点一下：跳起、压扁再弹回，不转圈。 */
function hop(el: HTMLElement | null) {
  const body = el?.firstElementChild as HTMLElement | SVGElement | null;
  if (!body?.animate || window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return;
  body.animate(
    [
      { transform: "translateY(0) scale(1, 1)" },
      { transform: "translateY(4%) scale(1.12, 0.86)", offset: 0.18 },
      { transform: "translateY(-22%) scale(0.92, 1.1) rotate(-6deg)", offset: 0.48 },
      { transform: "translateY(2%) scale(1.08, 0.92) rotate(3deg)", offset: 0.78 },
      { transform: "translateY(0) scale(1, 1)" },
    ],
    { duration: 560, easing: "cubic-bezier(0.3, 0, 0.3, 1)" },
  );
}

type GazeTarget = { current: HTMLElement | null };
const gazeTargets = new Set<GazeTarget>();
let pointer: { x: number; y: number } | null = null;
let gazeFrame = 0;

function aimEyes() {
  gazeFrame = 0;
  for (const target of gazeTargets) {
    const el = target.current;
    if (!el) continue;
    if (!pointer) {
      el.style.setProperty("--sa-gx", "0");
      el.style.setProperty("--sa-gy", "0");
      continue;
    }
    const rect = el.getBoundingClientRect();
    const dx = pointer.x - (rect.left + rect.width / 2);
    const dy = pointer.y - (rect.top + rect.height / 2);
    const dist = Math.hypot(dx, dy);
    // 离得越近眼睛转得越多，远处也会略微朝鼠标看
    const reach = Math.min(1, dist / Math.max(rect.width * 1.6, 90));
    const x = dist ? (dx / dist) * reach : 0;
    const y = dist ? (dy / dist) * reach : 0;
    el.style.setProperty("--sa-gx", x.toFixed(3));
    el.style.setProperty("--sa-gy", y.toFixed(3));
  }
}

function scheduleAim() {
  if (!gazeFrame) gazeFrame = window.requestAnimationFrame(aimEyes);
}

function onPointerMove(event: PointerEvent) {
  pointer = { x: event.clientX, y: event.clientY };
  scheduleAim();
}

function onPointerOut(event: PointerEvent) {
  if (event.relatedTarget) return;
  pointer = null;
  scheduleAim();
}

/** 所有 Bot 共用一个鼠标监听，每帧统一算一次视线。 */
function followPointer(target: GazeTarget): () => void {
  if (gazeTargets.size === 0) {
    window.addEventListener("pointermove", onPointerMove, { passive: true });
    document.addEventListener("pointerout", onPointerOut);
  }
  gazeTargets.add(target);
  scheduleAim();
  return () => {
    gazeTargets.delete(target);
    target.current?.style.setProperty("--sa-gx", "0");
    target.current?.style.setProperty("--sa-gy", "0");
    if (gazeTargets.size === 0) {
      window.removeEventListener("pointermove", onPointerMove);
      document.removeEventListener("pointerout", onPointerOut);
    }
  };
}
