import { isHandoffOpen } from "./presence";
import type { Bot, BotHandoff, BotId, HandoffId, HandoffState } from "./types";

/** 协作架构图上的一个 Bot。坐标是节点中心，单位是图自己的坐标系（见 `OrgChart.width/height`）。 */
export interface OrgNode {
  botId: BotId;
  name: string;
  role: string;
  isMaster: boolean;
  enabled: boolean;
  /** 职责分组的名字。 */
  group: string;
  /** 交给它、还没结束的委派。 */
  assigned: number;
  /** 它派出去、还没结束的委派。 */
  delegated: number;
  x: number;
  y: number;
}

/** 一对 Bot 之间的委派连线（同一方向的多次委派合成一条）。 */
export interface OrgEdge {
  id: string;
  from: BotId;
  to: BotId;
  /** 这条线上一共几件（受筛选影响）。 */
  total: number;
  /** 还没结束的几件。 */
  open: number;
  /** 在等子委派的几件。 */
  waiting: number;
  /** 最近一件的状态。 */
  lastState: HandoffState;
  /** 最近一件什么时候派的。 */
  lastAt: number;
  /** 最早一件还没结束的是什么时候派的（算耗时用）；都结束了就是 `null`。 */
  openSince: number | null;
  /** 这条线上的委派，新的在前。 */
  handoffIds: HandoffId[];
}

export interface OrgGroup {
  label: string;
  botIds: BotId[];
}

export interface OrgChart {
  nodes: OrgNode[];
  edges: OrgEdge[];
  groups: OrgGroup[];
  width: number;
  height: number;
}

export const ORG_SLOT_W = 124;
export const ORG_ROW_H = 146;
export const ORG_COLUMNS = 3;
const ORG_TOP = 62;
const ORG_PAD_BOTTOM = 84;
/** 节点中心到头像上沿：连线落在这里。 */
export const ORG_NODE_TOP = 28;
/** 节点中心到名字、标签下沿：连线从这里出发，不压字。 */
export const ORG_NODE_BOTTOM = 58;
const ORG_MASTER_TOP = 36;
const ORG_MASTER_BOTTOM = 66;
const UNGROUPED = "未分组";

/** 筛选：只看还没结束的，或者全部历史。 */
export type OrgFilter = "active" | "all";

/** 筛选之后要画的委派。 */
export function visibleHandoffs(handoffs: readonly BotHandoff[], filter: OrgFilter): BotHandoff[] {
  return filter === "active" ? handoffs.filter(isHandoffOpen) : [...handoffs];
}

/**
 * 组织架构图：主控居中在最上面，其余 Bot 按职责标签分组排在下面（同组挨着，组内按名字），
 * 每组一行最多 `ORG_COLUMNS` 个；委派按「谁 → 谁」合成连线。坐标只取决于 Bot 和分组，不随状态跳动。
 */
