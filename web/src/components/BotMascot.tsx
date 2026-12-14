import { useEffect, useRef, useState, type CSSProperties } from "react";
import {
  isArchetypeShape,
  mascotStateFromPresence,
  mascotTimingFor,
  resolveMascotColor,
  resolveMascotShape,
  type MascotState,
} from "../api/mascotShapes";
import type { PresenceState } from "../api/presence";
import type { Bot } from "../api/types";
import { DsMark } from "./DsMark";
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
  /** 摸头会笑、点一下会跳，默认开启；睡着时不响应。 */
  interactive?: boolean;
  /** 是否在右下角显示状态角标或右上角显示主 Bot 金星。 */
  showBadge?: boolean;
  /** 手动触发一次六宗罪/六美德专属特殊动作。 */
  burstTick?: number;
  className?: string;
}

/**
 * Bot 形象：三分之四侧面的立体小模型（主 Bot 是立体太极），带各状态的动作。
 * 转头看鼠标，摸头时侧着笑，点一下跳一下并微笑；睡着时不理人。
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
  burstTick = 0,
  className,
}: BotMascotProps) {
  const rootRef = useRef<HTMLSpanElement>(null);
  const [hovered, setHovered] = useState(false);
  const [bursting, setBursting] = useState(false);
  const detectDark = () => {
    if (typeof document === "undefined") return false;
    const t = document.documentElement.dataset.theme;
    if (t === "paper" || t === "light") return false;
    if (t === "obsidian" || t === "slate" || t === "dark") return true;
    return typeof window !== "undefined" && window.matchMedia?.("(prefers-color-scheme: dark)").matches;
  };
  const [isDark, setIsDark] = useState(detectDark);

  // 监听主题切换：深色主题下黑色换成白色，太极的白半边换成深色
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
  const useArchetype = isArchetypeShape(shapeDef.id);
  const colorDef = resolveMascotColor(id, color, isMaster && !useArchetype);
  const timing = mascotTimingFor(id);

  const awake = canonicalState !== "sleeping";
  const tracking = (gaze ?? size >= 22) && awake && !image;
  const happy = interactive && hovered && awake;
  const playful = interactive && awake;

  const triggerSpecial = () => {
    if (!awake || !useArchetype) return;
    setBursting(false);
    requestAnimationFrame(() => setBursting(true));
  };

  useEffect(() => {
    if (burstTick > 0) triggerSpecial();
  }, [burstTick]);

  useEffect(() => {
    if (!bursting) return;
    const t = setTimeout(() => setBursting(false), 1000);
    return () => clearTimeout(t);
  }, [bursting]);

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
      data-shape={isMaster && !image && !useArchetype ? "taiji" : shapeDef.id}
      data-archetype={useArchetype ? shapeDef.id : undefined}
      data-burst={bursting ? "true" : undefined}
      data-color={colorDef.id}
      data-happy={happy ? "true" : undefined}
      onPointerEnter={playful ? () => setHovered(true) : undefined}
      onPointerLeave={playful ? () => setHovered(false) : undefined}
      onClick={playful ? (image ? () => hop(rootRef.current) : useArchetype ? triggerSpecial : undefined) : undefined}
      aria-hidden="true"
    >
      {image ? (
        <img className="sa-mascot-photo" src={image} alt={name} draggable={false} />
      ) : (
        <DsMark
          seed={id}
          shape={isMaster && !useArchetype ? "taiji" : shapeDef.id}
          color={colorDef}
          size={size}
          state={canonicalState}
          dark={isDark}
          follow={tracking}
          interactive={playful}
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

/** 主 Bot 标识星标（固定 14px，防止无样式表时撑满容器）。 */
export function MasterStar({ className, size = 14 }: { className?: string; size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      className={className ? `sa-master-star inline-block shrink-0 text-amber-500 ${className}` : "sa-master-star inline-block shrink-0 text-amber-500"}
      viewBox="0 0 24 24"
      fill="currentColor"
      role="img"
      aria-label="主 Bot"
    >
      <path d="M12 2.6l2.9 5.9 6.5.9-4.7 4.6 1.1 6.5L12 17.4l-5.8 3.1 1.1-6.5L2.6 9.4l6.5-.9L12 2.6z" />
    </svg>
  );
}

/** 图片头像被点一下：跳起、压扁再弹回，不转圈。 */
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
