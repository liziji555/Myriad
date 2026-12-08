import { useId } from "react";
import type { MascotState } from "../api/mascotShapes";

const INK = "#14171f";
const PAPER = "#ffffff";

/** 两只斜向右上的胶囊眼（120×120 坐标系，圆心 60,60，半径 48）。 */
const EYE_LEFT =
  "M60.1 32.8L61.4 32.8L62.8 33.1L64 33.6L65.2 34.4L66.1 35.4L66.9 36.5L67.7 37.6L68.5 38.8L69.3 39.9L70.1 41L70.9 42.2L71.7 43.3L72.4 44.5L73.1 45.6L73.9 46.8L74.5 48L74.9 49.3L75 50.7L74.7 52.1L74.2 53.3L73.3 54.4L72.3 55.3L71 55.9L69.7 56.1L68.3 56.1L67 55.8L65.7 55.1L64.7 54.3L63.8 53.2L63.1 52L62.3 50.9L61.5 49.7L60.8 48.6L60 47.5L59.2 46.3L58.5 45.2L57.7 44L56.9 42.9L56 41.8L55.3 40.7L54.8 39.4L54.6 38L54.9 36.7L55.4 35.5L56.3 34.4L57.4 33.6L58.7 33Z";
const EYE_RIGHT =
  "M80.4 23.1L81.6 23.2L82.8 23.6L83.9 24.1L85 24.8L86 25.5L86.9 26.4L87.7 27.4L88.5 28.3L89.3 29.3L90.1 30.3L90.8 31.3L91.5 32.3L92.2 33.4L92.8 34.4L93.5 35.5L94.1 36.6L94.7 37.7L95.2 38.8L95.7 40L95.9 41.2L95.9 42.5L95.5 43.7L94.8 44.6L93.6 45.1L92.4 45L91.2 44.6L90.2 43.9L89.2 43L88.4 42.1L87.7 41L87.1 39.9L86.5 38.8L85.9 37.8L85.3 36.7L84.6 35.6L83.9 34.6L83.2 33.5L82.5 32.5L81.7 31.5L80.9 30.6L80.1 29.6L79.3 28.6L78.6 27.6L78 26.5L77.8 25.3L78.2 24.1L79.1 23.3Z";
/** 正面标准太极的阴半。 */
const FRONT_YIN = "M108 60A48 48 0 0 1 12 60A24 24 0 0 0 60 60A24 24 0 0 1 108 60Z";

const FRONT_EYES: Partial<Record<MascotState, readonly [string, string]>> = {
  done: ["M27 65Q36 49 45 65", "M75 65Q84 49 93 65"],
  error: ["M29 52L42 60L29 68", "M91 52L78 60L91 68"],
  sleeping: ["M27 62H45", "M75 62H93"],
};

/**
 * 主 Bot 的太极形象：平时是转向右上的太极球（阴鱼包住右眼），
 * 完成、出错、休眠时转回正面的标准太极并换表情。
 */
export function TaijiMascot({
  state,
  yin = INK,
  dark,
  small,
}: {
  state: MascotState;
  /** 阴半的颜色，默认墨色。 */
  yin?: string;
  dark: boolean;
  small: boolean;
}) {
  const clipId = `sa-tj-${useId().replace(/:/g, "")}`;
  const rimWidth = small ? 5 : 3;
  const rim = (
    <circle
      cx="60"
      cy="60"
      r={48 + rimWidth / 2 - 0.3}
      fill="none"
      stroke={dark ? "#e9e7e2" : yin}
      strokeWidth={rimWidth}
    />
  );
  const front = FRONT_EYES[state];
  return (
    <svg className="sa-mascot-svg sa-taiji" viewBox="-6 -6 132 132" role="presentation" focusable="false">
      <g className="sa-mascot-body sa-taiji-whole">
        {front ? (
          <>
            <circle cx="60" cy="60" r="48" fill={PAPER} />
            <path d={FRONT_YIN} fill={yin} />
            {rim}
            <g fill="none" strokeWidth="6.5" strokeLinecap="round" strokeLinejoin="round">
              <path d={front[0]} stroke={yin} />
              <path d={front[1]} stroke={PAPER} />
            </g>
          </>
        ) : (
          <>
            <g className="sa-taiji-roll">
              <clipPath id={clipId}>
                <circle cx="60" cy="60" r="48" />
              </clipPath>
              <g clipPath={`url(#${clipId})`}>
                <circle cx="60" cy="60" r="48" fill={PAPER} />
                <path d="M36 18.43L84 101.57L135.96 71.57L87.96 -11.57Z" fill={yin} />
                <circle cx="50.5" cy="43.55" r="29" fill={PAPER} />
                <circle cx="74.5" cy="85.11" r="19" fill={yin} />
              </g>
              <g className="sa-taiji-gaze">
                <path d={EYE_LEFT} fill={yin} />
                <path d={EYE_RIGHT} fill={PAPER} />
              </g>
            </g>
            {rim}
          </>
        )}
      </g>
    </svg>
  );
}
