import type { Bot, Harness, HarnessProbe } from "./types";

/** 输入框旁边能直接换的 harness：ACP 和自定义命令要写启动命令，去 Bot 档案里设。 */
export const QUICK_HARNESSES: readonly Harness[] = ["claude_code", "codex", "open_code", "gemini", "kimi"];

export interface HarnessChoice {
  harness: Harness;
  label: string;
  available: boolean;
  /** 菜单里那一行的小字：版本号，或者没装的说明。 */
  note: string;
}

/** 菜单里列哪些：探测到的常用 harness，按固定顺序，装了的在前。 */
export function harnessChoices(probes: readonly HarnessProbe[]): HarnessChoice[] {
  const choices = QUICK_HARNESSES.flatMap((harness) => {
    const probe = probes.find((item) => item.harness === harness);
    if (!probe) return [];
    return [
      {
        harness,
        label: probe.label,
        available: probe.available,
        note: probe.available ? (probe.version ?? "已安装") : `本机没装 ${probe.program}`,
      },
    ];
  });
  return [...choices.filter((c) => c.available), ...choices.filter((c) => !c.available)];
}

/** 派给某个 harness 时找谁：房间里已有的、团队里有但不在房间的，都没有就新建一个。 */
export type DelegateTarget =
  | { kind: "member"; bot: Bot }
  | { kind: "invite"; bot: Bot }
  | { kind: "create"; name: string };

export function delegateTarget(
  harness: Harness,
  label: string,
  roomMembers: readonly Bot[],
  allBots: readonly Bot[],
): DelegateTarget {
  const fits = (bot: Bot) => bot.enabled && bot.harness === harness && !bot.is_master;
  const member = roomMembers.find(fits);
  if (member) return { kind: "member", bot: member };
  const other = allBots.find(fits);
  if (other) return { kind: "invite", bot: other };
  // 点名靠 `@名字`，名字里不留空格。
  const base = label.replace(/\s+/g, "");
  const taken = new Set(allBots.map((bot) => bot.name.toLowerCase()));
  let name = base;
  for (let n = 2; taken.has(name.toLowerCase()); n += 1) name = `${base}${n}`;
  return { kind: "create", name };
}

/** 一个房间最多几个 Bot，和后端 `MAX_ROOM_MEMBERS` 一致。 */
export const MAX_ROOM_MEMBERS = 6;

/** 输入框里要填的东西：一句示例接在后面，或者派活时开头点名的那个 Bot。 */
export type Prefill = string | { mention: string; replace: readonly string[] };

/** 派活点名放在开头；开头已经点了 `replace` 里的哪个 Bot 就换掉，不会两个都叫上。 */
export function withDelegate(draft: string, mention: string, replace: readonly string[]): string {
  // 只吃掉点名后面的空格，换行、缩进和代码块原样留着。
  const lead = /^@(\S+)[ \t]*/.exec(draft);
  const rest = lead && replace.includes(lead[1]) ? draft.slice(lead[0].length) : draft;
  if (rest === "") return `@${mention} `;
  if (rest.startsWith("\n")) return `@${mention}${rest}`;
  return rest.startsWith("```") ? `@${mention}\n${rest}` : `@${mention} ${rest}`;
}
