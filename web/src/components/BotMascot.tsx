import type { CSSProperties } from "react";
import { HUE_COLORS, hueOf } from "../api/avatar";
import type { PresenceState } from "../api/presence";
import type { Bot } from "../api/types";

export interface BotMascotProps {
  id: string;
  name: string;
  isMaster?: boolean;
  shape?: string;
  color?: string;
  image?: string;
  state?: PresenceState | "streaming" | string;
  activeTool?: string;
  size?: number;
  gaze?: boolean;
  interactive?: boolean;
  showBadge?: boolean;
  className?: string;
}

function isActiveState(state: BotMascotProps["state"]): boolean {
  return (
    state === "speaking" ||
    state === "streaming" ||
    state === "working" ||
    state === "thinking" ||
    state === "searching" ||
    state === "sending" ||
    state === "queued"
  );
}

function isWarnState(state: BotMascotProps["state"]): boolean {
  return state === "approval" || state === "asking" || state === "waiting";
}

function isErrorState(state: BotMascotProps["state"]): boolean {
  return state === "error";
}

/**
 * Myriad 2.0 极简几何头像：
 * 用单字母徽标 + 状态指示点替代重型 SVG 吉祥物动画，保持 T3 高对比克制视觉与零动画开销。
 */
export function BotMascot({
  id,
  name,
  isMaster = false,
  color,
  image,
  state,
  size = 28,
  showBadge = true,
  className,
}: BotMascotProps) {
  const initial = (name.trim()[0] ?? "B").toUpperCase();
  const tone = color && color.startsWith("#") ? color : HUE_COLORS[hueOf(id)] ?? "var(--sa-accent)";
  const statusCls = isErrorState(state)
    ? "is-error"
    : isWarnState(state)
      ? "is-warn"
      : isActiveState(state)
        ? "is-active"
        : "";

  return (
    <span
      className={`sa-v2-avatar ${isMaster ? "is-master" : ""} ${statusCls} ${className ?? ""}`.trim()}
      style={
        {
          width: size,
          height: size,
          fontSize: Math.max(10, Math.round(size * 0.44)),
          "--sa-avatar-tone": tone,
        } as CSSProperties
      }
      aria-hidden="true"
    >
      {image ? (
        <img className="sa-v2-avatar-img" src={image} alt="" />
      ) : (
        <span className="sa-v2-avatar-char">{initial}</span>
      )}
      {showBadge && statusCls ? <span className={`sa-v2-avatar-dot ${statusCls}`} /> : null}
    </span>
  );
}

/** 协作房间（群聊）多 Bot 紧凑拼图徽标。 */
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
