import { useEffect, useId, useRef, useState, type CSSProperties } from "react";
import {
  mascotStateFromPresence,
  mascotTimingFor,
  resolveMascotColor,
  resolveMascotShape,
  type MascotState,
} from "../api/mascotShapes";
import type { PresenceState } from "../api/presence";
import type { Bot } from "../api/types";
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
  /** 是否允许点击戳一戳 360° 弹跳与悬停抚摸。 */
  interactive?: boolean;
  /** 是否在右下角显示「等你批准 / 出错了」角标。 */
  showBadge?: boolean;
  className?: string;
}

/**
 * Myriad 动态角色（v2「墨团」）：主控是鲲鹏，其余 Bot 是同一画法的 12 种造型 × 多种颜色。
 * 支持：空闲呼吸/错峰眨眼/眼神追踪、思考眯眼、搜索扫视、按造型工作编舞、派活前冲、
 * 等待审批跳动、完成 ^ ^、报错摇头 > <、停用闭眼休眠。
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
  className,
}: BotMascotProps) {
  const uid = useId().replace(/:/g, "");
  const rootRef = useRef<HTMLSpanElement>(null);
  const [poked, setPoked] = useState(false);
  const [isDark, setIsDark] = useState(() =>
    typeof document !== "undefined" && document.documentElement.dataset.theme === "dark",
  );

  // 监听主题切换（中枢黑白角色在深色模式下自动切珍珠白，浅色模式下为黑曜石）
  useEffect(() => {
    if (typeof document === "undefined" || typeof MutationObserver === "undefined") return;
    const sync = () => setIsDark(document.documentElement.dataset.theme === "dark");
    sync();
    const obs = new MutationObserver(sync);
    obs.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
    return () => obs.disconnect();
  }, []);

  const canonicalState = mascotStateFromPresence(state, activeTool);
  const shapeDef = resolveMascotShape(id, shape, isMaster, color);
  const colorDef = resolveMascotColor(id, color, isMaster, shape);
  const timing = mascotTimingFor(id);

  // 异步平滑眼球追踪（仅在 gaze=true 且未休眠时启用，避免全局无谓计算）
  useEffect(() => {
    if (!gaze || canonicalState === "sleeping") return;
    let raf = 0;
    let lastX = 0;
    let lastY = 0;
    const update = () => {
      raf = 0;
      const el = rootRef.current;
      if (!el) return;
      const rect = el.getBoundingClientRect();
      const cx = rect.left + rect.width / 2;
      const cy = rect.top + rect.height / 2;
      const dx = (lastX - cx) / Math.max(rect.width * 2.2, 160);
      const dy = (lastY - cy) / Math.max(rect.height * 2.2, 160);
      const clampedX = Math.max(-1, Math.min(1, dx));
      const clampedY = Math.max(-1, Math.min(1, dy));
      el.style.setProperty("--sa-gx", clampedX.toFixed(3));
      el.style.setProperty("--sa-gy", clampedY.toFixed(3));
    };
    const onMove = (event: PointerEvent) => {
      lastX = event.clientX;
      lastY = event.clientY;
      if (!raf) raf = window.requestAnimationFrame(update);
    };
    const onLeave = () => {
      const el = rootRef.current;
      if (!el) return;
      el.style.setProperty("--sa-gx", "0");
      el.style.setProperty("--sa-gy", "0");
    };
    window.addEventListener("pointermove", onMove, { passive: true });
    window.addEventListener("pointerleave", onLeave);
    return () => {
      if (raf) window.cancelAnimationFrame(raf);
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerleave", onLeave);
    };
  }, [gaze, canonicalState]);

  const triggerPoke = () => {
    if (!interactive || canonicalState === "sleeping") return;
    setPoked(false);
    window.requestAnimationFrame(() => setPoked(true));
    window.setTimeout(() => setPoked(false), 740);
  };

  const ink = colorDef.ink[isDark ? 1 : 0];
  const gradientStops = colorDef.gradient ? colorDef.gradient[isDark ? "dark" : "light"] : null;
  const gradId = `sa-g-${uid}`;
  const eyeMaskId = `sa-e-${uid}`;
  const rimMaskId = `sa-r-${uid}`;
  const paint = gradientStops ? `url(#${gradId})` : ink;
  const d = shapeDef.path;

  const style: CSSProperties = {
    "--sa-mascot-size": `${size}px`,
    "--sa-speed": String(timing.speed),
    "--sa-delay": `${timing.delaySec.toFixed(2)}s`,
    "--sa-gaze-ms": `${timing.gazeDelayMs}ms`,
  } as CSSProperties;

  // 只留两种需要人看一眼的角标：等你批准、出错了。其余状态靠表情和动作表达。
  const badge =
    showBadge && size >= 22
      ? canonicalState === "waiting"
        ? { cls: "sa-mascot-badge--waiting", text: "!" }
        : canonicalState === "error"
          ? { cls: "sa-mascot-badge--error", text: "" }
          : null
      : null;

  return (
    <span
      ref={rootRef}
      className={className ? `sa-mascot ${className}` : "sa-mascot"}
      style={style}
      data-state={canonicalState}
      data-motion={shapeDef.motion}
      data-shape={shapeDef.id}
      data-color={colorDef.id}
      data-master={isMaster ? "true" : undefined}
      data-interactive={interactive ? "true" : undefined}
      data-poked={poked ? "true" : undefined}
      onClick={interactive ? triggerPoke : undefined}
      aria-hidden="true"
    >
      {image ? (
        <img className="sa-mascot-photo" src={image} alt={name} draggable={false} />
      ) : (
        <svg className="sa-mascot-svg" viewBox="-6 -6 112 112" role="presentation" focusable="false">
          <defs>
            {gradientStops && (
              <linearGradient id={gradId} gradientUnits="userSpaceOnUse" x1="12" y1="10" x2="86" y2="90">
                {gradientStops.map(([at, color]) => (
                  <stop key={at} offset={at} stopColor={color} />
                ))}
              </linearGradient>
            )}
            {/* 眼睛是镂空的：表情都画在遮罩里，透出底色 */}
            <mask id={eyeMaskId} maskUnits="userSpaceOnUse" x="-60" y="-60" width="220" height="220">
              <rect x="-60" y="-60" width="220" height="220" fill="#fff" />
              <g className="sa-mascot-gaze">
                <g className="sa-mascot-eyes" fill="#000">
                  {shapeDef.eyes.map(([x, y, w, h]) => (
                    <g key={`${x}-${y}`} transform={`rotate(-8 ${x} ${y})`}>
                      <rect className="sa-mascot-eye" x={x - w / 2} y={y - h / 2} width={w} height={h} rx={w / 2} />
                    </g>
                  ))}
                </g>
                <g className="sa-mascot-eye-happy" fill="none" stroke="#000" strokeLinecap="round">
                  {shapeDef.eyes.map(([x, y, w, h]) => (
                    <path
                      key={`${x}-${y}`}
                      strokeWidth={w * 0.62}
                      d={`M ${x - w * 0.95} ${y + h * 0.12} Q ${x} ${y - h * 0.5} ${x + w * 0.95} ${y + h * 0.12}`}
                    />
                  ))}
                </g>
                <g className="sa-mascot-eye-sleep" fill="none" stroke="#000" strokeLinecap="round">
                  {shapeDef.eyes.map(([x, y, w, h]) => (
                    <path
                      key={`${x}-${y}`}
                      strokeWidth={w * 0.5}
                      d={`M ${x - w} ${y} Q ${x} ${y + h * 0.38} ${x + w} ${y}`}
                    />
                  ))}
                </g>
                <g className="sa-mascot-eye-error" fill="none" stroke="#000" strokeLinecap="round" strokeLinejoin="round">
                  {shapeDef.eyes.map(([x, y, w, h], index) => {
                    const dir = index === 0 ? 1 : -1;
                    return (
                      <path
                        key={`${x}-${y}`}
                        strokeWidth={w * 0.5}
                        d={`M ${x - dir * w * 0.7} ${y - h * 0.3} L ${x + dir * w * 0.7} ${y} L ${x - dir * w * 0.7} ${y + h * 0.3}`}
                      />
                    );
                  })}
                </g>
              </g>
            </mask>
            {/* 左上边缘高光：剪影减去右下错开一点的自己 */}
            <mask id={rimMaskId} maskUnits="userSpaceOnUse" x="-60" y="-60" width="220" height="220">
              <path d={d} fill="#fff" />
              <path d={d} fill="#000" transform="translate(2.4 2.6)" />
            </mask>
          </defs>

          <g className="sa-mascot-body" mask={`url(#${eyeMaskId})`}>
            <g transform="translate(3.6 3.4)">
              <path d={d} fill={paint} />
              <path d={d} fill="#000" fillOpacity={isDark ? 0.32 : 0.24} />
            </g>
            <path d={d} fill={paint} />
            {shapeDef.paints?.map((item) => (
              <path key={item.d} d={item.d} fill={item.fill} fillOpacity={item.opacity} />
            ))}
            <path d={d} fill="#fff" fillOpacity={isDark ? 0.22 : 0.3} mask={`url(#${rimMaskId})`} />
          </g>
        </svg>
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
