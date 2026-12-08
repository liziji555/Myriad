import { describe, expect, it } from "vitest";
import { ruleKind, ruleRows, statChips, toggled } from "./reflexStats";
import type { Reflex, ReflexStats } from "./types";

function rule(id: string, patch: Partial<Reflex> = {}): Reflex {
  return {
    id,
    name: id,
    kind: "guard",
    bot_id: null,
    room_id: null,
    event: null,
    tool: "shell",
    pattern: "rm -rf",
    judge: null,
    op: "and",
    inputs: [],
    inhibitors: [],
    message: "别删",
    lifespan: "session",
    enabled: true,
    mode: "enforce",
    created_at: 0,
    updated_at: 0,
    ...patch,
  };
}

function stats(id: string, patch: Partial<ReflexStats> = {}): ReflexStats {
  return {
    reflex_id: id,
    fired: 0,
    blocked: 0,
    shadow: 0,
    passed: 0,
    misfire: 0,
    overridden: 0,
    failed: 0,
    last_hit_at: null,
    ...patch,
  };
}

describe("reflex stats", () => {
  it("puts enabled, recently hit rules first and fills missing stats", () => {
    const rows = ruleRows(
      [rule("off", { enabled: false }), rule("old"), rule("new"), rule("none")],
      [stats("old", { last_hit_at: 5 }), stats("new", { last_hit_at: 9 }), stats("off", { last_hit_at: 99 })],
    );
    expect(rows.map((r) => r.rule.id)).toEqual(["new", "old", "none", "off"]);
    expect(rows[2]!.stats.blocked).toBe(0);
  });

  it("only shows non-zero counts", () => {
    const [row] = ruleRows([rule("a")], [stats("a", { blocked: 2, overridden: 1 })]);
    expect(statChips(row!)).toEqual([
      { label: "拦下", value: 2 },
      { label: "你放行", value: 1 },
    ]);
  });

  it("labels observed guards", () => {
    expect(ruleKind(rule("a", { mode: "observe" }))).toBe("拦截·观察中");
    expect(ruleKind(rule("a", { kind: "sensor" }))).toBe("提醒");
  });

  it("keeps every field when toggling", () => {
    const body = toggled(rule("a", { enabled: false, room_id: "room_1" }));
    expect(body.enabled).toBe(true);
    expect(body).toMatchObject({ room_id: "room_1", pattern: "rm -rf", mode: "enforce", tool: "shell" });
    expect(body).not.toHaveProperty("bot_id");
  });
});
