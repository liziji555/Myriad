import { useEffect, useMemo, useRef, type CSSProperties } from "react";
import { hashSeed, type MascotColorDef, type MascotState } from "../api/mascotShapes";
import { LiveMark } from "../vendor/ds-bot-avatar/avatar/live.js";
import { characterMarkup, MASK_ID, shapeOf } from "../vendor/ds-bot-avatar/characters.js";

const DS_STATES: Partial<Record<MascotState, string>> = { waiting: "alert", error: "failed" };

let serial = 0;

type LiveHost = HTMLSpanElement & { __btLive?: LiveMark };

/** DS Bot 的立体角色：静止时是 SVG，动起来换成三分之四侧面的 3D 画布；悬停被摸头、点击被戳。 */
export function DsMark({
  seed,
  shape,
  color,
  size,
  state,
  dark,
  follow,
  interactive,
}: {
  seed: string;
  shape: string;
  color: MascotColorDef;
  size: number;
  state: MascotState;
  dark: boolean;
  follow: boolean;
  interactive: boolean;
}) {
  const ref = useRef<LiveHost>(null);
  const playful = interactive && state !== "sleeping";
  const maskId = useMemo(() => `sa-ds-${++serial}`, []);
  const dsState = DS_STATES[state] ?? state;
  const ink = (dark && color.darkStops ? color.darkStops : color.stops)[1];
  const markup = useMemo(
    () => characterMarkup(shape, color.id).replaceAll(MASK_ID, maskId),
    [shape, color.id, maskId],
  );

  useEffect(() => {
    const node = ref.current;
    if (!node) return;
    const mark = new LiveMark(node, {
      look: { shape, color: color.id },
      def: shapeOf(shape),
      size,
      seed: hashSeed(seed),
      live: true,
      state: dsState,
      follow,
    });
    return () => mark.destroy();
    // 换造型时重建，其余变化走下面的 update
  }, [shape]);

  useEffect(() => {
    ref.current?.__btLive?.update({ look: { shape, color: color.id }, size, state: dsState, follow });
  }, [shape, color.id, size, dsState, follow]);

  useEffect(() => {
    const mark = ref.current?.__btLive;
    if (!mark) return;
    mark.inkEpoch = -1;
    mark.act(() => {});
  }, [ink]);

  const pet = (on: boolean, clientX = 0) => {
    const node = ref.current;
    if (!node?.__btLive) return;
    const box = node.getBoundingClientRect();
    node.__btLive.act((engine) => engine.pet(on, clientX < box.left + box.width / 2 ? -1 : 1));
  };

  return (
    <span
      ref={ref}
      className="sa-dsmark"
      data-poke={playful ? "" : undefined}
      style={{ [`--bt-ink-${color.id}`]: ink } as CSSProperties}
      onPointerEnter={playful ? (e) => pet(true, e.clientX) : undefined}
      onPointerLeave={playful ? () => pet(false) : undefined}
      onClick={playful ? () => ref.current?.__btLive?.act((engine) => engine.poke()) : undefined}
    >
      <svg viewBox="0 0 100 100" aria-hidden="true" dangerouslySetInnerHTML={{ __html: markup }} />
    </span>
  );
}
