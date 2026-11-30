import { approvalChoices } from "../api/approvals";
import type { PendingApproval } from "../api/orgchart";
import type { ApprovalDecision, ApprovalId, Bot, Room, RoomId } from "../api/types";
import { BotAvatar } from "./BotAvatar";
import { ApprovalCard } from "./Timeline";

interface Props {
  approvals: readonly PendingApproval[];
  bots: readonly Bot[];
  rooms: readonly Room[];
  onDecide(id: ApprovalId, decision: ApprovalDecision): Promise<void>;
  onOpenRoom(roomId: RoomId): void;
}

/**
 * 从这个房间派出去的活里，有 Bot 在自己的房间等人批准：把审批卡搬到这里，不用切过去也能批。
 * 没有就什么都不画。
 */
export function HandoffApprovals({ approvals, bots, rooms, onDecide, onOpenRoom }: Props) {
  if (approvals.length === 0) return null;
  const name = (id: string) => bots.find((bot) => bot.id === id)?.name ?? "已删掉的 Bot";
  return (
    <ul className="sa-handoff-approvals" aria-label="派出去的活在等你批准">
      {approvals.map((item) => (
        <li key={item.approval.id}>
          <div className="sa-handoff-approval-head">
            <BotAvatar id={item.handoff.to_bot_id} name={name(item.handoff.to_bot_id)} state="waiting" size={22} />
            <span>
              <strong>{name(item.handoff.to_bot_id)}</strong> 在做派给它的活，等你批准
            </span>
            <button
              type="button"
              className="sa-button-quiet"
              onClick={() => onOpenRoom(item.handoff.target_room_id)}
              title={`去「${rooms.find((room) => room.id === item.handoff.target_room_id)?.name ?? "它的房间"}」看它做到哪了`}
            >
              去它的房间看
            </button>
          </div>
          <ApprovalCard
            id={item.approval.id}
            tool={item.tool}
            reason={item.approval.reason}
            expiresAt={item.approval.expires_at}
            choices={approvalChoices(item.approval, item.tool)}
            onDecide={onDecide}
          />
        </li>
      ))}
    </ul>
  );
}
