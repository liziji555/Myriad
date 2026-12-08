import { useState } from "react";
import { ApiRequestError } from "../api/client";
import { approvalChoices } from "../api/approvals";
import {
  HANDOFF_LABEL,
  isOpen,
  orgTrees,
  treeSummary,
  type OrgNode,
  type OrgTree,
  type PendingApproval,
} from "../api/orgchart";
import type { ApprovalDecision, ApprovalId, Bot, BotId, Handoff, HandoffId, Room, RoomId } from "../api/types";
import { BotAvatar } from "./BotAvatar";
import { ApprovalCard } from "./Timeline";

interface Props {
  room: Room;
  rooms: readonly Room[];
  bots: readonly Bot[];
  handoffs: readonly Handoff[];
  onOpenRoom(roomId: RoomId): void;
  onCancel(id: HandoffId): Promise<unknown>;
  /** 派出去的活里在等人批准的那些。 */
  approvals: readonly PendingApproval[];
  onDecide(id: ApprovalId, decision: ApprovalDecision): Promise<void>;
}

const AVATAR_STATE = {
  pending: "thinking",
  running: "working",
  waiting: "waiting",
  done: "done",
  failed: "error",
  cancelled: "off",
} as const;

function clock(at: number): string {
  return new Date(at).toLocaleTimeString("zh-CN", { hour: "2-digit", minute: "2-digit" });
}

/** 右栏的「协作架构图」：谁把活派给了谁、每件活到哪一步了。一次派活一棵树，下级缩进挂在上级下面。 */
export function OrgChartPanel({ room, rooms, bots, handoffs, onOpenRoom, onCancel, approvals, onDecide }: Props) {
  const [scope, setScope] = useState<"room" | "all">("room");
  const [activeOnly, setActiveOnly] = useState(false);
  const [open, setOpen] = useState<HandoffId | null>(null);
  const trees = orgTrees(handoffs, {
    ...(scope === "room" ? { roomId: room.id } : {}),
    activeOnly,
  });
  const name = (id: BotId) => bots.find((bot) => bot.id === id)?.name ?? "已删掉的 Bot";
  const roomName = (id: RoomId) => rooms.find((r) => r.id === id)?.name ?? "已删掉的房间";

  return (
    <div className="sa-org">
      <div className="sa-org-bar">
        <div className="sa-panel-subswitch" role="tablist" aria-label="看哪些派活">
          <button type="button" role="tab" aria-selected={scope === "room"} onClick={() => setScope("room")}>
            这个房间
          </button>
          <button type="button" role="tab" aria-selected={scope === "all"} onClick={() => setScope("all")}>
            全部
          </button>
        </div>
        <label className="sa-org-check">
          <input type="checkbox" checked={activeOnly} onChange={(event) => setActiveOnly(event.target.checked)} />
          只看进行中
        </label>
      </div>
      {trees.length === 0 ? (
        <p className="sa-panel-empty">
          {activeOnly
            ? "现在没有正在进行的派活。"
            : scope === "room"
              ? "这个房间还没有跨房间派活。让主 Bot 把事交给别的 Bot，这里会画出谁在做什么。"
              : "还没有跨房间派活。"}
        </p>
      ) : (
        <ul className="sa-org-trees" aria-label="派活的树">
          {trees.map((tree) => (
            <TreeItem
              key={tree.rootId}
              tree={tree}
              open={open}
              onToggle={(id) => setOpen((current) => (current === id ? null : id))}
              name={name}
              roomName={roomName}
              currentRoom={room.id}
              onOpenRoom={onOpenRoom}
              onCancel={onCancel}
              approvals={approvals}
              onDecide={onDecide}
            />
          ))}
        </ul>
      )}
    </div>
  );
}

interface NodeProps {
  open: HandoffId | null;
  onToggle(id: HandoffId): void;
  name(id: BotId): string;
  roomName(id: RoomId): string;
  currentRoom: RoomId;
  onOpenRoom(roomId: RoomId): void;
  onCancel(id: HandoffId): Promise<unknown>;
  approvals: readonly PendingApproval[];
  onDecide(id: ApprovalId, decision: ApprovalDecision): Promise<void>;
}

