import { describe, expect, it } from "vitest";
import { orgTrees, treeSummary } from "./orgchart";
import type { Handoff, HandoffState } from "./types";

const handoff = (
  id: string,
  to: string,
  state: HandoffState,
  extra: Partial<Handoff> = {},
): Handoff => ({
  id,
  root_id: id,
  parent_handoff_id: null,
  origin_room_id: "room_lead",
  target_room_id: `room_${to}`,
  from_bot_id: "bot_lead",
  to_bot_id: `bot_${to}`,
  origin_message_id: "msg_1",
  target_message_id: null,
  prompt: "做事",
  mode: "wait",
  state,
  result_summary: "",
  error: "",
  depth: 1,
  created_at: 1,
  updated_at: 1,
  completed_at: null,
  ...extra,
});

describe("orgTrees", () => {
  it("同一条回复派出去的几件归成一棵，下级挂在上级下面", () => {
    const trees = orgTrees([
      handoff("hnd_1", "coder", "waiting"),
      handoff("hnd_2", "reviewer", "done"),
      handoff("hnd_3", "tester", "running", {
        root_id: "hnd_1",
        parent_handoff_id: "hnd_1",
        from_bot_id: "bot_coder",
        origin_room_id: "room_coder",
        origin_message_id: "msg_9",
        depth: 2,
      }),
    ]);
    expect(trees).toHaveLength(1);
    expect(trees[0]!.nodes.map((n) => n.handoff.id)).toEqual(["hnd_1", "hnd_2"]);
    expect(trees[0]!.nodes[0]!.children.map((n) => n.handoff.id)).toEqual(["hnd_3"]);
    expect(trees[0]!.active).toBe(true);
    expect(treeSummary(trees[0]!)).toBe("1 在做 · 1 等下级 · 1 做完了");
  });

  it("不同回复派的各成一棵，最近有变化的在前", () => {
    const trees = orgTrees([
      handoff("hnd_1", "coder", "done", { updated_at: 5 }),
      handoff("hnd_2", "coder", "running", { origin_message_id: "msg_2", updated_at: 9 }),
    ]);
    expect(trees.map((t) => t.rootId)).toEqual(["hnd_2", "hnd_1"]);
  });

  it("只看进行中、只看和某个房间有关的", () => {
    const all = [
      handoff("hnd_1", "coder", "done"),
      handoff("hnd_2", "reviewer", "running", { origin_message_id: "msg_2" }),
    ];
    expect(orgTrees(all, { activeOnly: true }).map((t) => t.rootId)).toEqual(["hnd_2"]);
    expect(orgTrees(all, { roomId: "room_coder" }).map((t) => t.rootId)).toEqual(["hnd_1"]);
    expect(orgTrees(all, { roomId: "room_lead" })).toHaveLength(2);
    expect(orgTrees(all, { roomId: "room_other" })).toEqual([]);
  });

  it("上一级不在列表里的当成起点", () => {
    const trees = orgTrees([handoff("hnd_3", "tester", "running", { parent_handoff_id: "hnd_gone" })]);
    expect(trees).toHaveLength(1);
    expect(trees[0]!.nodes[0]!.handoff.id).toBe("hnd_3");
  });
});
