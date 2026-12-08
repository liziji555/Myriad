import type { Reflex, ReflexStats, SaveReflexRequest } from "./types";

export interface RuleRow {
  rule: Reflex;
  stats: ReflexStats;
}

const KIND_LABEL: Record<Reflex["kind"], string> = { sensor: "提醒", logic: "组合", guard: "拦截" };

function empty(rule: Reflex): ReflexStats {
  return {
    reflex_id: rule.id,
    fired: 0,
    blocked: 0,
    shadow: 0,
    passed: 0,
    misfire: 0,
    overridden: 0,
    failed: 0,
    last_hit_at: null,
  };
}

/** 规则和统计按 id 对上；开着的在前，再按最近命中排。 */
export function ruleRows(rules: Reflex[], stats: ReflexStats[]): RuleRow[] {
  const byId = new Map(stats.map((s) => [s.reflex_id, s]));
  return rules
    .map((rule) => ({ rule, stats: byId.get(rule.id) ?? empty(rule) }))
    .sort(
      (a, b) =>
        Number(b.rule.enabled) - Number(a.rule.enabled) ||
        (b.stats.last_hit_at ?? 0) - (a.stats.last_hit_at ?? 0) ||
        a.rule.name.localeCompare(b.rule.name),
    );
}

/** 一行里要显示的几个数，零就不显示。 */
export function statChips(row: RuleRow): { label: string; value: number }[] {
  const s = row.stats;
  const all = [
    { label: "亮起", value: s.fired },
    { label: "拦下", value: s.blocked },
    { label: "本来会拦", value: s.shadow },
    { label: "放行", value: s.passed },
    { label: "误拦", value: s.misfire },
    { label: "你放行", value: s.overridden },
    { label: "拦了仍失败", value: s.failed },
  ];
  return all.filter((chip) => chip.value > 0);
}

export function ruleKind(rule: Reflex): string {
  if (rule.kind === "guard" && rule.mode === "observe") return "拦截·观察中";
  return KIND_LABEL[rule.kind];
}

/** 整条改写时带上原来的全部字段，只改 `enabled`。 */
export function toggled(rule: Reflex): SaveReflexRequest {
  return {
    name: rule.name,
    kind: rule.kind,
    ...(rule.bot_id ? { bot_id: rule.bot_id } : {}),
    ...(rule.room_id ? { room_id: rule.room_id } : {}),
    ...(rule.event ? { event: rule.event } : {}),
    ...(rule.tool ? { tool: rule.tool } : {}),
    ...(rule.pattern ? { pattern: rule.pattern } : {}),
    ...(rule.judge ? { judge: rule.judge } : {}),
    op: rule.op,
    inputs: rule.inputs,
    inhibitors: rule.inhibitors,
    message: rule.message,
    lifespan: rule.lifespan,
    enabled: !rule.enabled,
    mode: rule.mode,
  };
}
