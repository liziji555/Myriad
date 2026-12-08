import type { MemoryLink } from "./types";

/** `shared/a.md` → 「共享 · a.md」，`bot:<id>/a.md` → 「<Bot 名> · a.md」。 */
export function memoryLabel(node: string, botName: (id: string) => string | undefined): string {
  if (node.startsWith("shared/")) return `共享 · ${node.slice("shared/".length)}`;
  const match = /^bot:([^/]+)\/(.+)$/.exec(node);
  if (!match) return node;
  const [, id, key] = match;
  return `${botName(id!) ?? id} · ${key}`;
}

/** 为什么推荐（或为什么还没推荐）。 */
export function linkReason(link: MemoryLink, now: number): string {
  const days = Math.floor(Math.max(0, now - link.last_at) / 86_400_000);
  const when = days === 0 ? "今天" : `${days} 天前`;
  const state = link.recommended ? "读一篇时会递上另一篇" : "分量不够，暂不推荐";
  return `一起读过 ${link.count} 次，最近一次${when}，分量 ${link.weight.toFixed(2)}：${state}`;
}

/** 推荐中的在前，再按分量排。 */
export function sortLinks(links: MemoryLink[]): MemoryLink[] {
  return [...links].sort((a, b) => Number(b.recommended) - Number(a.recommended) || b.weight - a.weight);
}
