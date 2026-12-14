import { useEffect, useId, useRef, useState, type CSSProperties } from "react";
import type { ArchetypeShapeId, MascotColorDef, MascotState } from "../api/mascotShapes";

interface Props {
  shape: ArchetypeShapeId;
  color: MascotColorDef;
  size: number;
  state: MascotState;
  dark: boolean;
  follow: boolean;
  interactive: boolean;
  happy: boolean;
  /** 手动触发一次专属动作爆发（点击或工作室预览按钮）。 */
  burstTick?: number;
}

/**
 * 六宗罪 & 六美德 3D 立体角色渲染器：
 * - 多层径向高光 + 体积阴影 + 边缘轮廓光 + 随高度缩放的地面投影，呈现真实 3D 立体感；
 * - 继承 9 大状态与基本动作（呼吸、眨眼、目光跟随、摸头微笑、点击弹跳、休眠）；
 * - 每个罪/美德叠加专属特色配件与独特 CSS 关键帧动作。
 */
export function ArchetypeMascot({
  shape,
  color,
  size,
  state,
  dark,
  follow,
  interactive,
  happy,
  burstTick = 0,
}: Props) {
  const uid = useId().replace(/:/g, "");
  const hostRef = useRef<HTMLSpanElement>(null);
  const [gaze, setGaze] = useState({ x: 0, y: 0 });
  const [bursting, setBursting] = useState(false);

  const awake = state !== "sleeping";
  const baseHex = (dark && color.darkStops ? color.darkStops : color.stops)[1];
  const eyeColor = dark ? color.eyeDark : color.eyeLight;
  const isSin = shape.startsWith("sin_");

  // 鼠标目光跟随（基本动作）
  useEffect(() => {
    if (!follow || !awake) {
      setGaze({ x: 0, y: 0 });
      return;
    }
    const onMove = (e: PointerEvent) => {
      const el = hostRef.current;
      if (!el) return;
      const rect = el.getBoundingClientRect();
      const cx = rect.left + rect.width / 2;
      const cy = rect.top + rect.height / 2;
      const dx = e.clientX - cx;
      const dy = e.clientY - cy;
      const dist = Math.hypot(dx, dy) || 1;
      const max = 4.2;
      const scale = Math.min(dist / 120, 1);
      setGaze({ x: (dx / dist) * max * scale, y: (dy / dist) * max * scale });
    };
    window.addEventListener("pointermove", onMove, { passive: true });
    return () => window.removeEventListener("pointermove", onMove);
  }, [follow, awake]);

  // 外部或点击触发专属特殊动作爆发
  const triggerBurst = () => {
    if (!awake) return;
    setBursting(false);
    requestAnimationFrame(() => setBursting(true));
  };

  useEffect(() => {
    if (burstTick > 0) triggerBurst();
  }, [burstTick]);

  useEffect(() => {
    if (!bursting) return;
    const t = setTimeout(() => setBursting(false), 1100);
    return () => clearTimeout(t);
  }, [bursting]);

  const gradBody = `am-body-${uid}`;
  const gradGloss = `am-gloss-${uid}`;
  const gradGold = `am-gold-${uid}`;
  const gradShadow = `am-shadow-${uid}`;

  // 3D 主体轮廓路径（不同罪/美德拥有辨识度极高的立体造型）
  const renderBodyShape = () => {
    switch (shape) {
      case "sin_pride":
        // 挺拔微昂的王座宝石球体
        return <path d="M50 18 C72 18 82 34 80 56 C78 75 66 84 50 84 C34 84 22 75 20 56 C18 34 28 18 50 18 Z" />;
      case "sin_wrath":
        // 棱角分明的炽焰体
        return <path d="M50 20 C68 20 82 32 82 52 C82 72 68 84 50 84 C32 84 18 72 18 52 C18 32 32 20 50 20 Z" />;
      case "sin_envy":
        // 纤长狐影水滴体
        return <path d="M50 18 C66 20 79 34 78 54 C77 74 64 84 50 84 C36 84 23 74 22 54 C21 34 34 20 50 18 Z" />;
      case "sin_greed":
        // 立体多面晶钻八角体
        return <path d="M50 16 L76 30 L82 56 L68 82 L32 82 L18 56 L24 30 Z" />;
      case "sin_sloth":
        // 软萌宽扁云枕体
        return <path d="M26 78 C15 76 12 63 18 52 C16 38 28 28 42 30 C50 22 66 24 72 34 C84 36 88 52 82 64 C84 74 74 80 62 80 Z" />;
      case "sin_gluttony":
        // 圆滚饱满的弹性星渊球体
        return <path d="M50 22 C72 22 86 38 84 58 C82 77 68 86 50 86 C32 86 18 77 16 58 C14 38 28 22 50 22 Z" />;
      case "virtue_humility":
        // 温润晨露玉珠体
        return <path d="M50 14 C60 28 80 42 80 60 C80 76 66 85 50 85 C34 85 20 76 20 60 C20 42 40 28 50 14 Z" />;
      case "virtue_patience":
        // 圆润平衡禅石体
        return <path d="M50 24 C70 24 83 36 83 54 C83 72 70 83 50 83 C30 83 17 72 17 54 C17 36 30 24 50 24 Z" />;
      case "virtue_kindness":
        // 柔润暖心球体
        return <path d="M50 20 C68 20 80 34 80 54 C80 73 66 84 50 84 C34 84 20 73 20 54 C20 34 32 20 50 20 Z" />;
      case "virtue_charity":
        // 立体圆角礼盒晶块
        return <rect x="20" y="24" width="60" height="58" rx="20" />;
      case "virtue_diligence":
        // 精密切角六棱星核
        return <path d="M50 18 L78 34 L78 66 L50 82 L22 66 L22 34 Z" />;
      case "virtue_temperance":
        // 平衡双锥水晶体
        return <path d="M50 15 L80 46 L68 82 L32 82 L20 46 Z" />;
    }
  };

  // 每个罪 / 美德的 3D 专属配件与特效元素
  const renderAccessories = () => {
    switch (shape) {
      case "sin_pride":
        return (
          <g className="sa-arch-acc sa-arch-crown">
            <path
              d="M34 22 L38 8 L46 16 L50 6 L54 16 L62 8 L66 22 Z"
              fill={`url(#${gradGold})`}
              stroke="rgba(255,255,255,0.55)"
              strokeWidth="1.2"
              strokeLinejoin="round"
            />
            <circle cx="50" cy="6" r="2.2" fill="#FFF7CC" />
          </g>
        );
      case "sin_wrath":
        return (
          <g className="sa-arch-acc sa-arch-horns">
            <path d="M29 29 C21 20 20 11 26 7 C29 14 34 18 39 22 Z" fill="#FF9F43" stroke="#7F1D1D" strokeWidth="1" />
            <path d="M71 29 C79 20 80 11 74 7 C71 14 66 18 61 22 Z" fill="#FF9F43" stroke="#7F1D1D" strokeWidth="1" />
            <circle className="sa-arch-spark" cx="14" cy="30" r="2.3" fill="#FDE047" />
            <circle className="sa-arch-spark sa-arch-spark-2" cx="86" cy="26" r="2" fill="#FB923C" />
          </g>
        );
      case "sin_envy":
        return (
          <g className="sa-arch-acc sa-arch-ears">
            <path d="M27 32 L20 11 L40 22 Z" fill={baseHex} stroke="rgba(255,255,255,0.35)" strokeWidth="1" />
            <path d="M73 32 L80 11 L60 22 Z" fill={baseHex} stroke="rgba(255,255,255,0.35)" strokeWidth="1" />
            <path d="M25 26 L23 16 L34 23 Z" fill="#A7F3D0" opacity="0.7" />
            <path d="M75 26 L77 16 L66 23 Z" fill="#A7F3D0" opacity="0.7" />
          </g>
        );
      case "sin_greed":
        return (
          <g className="sa-arch-acc sa-arch-gems">
            <polygon points="14,44 19,38 24,44 19,50" fill={`url(#${gradGold})`} />
            <polygon points="78,34 83,28 88,34 83,40" fill={`url(#${gradGold})`} />
            <polygon points="78,66 82,61 86,66 82,71" fill="#FDE047" />
          </g>
        );
      case "sin_sloth":
        return (
          <g className="sa-arch-acc sa-arch-zzz">
            <text x="75" y="24" fontSize="11" fontWeight="700" fill={baseHex} opacity="0.85">z</text>
            <text x="83" y="15" fontSize="8" fontWeight="700" fill={baseHex} opacity="0.6">z</text>
          </g>
        );
      case "sin_gluttony":
        return (
          <g className="sa-arch-acc sa-arch-vortex">
            <ellipse
              cx="50"
              cy="56"
              rx="42"
              ry="13"
              fill="none"
              stroke="rgba(255,255,255,0.45)"
              strokeWidth="2"
              strokeDasharray="10 8"
            />
          </g>
        );
      case "virtue_humility":
        return (
          <g className="sa-arch-acc sa-arch-ripple">
            <ellipse cx="50" cy="88" rx="30" ry="5" fill="none" stroke={baseHex} strokeWidth="1.8" opacity="0.45" />
          </g>
        );
      case "virtue_patience":
        return (
          <g className="sa-arch-acc sa-arch-halo">
            <ellipse
              cx="50"
              cy="14"
              rx="18"
              ry="4.5"
              fill="none"
              stroke="#E2E8F0"
              strokeWidth="2.4"
              opacity="0.9"
            />
          </g>
        );
      case "virtue_kindness":
        return (
          <g className="sa-arch-acc">
            <path
              className="sa-arch-wing-l"
              d="M22 52 C8 40 6 58 18 66 C14 60 18 57 23 58 Z"
              fill="#FFF7ED"
              stroke={baseHex}
              strokeWidth="1.2"
            />
            <path
              className="sa-arch-wing-r"
              d="M78 52 C92 40 94 58 82 66 C86 60 82 57 77 58 Z"
              fill="#FFF7ED"
              stroke={baseHex}
              strokeWidth="1.2"
            />
          </g>
        );
      case "virtue_charity":
        return (
          <g className="sa-arch-acc sa-arch-starburst">
            <path
              d="M50 5 L52.5 13 L60 15.5 L52.5 18 L50 26 L47.5 18 L40 15.5 L47.5 13 Z"
              fill={`url(#${gradGold})`}
            />
            <circle cx="24" cy="18" r="2" fill="#93C5FD" />
            <circle cx="76" cy="18" r="2" fill="#93C5FD" />
          </g>
        );
      case "virtue_diligence":
        return (
          <g className="sa-arch-acc sa-arch-gear">
            <circle
              cx="50"
              cy="50"
              r="38"
              fill="none"
              stroke={baseHex}
              strokeWidth="2.4"
              strokeDasharray="6 6"
              opacity="0.55"
            />
          </g>
        );
      case "virtue_temperance":
        return (
          <g className="sa-arch-acc sa-arch-scales">
            <line x1="16" y1="22" x2="84" y2="22" stroke="rgba(255,255,255,0.75)" strokeWidth="2" strokeLinecap="round" />
            <circle cx="16" cy="22" r="3.2" fill="#BAE6FD" />
            <circle cx="84" cy="22" r="3.2" fill="#BAE6FD" />
          </g>
        );
    }
  };

  // 表情眼睛（随 9 大状态 + 鼠标跟随 + 罪/美德神态微调）
  const renderFace = () => {
    const gx = gaze.x;
    const gy = gaze.y;

    if (state === "sleeping") {
      return (
        <g stroke={eyeColor} strokeWidth="3.2" strokeLinecap="round" fill="none">
          <path d="M35 52 Q40 56 45 52" />
          <path d="M55 52 Q60 56 65 52" />
        </g>
      );
    }

    if (happy || state === "done") {
      return (
        <g stroke={eyeColor} strokeWidth="3.4" strokeLinecap="round" fill="none">
          <path d="M34 53 Q40 46 46 53" />
          <path d="M54 53 Q60 46 66 53" />
        </g>
      );
    }

    if (state === "error") {
      return (
        <g stroke={eyeColor} strokeWidth="3.2" strokeLinecap="round" fill="none">
          <path d="M35 47 L44 55 M44 47 L35 55" />
          <path d="M56 47 L65 55 M65 47 L56 55" />
        </g>
      );
    }

    // 暴怒 / 嫉妒 / 懒惰自带性格眉眼，其余为灵动 3D 光泽眼
    return (
      <g transform={`translate(${gx.toFixed(2)}, ${gy.toFixed(2)})`} className="sa-arch-eyes">
        {shape === "sin_sloth" ? (
          <>
            <path d="M35 52 L45 52" stroke={eyeColor} strokeWidth="3.2" strokeLinecap="round" />
            <path d="M55 52 L65 52" stroke={eyeColor} strokeWidth="3.2" strokeLinecap="round" />
            <circle cx="40" cy="54" r="2.2" fill={eyeColor} />
            <circle cx="60" cy="54" r="2.2" fill={eyeColor} />
          </>
        ) : (
          <>
            <ellipse cx="40" cy="51" rx={state === "waiting" ? 4.8 : 4.2} ry={state === "waiting" ? 5.6 : 5.2} fill={eyeColor} />
            <ellipse cx="60" cy="51" rx={state === "waiting" ? 4.8 : 4.2} ry={state === "waiting" ? 5.6 : 5.2} fill={eyeColor} />
            {/* 眼睛 3D 高光点 */}
            <circle cx="38.5" cy="48.8" r="1.5" fill="white" opacity="0.85" />
            <circle cx="58.5" cy="48.8" r="1.5" fill="white" opacity="0.85" />
            {shape === "sin_wrath" && (
              <g stroke={eyeColor} strokeWidth="2.8" strokeLinecap="round">
                <line x1="34" y1="42" x2="45" y2="46" />
                <line x1="66" y1="42" x2="55" y2="46" />
              </g>
            )}
            {shape === "sin_envy" && (
              <g stroke={eyeColor} strokeWidth="2.2" strokeLinecap="round" opacity="0.85">
                <line x1="34" y1="44" x2="45" y2="45" />
                <line x1="55" y1="45" x2="66" y2="43" />
              </g>
            )}
          </>
        )}
      </g>
    );
  };

  return (
    <span
      ref={hostRef}
      className="sa-arch-mascot"
      data-archetype={shape}
      data-group={isSin ? "sin" : "virtue"}
      data-state={state}
      data-burst={bursting ? "true" : undefined}
      style={{ width: size, height: size } as CSSProperties}
      onClick={interactive ? triggerBurst : undefined}
    >
      <svg viewBox="0 0 100 100" width={size} height={size} aria-hidden="true" className="overflow-visible">
        <defs>
          {/* 3D 球面体积渐变：左上高光 -> 主体色 -> 右下深邃阴影 */}
          <radialGradient id={gradBody} cx="34%" cy="28%" r="72%" fx="30%" fy="24%">
            <stop offset="0%" stopColor="white" stopOpacity="0.65" />
            <stop offset="28%" stopColor={baseHex} stopOpacity="1" />
            <stop offset="76%" stopColor={baseHex} stopOpacity="1" />
            <stop offset="100%" stopColor="#090B10" stopOpacity="0.52" />
          </radialGradient>
          {/* 顶部玻璃光泽弧 */}
          <linearGradient id={gradGloss} x1="0%" y1="0%" x2="0%" y2="100%">
            <stop offset="0%" stopColor="white" stopOpacity="0.58" />
            <stop offset="100%" stopColor="white" stopOpacity="0" />
          </linearGradient>
          {/* 金属高光渐变（皇冠/晶钻/星芒） */}
          <linearGradient id={gradGold} x1="0%" y1="0%" x2="100%" y2="100%">
            <stop offset="0%" stopColor="#FEF08A" />
            <stop offset="50%" stopColor="#F59E0B" />
            <stop offset="100%" stopColor="#B45309" />
          </linearGradient>
          {/* 地面柔和投影 */}
          <radialGradient id={gradShadow} cx="50%" cy="50%" r="50%">
            <stop offset="0%" stopColor="#000000" stopOpacity={dark ? "0.45" : "0.22"} />
            <stop offset="100%" stopColor="#000000" stopOpacity="0" />
          </radialGradient>
        </defs>

        {/* 立体地面投影（随悬浮高度反向缩放） */}
        <ellipse className="sa-arch-ground" cx="50" cy="91" rx="26" ry="5.5" fill={`url(#${gradShadow})`} />

        {/* 整体动作容器（叠加 9 大基础状态 + 12 种专属动作） */}
        <g className="sa-arch-rig">
          {/* 后层配件 */}
          {(shape === "virtue_diligence" || shape === "virtue_kindness") && renderAccessories()}

          {/* 3D 体积主体：底层实色 + 顶层体积光影 + 柔和轮廓光 */}
          <g className="sa-arch-body">
            <g fill={baseHex}>{renderBodyShape()}</g>
            <g fill={`url(#${gradBody})`} stroke="rgba(255,255,255,0.28)" strokeWidth="1.4">
              {renderBodyShape()}
            </g>
            {/* 左上 3D 高光弧 */}
            <ellipse
              cx="39"
              cy="33"
              rx="13"
              ry="7.5"
              transform="rotate(-24 39 33)"
              fill={`url(#${gradGloss})`}
            />
            {renderFace()}
          </g>

          {/* 前层配件 */}
          {shape !== "virtue_diligence" && shape !== "virtue_kindness" && renderAccessories()}
        </g>
      </svg>
    </span>
  );
}
