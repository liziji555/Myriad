import { useEffect, useMemo, useState } from "react";
import {
  buildOrgChart,
  edgeLabelAt,
  edgePath,
  formatElapsed,
  HANDOFF_STATE_LABEL,
  handoffTrees,
  pillWidth,
  type HandoffTreeNode,
  type OrgEdge,
  type OrgFilter,
  type OrgNode,
} from "../api/orgChart";
import { isHandoffOpen, type GlobalBotSignal } from "../api/presence";
import type { Bot, BotHandoff, BotId, Harness, HandoffId, Room, RoomId } from "../api/types";
import { BotMascot } from "./BotMascot";
import "../styles/org.css";

const HARNESS_BADGE: Partial<Record<Harness, string>> = {
  claude_code: "Claude",
  codex: "Codex",
  open_code: "OpenCode",
  gemini: "Gemini",
  kimi: "Kimi",
  acp: "ACP",
  command: "CLI",
};

interface Props {
  bots: readonly Bot[];
  handoffs: readonly BotHandoff[];
  rooms: readonly Room[];
  signals: Readonly<Record<BotId, GlobalBotSignal>>;
  onOpenBotChat(bot: Bot): void;
  onOpenBotProfile(bot: Bot): void;
  onOpenRoom(roomId: RoomId): void;
  onCancel(id: HandoffId): Promise<void>;
}

/** 有进行中的委派时每秒刷新一次耗时；标签页藏起来时不刷。 */
function useNow(active: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!active) return;
    let timer: ReturnType<typeof setInterval> | undefined;
    const start = () => {
      clearInterval(timer);
      if (document.visibilityState === "hidden") return;
      setNow(Date.now());
      timer = setInterval(() => setNow(Date.now()), 1000);
    };
    start();
    document.addEventListener("visibilitychange", start);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", start);
    };
  }, [active]);
  return now;
}

/**
 * 交互式协作架构图：主控在顶上，子 Bot 按职责分组；委派是带方向的贝塞尔连线，
 * 进行中的流光虚线、等子任务的带回传徽标、结束的淡色。下面是可展开的协作树时间线。
 */
