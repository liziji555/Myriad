import { ExternalLink } from "lucide-react";
import { approvalChoices } from "../api/approvals";
import type { PendingApproval } from "../api/orgchart";
import type { ApprovalDecision, ApprovalId, Bot, Room, RoomId } from "../api/types";
import { BotAvatar } from "./BotAvatar";
import { ApprovalCard } from "./Timeline";
import { Button } from "@/components/ui/button";

interface Props {
  approvals: readonly PendingApproval[];
  bots: readonly Bot[];
  rooms: readonly Room[];
  onDecide(id: ApprovalId, decision: ApprovalDecision): Promise<void>;
  onOpenRoom(roomId: RoomId): void;
}

export function HandoffApprovals({ approvals, bots, rooms, onDecide, onOpenRoom }: Props) {
  if (approvals.length === 0) return null;
  const name = (id: string) => bots.find((bot) => bot.id === id)?.name ?? "已删除 Bot";
  return (
    <ul
      className="mx-auto flex w-full max-w-[820px] flex-col gap-2 px-4 pt-3"
      aria-label="跨房间待审批"
    >
      {approvals.map((item) => (
        <li key={item.approval.id} className="rounded-lg border border-border bg-card p-3">
          <div className="mb-2 flex items-center justify-between gap-2 text-xs">
            <div className="flex items-center gap-2 min-w-0">
              <BotAvatar id={item.handoff.to_bot_id} name={name(item.handoff.to_bot_id)} state="waiting" size={20} />
              <span className="truncate text-foreground">
                <strong>{name(item.handoff.to_bot_id)}</strong> 请求批准
              </span>
            </div>
            <Button
              variant="ghost"
              size="xs"
              onClick={() => onOpenRoom(item.handoff.target_room_id)}
              title={`打开「${rooms.find((room) => room.id === item.handoff.target_room_id)?.name ?? "目标房间"}」`}
            >
              <ExternalLink className="h-3 w-3" />
              查看房间
            </Button>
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
