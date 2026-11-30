import type { RoomChat } from "./chat";
import type { Handoff, HandoffId, HandoffState, MessageId, RoomId, StepApproval } from "./types";

/** 协作图上的一个节点：一件派出去的活，和它再往下派的。 */
export interface OrgNode {
  readonly handoff: Handoff;
  readonly children: readonly OrgNode[];
}

/** 一次派活：从哪个房间、哪个 Bot 发起的，下面挂着整棵树。 */
export interface OrgTree {
  readonly rootId: HandoffId;
  readonly nodes: readonly OrgNode[];
  /** 这棵树里还有没有没结果的活。 */
  readonly active: boolean;
  /** 最近一次变化的时间。 */
  readonly updatedAt: number;
}

export const HANDOFF_LABEL: Record<HandoffState, string> = {
  pending: "排队中",
  running: "在做",
  waiting: "等下级",
  done: "做完了",
  failed: "没做成",
  cancelled: "已取消",
};

export function isOpen(state: HandoffState): boolean {
  return state === "pending" || state === "running" || state === "waiting";
}

export interface OrgFilter {
  /** 只要和这个房间有关的树（树里有一件活从它派出，或者派进它）。 */
  readonly roomId?: RoomId;
  /** 只要还有活没结果的树。 */
  readonly activeOnly?: boolean;
}

/**
 * 把派活记录排成树。同一条回复里一起派出去的几件各自是根，这里按「派活的房间 + 派活的 Bot + 那条回复」
 * 归成一棵，这样一次派给三个 Bot 画成一个起点三条分支。树按最近有变化的排在前面。
 */
export function orgTrees(handoffs: readonly Handoff[], filter: OrgFilter = {}): OrgTree[] {
  const childrenOf = new Map<HandoffId, Handoff[]>();
  const known = new Set(handoffs.map((h) => h.id));
  const tops: Handoff[] = [];
  for (const handoff of handoffs) {
    const parent = handoff.parent_handoff_id;
    // 上一级不在手上的这几百条里（太早了）：当成起点画。
    if (parent && known.has(parent)) {
      const list = childrenOf.get(parent) ?? [];
      list.push(handoff);
      childrenOf.set(parent, list);
    } else {
      tops.push(handoff);
    }
  }
  const build = (handoff: Handoff): OrgNode => ({
    handoff,
    children: (childrenOf.get(handoff.id) ?? []).map(build),
  });
  const groups = new Map<string, OrgNode[]>();
  for (const top of tops) {
    const key = `${top.origin_room_id}|${top.from_bot_id}|${top.origin_message_id ?? top.id}`;
    const list = groups.get(key) ?? [];
    list.push(build(top));
    groups.set(key, list);
  }
  const trees: OrgTree[] = [];
  for (const nodes of groups.values()) {
    const all = nodes.flatMap(flatten);
    if (
      filter.roomId &&
      !all.some((h) => h.origin_room_id === filter.roomId || h.target_room_id === filter.roomId)
    ) {
      continue;
    }
    const active = all.some((h) => isOpen(h.state));
    if (filter.activeOnly && !active) continue;
    trees.push({
      rootId: nodes[0]!.handoff.id,
      nodes,
      active,
      updatedAt: Math.max(...all.map((h) => h.updated_at)),
    });
  }
  return trees.sort((a, b) => b.updatedAt - a.updatedAt || b.rootId.localeCompare(a.rootId));
}

function flatten(node: OrgNode): Handoff[] {
  return [node.handoff, ...node.children.flatMap(flatten)];
}

/** 一棵树里各种状态各有几件，给标题用：「2 在做 · 1 做完了」。 */
export function treeSummary(tree: OrgTree): string {
  const counts = new Map<HandoffState, number>();
  for (const handoff of tree.nodes.flatMap(flatten)) {
    counts.set(handoff.state, (counts.get(handoff.state) ?? 0) + 1);
  }
  const order: HandoffState[] = ["running", "waiting", "pending", "done", "failed", "cancelled"];
  return order
    .filter((state) => counts.has(state))
    .map((state) => `${counts.get(state)} ${HANDOFF_LABEL[state]}`)
    .join(" · ");
}

/** 一件派出去的活卡在等人批准：被派活的 Bot 在它自己的房间里想做一件要人点头的事。 */
export interface PendingApproval {
  readonly handoff: Handoff;
  readonly messageId: MessageId;
  readonly stepId: string;
  readonly tool: string;
  readonly approval: StepApproval;
}

/**
 * 还没结果的派活里，哪些在等人批准。看的是被派活的 Bot 在目标房间里正在写的回复；
 * 那个房间的消息还没拉到（`chatRooms` 里没有）就当没有。
 */
export function pendingApprovals(
  handoffs: readonly Handoff[],
  chatRooms: Readonly<Record<RoomId, RoomChat | undefined>>,
): PendingApproval[] {
  const out: PendingApproval[] = [];
  const seen = new Set<string>();
  const open = handoffs.filter((handoff) => isOpen(handoff.state));
  for (const roomId of new Set(open.map((handoff) => handoff.target_room_id))) {
    const messages = chatRooms[roomId]?.messages ?? [];
    const seqOf = new Map(messages.map((message) => [message.id, message.seq]));
    for (const message of messages) {
      if (message.state !== "streaming" || message.sender.kind !== "bot") continue;
      const botId = message.sender.bot_id;
      // 这条回复是在做哪件活：算回复开始前最近派到的那件。
      // 没有的话，算回复开始后最先派到的那件：Bot 可能在同一条回复里接着读到并做它，
      // 就算没读到，这件活也正被这张审批卡挡着，派活的人该看得到。
      let handoff: Handoff | undefined;
      let before = -1;
      let after = Infinity;
      for (const candidate of open) {
        if (candidate.target_room_id !== roomId || candidate.to_bot_id !== botId) continue;
        const sent = candidate.target_message_id ? seqOf.get(candidate.target_message_id) : undefined;
        if (sent === undefined) continue;
        if (sent < message.seq) {
          if (sent > before) {
            handoff = candidate;
            before = sent;
          }
        } else if (before < 0 && sent < after) {
          handoff = candidate;
          after = sent;
        }
      }
      if (!handoff) continue;
      for (const step of message.steps) {
        if (step.state !== "waiting" || !step.approval || seen.has(step.approval.id)) continue;
        seen.add(step.approval.id);
        out.push({ handoff, messageId: message.id, stepId: step.id, tool: step.tool, approval: step.approval });
      }
    }
  }
  return out;
}

/** 这件活最上面是从哪个房间派出来的。上一级不在手上时，就是它自己的派出房间。 */
export function rootRoomOf(handoff: Handoff, handoffs: readonly Handoff[]): RoomId {
  let current = handoff;
  for (let hops = 0; hops < 16 && current.parent_handoff_id; hops += 1) {
    const parent = handoffs.find((h) => h.id === current.parent_handoff_id);
    if (!parent) break;
    current = parent;
  }
  return current.origin_room_id;
}