function TreeItem({ tree, ...rest }: { tree: OrgTree } & NodeProps) {
  const first = tree.nodes[0]!.handoff;
  return (
    <li className="sa-org-tree" data-active={tree.active}>
      <div className="sa-org-root">
        <BotAvatar id={first.from_bot_id} name={rest.name(first.from_bot_id)} size={28} />
        <div className="sa-org-root-text">
          <strong>{rest.name(first.from_bot_id)}</strong>
          <span>
            {clock(first.created_at)} 在「{rest.roomName(first.origin_room_id)}」派出 · {treeSummary(tree)}
          </span>
        </div>
      </div>
      <ul className="sa-org-branch">
        {tree.nodes.map((node) => (
          <NodeItem key={node.handoff.id} node={node} {...rest} />
        ))}
      </ul>
    </li>
  );
}

function NodeItem({ node, ...rest }: { node: OrgNode } & NodeProps) {
  const { handoff, children } = node;
  const { open, onToggle, name, roomName, currentRoom, onOpenRoom, onCancel, approvals, onDecide } = rest;
  const asking = approvals.filter((item) => item.handoff.id === handoff.id);
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const expanded = open === handoff.id;
  const live = isOpen(handoff.state);
  const below = children.length;

  const cancel = async () => {
    setBusy(true);
    setError(null);
    try {
      await onCancel(handoff.id);
      setConfirming(false);
    } catch (cause) {
      setError(cause instanceof ApiRequestError || cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <li className="sa-org-node" data-state={handoff.state} data-asking={asking.length > 0 || undefined}>
      <button
        type="button"
        className="sa-org-card"
        aria-expanded={expanded}
        onClick={() => onToggle(handoff.id)}
      >
        <BotAvatar
          id={handoff.to_bot_id}
          name={name(handoff.to_bot_id)}
          state={asking.length > 0 ? "waiting" : AVATAR_STATE[handoff.state]}
          size={26}
        />
        <span className="sa-org-card-text">
          <span className="sa-org-card-top">
            <strong>{name(handoff.to_bot_id)}</strong>
            {asking.length > 0 ? (
              <span className="sa-org-state" data-state="waiting">
                等你批准
              </span>
            ) : (
              <span className="sa-org-state" data-state={handoff.state}>
                {HANDOFF_LABEL[handoff.state]}
              </span>
            )}
            {handoff.mode === "fire_and_forget" && <span className="sa-org-mode">不等结果</span>}
          </span>
          <span className="sa-org-prompt">{handoff.prompt}</span>
        </span>
      </button>
      {asking.map((item) => (
        <ApprovalCard
          key={item.approval.id}
          id={item.approval.id}
          tool={item.tool}
          reason={item.approval.reason}
          expiresAt={item.approval.expires_at}
          choices={approvalChoices(item.approval, item.tool)}
          onDecide={onDecide}
        />
      ))}
      {expanded && (
        <div className="sa-org-detail">
          <h4>派的活</h4>
          <pre>{handoff.prompt}</pre>
          {handoff.result_summary !== "" && (
            <>
              <h4>结果</h4>
              <pre>{handoff.result_summary}</pre>
            </>
          )}
          {handoff.error !== "" && (
            <>
              <h4>{handoff.state === "cancelled" ? "取消原因" : "没做成的原因"}</h4>
              <pre>{handoff.error}</pre>
            </>
          )}
          <p className="sa-org-meta">
            在「{roomName(handoff.target_room_id)}」里做 · {clock(handoff.created_at)} 派出
            {handoff.completed_at !== null && ` · ${clock(handoff.completed_at)} 结束`}
          </p>
          <div className="sa-org-actions">
            {handoff.target_room_id !== currentRoom && (
              <button type="button" className="sa-button-quiet" onClick={() => onOpenRoom(handoff.target_room_id)}>
                去它的房间看
              </button>
            )}
            {live &&
              (confirming ? (
                <>
                  <span className="sa-org-confirm">
                    {below > 0 ? "它和它派出去的活都会取消。" : "取消后它会停下。"}
                  </span>
                  <button type="button" className="sa-button-danger" disabled={busy} onClick={() => void cancel()}>
                    {busy ? "正在取消…" : "确定取消"}
                  </button>
                  <button type="button" className="sa-button-quiet" disabled={busy} onClick={() => setConfirming(false)}>
                    不取消
                  </button>
                </>
              ) : (
                <button type="button" className="sa-button-quiet" onClick={() => setConfirming(true)}>
                  取消这件活
                </button>
              ))}
          </div>
          {error && (
            <p className="sa-msg-error" role="alert">
              没取消成：{error}
            </p>
          )}
        </div>
      )}
      {below > 0 && (
        <ul className="sa-org-branch">
          {children.map((child) => (
            <NodeItem key={child.handoff.id} node={child} {...rest} />
          ))}
        </ul>
      )}
    </li>
  );
}