export function OrgChartPanel({
  bots,
  handoffs,
  rooms,
  signals,
  onOpenBotChat,
  onOpenBotProfile,
  onOpenRoom,
  onCancel,
}: Props) {
  const [filter, setFilter] = useState<OrgFilter>("active");
  const [picked, setPicked] = useState<BotId | null>(null);
  const [edgeId, setEdgeId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const chart = useMemo(() => buildOrgChart(bots, handoffs, filter), [bots, handoffs, filter]);
  const openCount = useMemo(() => handoffs.filter(isHandoffOpen).length, [handoffs]);
  const now = useNow(openCount > 0);
  const byNode = useMemo(() => new Map(chart.nodes.map((n) => [n.botId, n] as const)), [chart.nodes]);
  const botById = useMemo(() => new Map(bots.map((b) => [b.id, b] as const)), [bots]);
  const roomName = useMemo(() => new Map(rooms.map((r) => [r.id, r.name] as const)), [rooms]);
  const edge = chart.edges.find((e) => e.id === edgeId) ?? null;
  const trees = useMemo(
    () => handoffTrees(handoffs, filter, edge ? new Set(edge.handoffIds) : undefined),
    [handoffs, filter, edge],
  );
  const nameOf = (id: BotId) => botById.get(id)?.name ?? "已删除的 Bot";
  const pickedBot = picked ? botById.get(picked) : undefined;
  const pickedNode = picked ? byNode.get(picked) : undefined;

  useEffect(() => {
    if (edgeId && !edge) setEdgeId(null);
  }, [edge, edgeId]);

  useEffect(() => {
    if (!picked) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setPicked(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [picked]);

  const cancel = async (id: HandoffId) => {
    setError(null);
    try {
      await onCancel(id);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const pct = (value: number, total: number) => `${(value / total) * 100}%`;

  return (
    <div className="sa-org">
      <div className="sa-org-toolbar">
        <span className="sa-org-summary">
          {openCount > 0 ? `${openCount} 件委派进行中` : "现在没有进行中的委派"}
        </span>
        <div className="sa-panel-subswitch" role="tablist" aria-label="协作连线筛选">
          <button type="button" role="tab" aria-selected={filter === "active"} onClick={() => setFilter("active")}>
            仅看进行中
          </button>
          <button type="button" role="tab" aria-selected={filter === "all"} onClick={() => setFilter("all")}>
            全部历史
          </button>
        </div>
      </div>

      <div
        className="sa-org-stage"
        style={{ aspectRatio: `${chart.width} / ${chart.height}` }}
        onClick={(event) => {
          if (event.target === event.currentTarget) setPicked(null);
        }}
      >
        <svg
          className="sa-org-edges"
          viewBox={`0 0 ${chart.width} ${chart.height}`}
          aria-label="委派连线"
          role="group"
        >
          <defs>
            <marker id="sa-org-arrow" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse">
              <path d="M 0 0 L 10 5 L 0 10 z" className="sa-org-arrowhead" />
            </marker>
          </defs>
          {chart.edges.map((line) => {
            const from = byNode.get(line.from);
            const to = byNode.get(line.to);
            if (!from || !to) return null;
            const label = edgeLabelAt(from, to);
            const tone = edgeTone(line);
            const text =
              line.open > 0
                ? `${line.waiting > 0 ? "等回传" : "进行中"} · ${formatElapsed(now - (line.openSince ?? now))}`
                : `${HANDOFF_STATE_LABEL[line.lastState]}${line.total > 1 ? ` ×${line.total}` : ""}`;
            return (
              <g
                key={line.id}
                className="sa-org-edge"
                data-tone={tone}
                data-selected={line.id === edgeId ? "true" : undefined}
                role="button"
                tabIndex={0}
                aria-label={`${nameOf(line.from)} 委派给 ${nameOf(line.to)}：${text}`}
                onClick={() => setEdgeId((current) => (current === line.id ? null : line.id))}
                onKeyDown={(event) => {
                  if (event.key === "Enter" || event.key === " ") {
                    event.preventDefault();
                    setEdgeId((current) => (current === line.id ? null : line.id));
                  }
                }}
              >
                <path className="sa-org-edge-hit" d={edgePath(from, to)} />
                <path className="sa-org-edge-line" d={edgePath(from, to)} markerEnd="url(#sa-org-arrow)" />
                {line.open > 0 && <path className="sa-org-edge-flow" d={edgePath(from, to)} />}
                <g transform={`translate(${label.x} ${label.y})`}>
                  <rect className="sa-org-edge-pill" x={-pillWidth(text) / 2} y={-9} width={pillWidth(text)} height={18} rx={9} />
                  <text className="sa-org-edge-text" textAnchor="middle" dominantBaseline="central">
                    {text}
                  </text>
                </g>
              </g>
            );
          })}
        </svg>

        {chart.nodes.map((node) => {
          const bot = botById.get(node.botId);
          if (!bot) return null;
          return (
            <OrgNodeView
              key={node.botId}
              node={node}
              bot={bot}
              signal={signals[node.botId]}
              left={pct(node.x, chart.width)}
              top={pct(node.y, chart.height)}
              picked={picked === node.botId}
              onPick={() => setPicked((current) => (current === node.botId ? null : node.botId))}
            />
          );
        })}

        {pickedBot && pickedNode && (
          <div
            className="sa-org-pop"
            role="dialog"
            aria-label={`${pickedBot.name} 的快捷操作`}
            data-align={
              pickedNode.x < chart.width / 3 ? "start" : pickedNode.x > (chart.width * 2) / 3 ? "end" : "center"
            }
            style={{ left: pct(pickedNode.x, chart.width), top: pct(pickedNode.y, chart.height) }}
          >
            <strong>{pickedBot.name}</strong>
            <small>{signals[pickedBot.id]?.text ?? (pickedBot.enabled ? "空闲" : "已停用")}</small>
            <div className="sa-org-pop-actions">
              <button
                type="button"
                className="sa-button"
                onClick={() => {
                  setPicked(null);
                  onOpenBotChat(pickedBot);
                }}
              >
                进入 1v1 对话
              </button>
              <button
                type="button"
                className="sa-button"
                data-variant="ghost"
                onClick={() => {
                  setPicked(null);
                  onOpenBotProfile(pickedBot);
                }}
              >
                编辑档案与形象
              </button>
            </div>
          </div>
        )}
      </div>

      <section className="sa-org-timeline" aria-label="协作树时间线">
        <header className="sa-org-timeline-head">
          <h3>协作树时间线</h3>
          {edge && (
            <button type="button" className="sa-chip" onClick={() => setEdgeId(null)}>
              只看 {nameOf(edge.from)} → {nameOf(edge.to)} · 清除
            </button>
          )}
        </header>
        {error && <p className="sa-msg-error">{error}</p>}
        {trees.length === 0 ? (
          <p className="sa-org-empty">
            {filter === "active"
              ? "没有进行中的委派。中枢主控用 send_to_bot 派活后，这里会实时长出协作树。"
              : "还没有任何委派记录。"}
          </p>
        ) : (
          <ol className="sa-org-trees">
            {trees.map((tree) => (
              <TreeItem
                key={tree.handoff.id}
                tree={tree}
                now={now}
                nameOf={nameOf}
                botOf={(id) => botById.get(id)}
                roomName={(id) => roomName.get(id) ?? "已删除的房间"}
                onOpenRoom={onOpenRoom}
                onCancel={cancel}
              />
            ))}
          </ol>
        )}
      </section>
    </div>
  );
}

function edgeTone(line: OrgEdge): "live" | "waiting" | "failed" | "done" {
  if (line.open > 0) return line.waiting > 0 && line.waiting === line.open ? "waiting" : "live";
  return line.lastState === "failed" || line.lastState === "cancelled" ? "failed" : "done";
}

function OrgNodeView({
  node,
  bot,
  signal,
  left,
  top,
  picked,
  onPick,
}: {
  node: OrgNode;
  bot: Bot;
  signal: GlobalBotSignal | undefined;
  left: string;
  top: string;
  picked: boolean;
  onPick(): void;
}) {
  const state = signal?.mascotState ?? (bot.enabled ? "idle" : "sleeping");
  const busy = node.assigned + node.delegated;
  const harness = HARNESS_BADGE[bot.harness];
  return (
    <button
      type="button"
      className="sa-org-node"
      data-master={node.isMaster ? "true" : undefined}
      data-state={state}
      data-picked={picked ? "true" : undefined}
      style={{ left, top }}
      title={`${bot.name}：${signal?.text ?? (bot.enabled ? "空闲" : "已停用")}`}
      onClick={onPick}
    >
      <BotMascot
        id={bot.id}
        name={bot.name}
        isMaster={bot.is_master}
        shape={bot.avatar_shape}
        color={bot.avatar_color}
        image={bot.avatar_image}
        state={state}
        activeTool={signal?.activeTool}
        size={node.isMaster ? 62 : 46}
        gaze={node.isMaster}
        showBadge
      />
      <span className="sa-org-node-name">{bot.name}</span>
      <span className="sa-org-node-meta">
        {bot.role && <em>{bot.role}</em>}
        {harness && <em data-kind="harness">{harness}</em>}
        {busy > 0 && <em data-kind="busy">在办 {busy}</em>}
      </span>
    </button>
  );
}

function TreeItem({
  tree,
  now,
  nameOf,
  botOf,
  roomName,
  onOpenRoom,
  onCancel,
}: {
  tree: HandoffTreeNode;
  now: number;
  nameOf(id: BotId): string;
  botOf(id: BotId): Bot | undefined;
  roomName(id: RoomId): string;
  onOpenRoom(id: RoomId): void;
  onCancel(id: HandoffId): Promise<void>;
}) {
  const { handoff, children } = tree;
  const open = isHandoffOpen(handoff);
  const elapsed = (handoff.completed_at ?? now) - handoff.created_at;
  const to = botOf(handoff.to_bot_id);
  return (
    <li className="sa-org-tree-item" data-state={handoff.state}>
      <div className="sa-org-tree-row">
        {to && (
          <BotMascot
            id={to.id}
            name={to.name}
            isMaster={to.is_master}
            shape={to.avatar_shape}
            color={to.avatar_color}
            image={to.avatar_image}
            state={open ? (handoff.state === "waiting" ? "sending" : "working") : "idle"}
            size={22}
            showBadge={false}
          />
        )}
        <span className="sa-org-tree-who">
          {nameOf(handoff.from_bot_id)} → <strong>{nameOf(handoff.to_bot_id)}</strong>
        </span>
        <span className="sa-org-state" data-state={handoff.state}>
          {HANDOFF_STATE_LABEL[handoff.state]}
        </span>
        <span className="sa-org-tree-time">{formatElapsed(elapsed)}</span>
        {handoff.mode === "fire_and_forget" && <span className="sa-org-tree-tag">不等结果</span>}
      </div>
      <details className="sa-org-tree-detail">
        <summary>{handoff.prompt.replace(/\s+/g, " ").slice(0, 60) || "（空）"}</summary>
        <p className="sa-org-tree-prompt">{handoff.prompt}</p>
        {handoff.result_summary && (
          <p className="sa-org-tree-result">
            <b>结果</b> {handoff.result_summary}
          </p>
        )}
        {handoff.error && (
          <p className="sa-org-tree-error">
            <b>原因</b> {handoff.error}
          </p>
        )}
      </details>
      <div className="sa-org-tree-actions">
        <button type="button" className="sa-chip" onClick={() => onOpenRoom(handoff.target_room_id)}>
          去「{roomName(handoff.target_room_id)}」
        </button>
        {open && (
          <button
            type="button"
            className="sa-chip"
            data-tone="danger"
            title="取消这件委派和它下面还没结束的子委派，正在做的 Bot 会停下"
            onClick={() => void onCancel(handoff.id)}
          >
            取消分支
          </button>
        )}
      </div>
      {children.length > 0 && (
        <ol className="sa-org-trees sa-org-subtree">
          {children.map((child) => (
            <TreeItem
              key={child.handoff.id}
              tree={child}
              now={now}
              nameOf={nameOf}
              botOf={botOf}
              roomName={roomName}
              onOpenRoom={onOpenRoom}
              onCancel={onCancel}
            />
          ))}
        </ol>
      )}
    </li>
  );
}