export function buildOrgChart(
  bots: readonly Bot[],
  handoffs: readonly BotHandoff[],
  filter: OrgFilter = "active",
): OrgChart {
  const width = ORG_SLOT_W * ORG_COLUMNS;
  const master = bots.find((b) => b.is_master && b.enabled) ?? bots.find((b) => b.is_master);
  const open = handoffs.filter(isHandoffOpen);
  const count = (pick: (h: BotHandoff) => BotId, id: BotId) => open.filter((h) => pick(h) === id).length;
  const node = (bot: Bot, group: string, x: number, y: number): OrgNode => ({
    botId: bot.id,
    name: bot.name,
    role: bot.role,
    isMaster: bot.is_master,
    enabled: bot.enabled,
    group,
    assigned: count((h) => h.to_bot_id, bot.id),
    delegated: count((h) => h.from_bot_id, bot.id),
    x,
    y,
  });

  const nodes: OrgNode[] = [];
  let y = ORG_TOP;
  if (master) {
    nodes.push(node(master, "主控中枢", width / 2, y));
    y += ORG_ROW_H;
  }
  // 子 Bot 按职责分组排：同组挨着（组内按名字），一行最多 ORG_COLUMNS 个，不满一行的居中。
  const grouped = new Map<string, Bot[]>();
  for (const bot of bots.filter((b) => b.id !== master?.id)) {
    const label = bot.role.trim() || UNGROUPED;
    grouped.set(label, [...(grouped.get(label) ?? []), bot]);
  }
  const labels = [...grouped.keys()].sort((a, b) =>
    a === UNGROUPED ? 1 : b === UNGROUPED ? -1 : a.localeCompare(b, "zh-Hans-CN"),
  );
  const groups: OrgGroup[] = labels.map((label) => ({
    label,
    botIds: grouped
      .get(label)!
      .sort((a, b) => a.name.localeCompare(b.name, "zh-Hans-CN") || a.id.localeCompare(b.id))
      .map((b) => b.id),
  }));
  const order = groups.flatMap((group) => group.botIds.map((id) => [group.label, id] as const));
  const byId = new Map(bots.map((b) => [b.id, b] as const));
  order.forEach(([label, id], index) => {
    const row = Math.floor(index / ORG_COLUMNS);
    const column = index % ORG_COLUMNS;
    const inRow = Math.min(ORG_COLUMNS, order.length - row * ORG_COLUMNS);
    const offset = ((ORG_COLUMNS - inRow) * ORG_SLOT_W) / 2;
    nodes.push(node(byId.get(id)!, label, offset + column * ORG_SLOT_W + ORG_SLOT_W / 2, y + row * ORG_ROW_H));
  });
  const lastY = nodes.reduce((most, n) => Math.max(most, n.y), ORG_TOP);
  const height = lastY + ORG_PAD_BOTTOM;

  const known = new Set(nodes.map((n) => n.botId));
  const byPair = new Map<string, BotHandoff[]>();
  for (const handoff of visibleHandoffs(handoffs, filter)) {
    if (!known.has(handoff.from_bot_id) || !known.has(handoff.to_bot_id)) continue;
    const key = `${handoff.from_bot_id}>${handoff.to_bot_id}`;
    byPair.set(key, [...(byPair.get(key) ?? []), handoff]);
  }
  const edges: OrgEdge[] = [...byPair.entries()].map(([id, list]) => {
    const sorted = [...list].sort((a, b) => b.created_at - a.created_at || b.id.localeCompare(a.id));
    const openOnes = sorted.filter(isHandoffOpen);
    return {
      id,
      from: sorted[0]!.from_bot_id,
      to: sorted[0]!.to_bot_id,
      total: sorted.length,
      open: openOnes.length,
      waiting: sorted.filter((h) => h.state === "waiting").length,
      lastState: sorted[0]!.state,
      lastAt: sorted[0]!.created_at,
      openSince: openOnes.length > 0 ? Math.min(...openOnes.map((h) => h.created_at)) : null,
      handoffIds: sorted.map((h) => h.id),
    };
  });
  // 进行中的画在最上面。
  edges.sort((a, b) => a.open - b.open || a.lastAt - b.lastAt);
  return { nodes, edges, groups, width, height };
}

const topOf = (n: OrgNode) => n.y - (n.isMaster ? ORG_MASTER_TOP : ORG_NODE_TOP);
const bottomOf = (n: OrgNode) => n.y + (n.isMaster ? ORG_MASTER_BOTTOM : ORG_NODE_BOTTOM);

/** 一条连线的贝塞尔路径：往下的从起点的字下沿出发、落到终点头像上沿；往上的反过来；同一行的从头顶拱过去。 */
export function edgePath(from: OrgNode, to: OrgNode): string {
  if (Math.abs(from.y - to.y) < 1) {
    const lift = 30 + Math.abs(to.x - from.x) * 0.2;
    const y1 = topOf(from);
    const y2 = topOf(to);
    return `M ${from.x} ${y1} C ${from.x} ${y1 - lift}, ${to.x} ${y2 - lift}, ${to.x} ${y2}`;
  }
  const down = to.y > from.y;
  const y1 = down ? bottomOf(from) : topOf(from);
  const y2 = down ? topOf(to) : bottomOf(to);
  const bend = Math.max(36, Math.abs(y2 - y1) / 2);
  const c1 = y1 + (down ? bend : -bend);
  const c2 = y2 + (down ? -bend : bend);
  return `M ${from.x} ${y1} C ${from.x} ${c1}, ${to.x} ${c2}, ${to.x} ${y2}`;
}

/** 连线标签放的位置：靠近终点的一段上，同一行的放到拱顶附近。 */
export function edgeLabelAt(from: OrgNode, to: OrgNode): { x: number; y: number } {
  if (Math.abs(from.y - to.y) < 1) {
    const lift = 30 + Math.abs(to.x - from.x) * 0.2;
    return { x: (from.x + to.x) / 2, y: Math.min(topOf(from), topOf(to)) - lift * 0.75 };
  }
  const down = to.y > from.y;
  const y1 = down ? bottomOf(from) : topOf(from);
  const y2 = down ? topOf(to) : bottomOf(to);
  // 放在靠近终点的六成处：同一个 Bot 派出的几条线，标签不会都挤在它脚下。
  const t = 0.6;
  return { x: from.x + (to.x - from.x) * t, y: y1 + (y2 - y1) * t };
}

/** 连线标签胶囊要多宽：中文按一个字宽，英文数字按半个字宽（字号 10）。 */
export function pillWidth(text: string): number {
  let width = 0;
  for (const char of text) width += char.charCodeAt(0) < 0x2e80 ? 6 : 10.5;
  return Math.ceil(width) + 14;
}

/** 协作树上的一个节点和它下面的子委派。 */
export interface HandoffTreeNode {
  handoff: BotHandoff;
  children: HandoffTreeNode[];
}

/**
 * 把委派按父子关系拼成树：没有上级（或上级不在手上）的是根。根按最近派的在前，子节点按派的先后。
 * `filter` 为 `active` 时只留还有没结束节点的树。`only` 给了就只留包含这些委派的树。
 */
export function handoffTrees(
  handoffs: readonly BotHandoff[],
  filter: OrgFilter = "all",
  only?: ReadonlySet<HandoffId>,
): HandoffTreeNode[] {
  const byId = new Map(handoffs.map((h) => [h.id, h] as const));
  const children = new Map<HandoffId, BotHandoff[]>();
  const roots: BotHandoff[] = [];
  for (const handoff of handoffs) {
    const parent = handoff.parent_handoff_id;
    if (parent && byId.has(parent)) {
      children.set(parent, [...(children.get(parent) ?? []), handoff]);
    } else {
      roots.push(handoff);
    }
  }
  const grow = (handoff: BotHandoff): HandoffTreeNode => ({
    handoff,
    children: (children.get(handoff.id) ?? [])
      .sort((a, b) => a.created_at - b.created_at || a.id.localeCompare(b.id))
      .map(grow),
  });
  const contains = (tree: HandoffTreeNode, test: (h: BotHandoff) => boolean): boolean =>
    test(tree.handoff) || tree.children.some((child) => contains(child, test));
  return roots
    .sort((a, b) => b.created_at - a.created_at || b.id.localeCompare(a.id))
    .map(grow)
    .filter((tree) => filter === "all" || contains(tree, isHandoffOpen))
    .filter((tree) => !only || contains(tree, (h) => only.has(h.id)));
}

export const HANDOFF_STATE_LABEL: Record<HandoffState, string> = {
  pending: "待投递",
  running: "进行中",
  waiting: "等子任务",
  done: "已完成",
  failed: "失败",
  cancelled: "已取消",
};

/** 「3 秒」「2 分」「1 小时 5 分」这样的耗时。 */
export function formatElapsed(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  if (seconds < 60) return `${seconds} 秒`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes} 分`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest > 0 ? `${hours} 小时 ${rest} 分` : `${hours} 小时`;
}
