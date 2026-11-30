import { describe, expect, it } from "vitest";
import type { RoomChat } from "./chat";
import { orgTrees, pendingApprovals, rootRoomOf, treeSummary } from "./orgchart";
import type { Handoff, HandoffState, Message } from "./types";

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

describe("pendingApprovals", () => {
  const reply = (id: string, bot: string, state: Message["state"], waiting: boolean, seq = 2): Message => ({
    id,
    seq,
    room_id: "room_coder",
    sender: { kind: "bot", bot_id: bot },
    content: "",
    mentions: [],
    hop: 0,
    reply_to: [],
    kind: "chat",
    steps: [
      {
        id: "c1",
        tool: "shell",
        title: "执行 cargo test",
        state: waiting ? "waiting" : "ok",
        ...(waiting
          ? {
              approval: {
                id: `apr_${id}`,
                reason: "要执行命令：cargo test",
                expires_at: 9,
                can_allow_task: false,
                can_allow_always: true,
              },
            }
          : {}),
      },
    ],
    state,
    error: null,
    rev: 1,
    created_at: 1,
    updated_at: 1,
  });

  const ask = (id: string, seq: number): Message => ({
    ...reply(id, "bot_lead", "complete", false, seq),
    sender: { kind: "user" },
    kind: "handoff",
    steps: [],
  });

  const emptyRoom: RoomChat = { messages: [], hasMore: false, loaded: true, queue: [] };

  it("只算还没结果的活里、被派活的 Bot 正在写的回复上等批准的那一步", () => {
    const running = handoff("hnd_1", "coder", "running", { target_message_id: "msg_ask" });
    const done = handoff("hnd_2", "reviewer", "done", { target_message_id: "msg_ask2" });
    const rooms = {
      room_coder: {
        ...emptyRoom,
        messages: [
          ask("msg_ask", 1),
          reply("msg_a", "bot_coder", "streaming", true),
          reply("msg_b", "bot_other", "streaming", true),
          reply("msg_c", "bot_coder", "complete", true),
          reply("msg_d", "bot_coder", "streaming", false),
        ],
      },
      room_reviewer: {
        ...emptyRoom,
        messages: [ask("msg_ask2", 1), reply("msg_e", "bot_reviewer", "streaming", true)],
      },
    };
    const pending = pendingApprovals([running, done], rooms);
    expect(pending.map((p) => [p.handoff.id, p.approval.id])).toEqual([["hnd_1", "apr_msg_a"]]);
    expect(pendingApprovals([running], {})).toEqual([]);
  });

  it("有几件活时算回复开始前最近派到的那件；都是回复开始后才派到的，算最先派到的那件", () => {
    const first = handoff("hnd_1", "coder", "running", { target_message_id: "msg_ask" });
    const later = handoff("hnd_2", "coder", "pending", { target_message_id: "msg_late" });
    const room = (messages: Message[]) => ({ room_coder: { ...emptyRoom, messages } });
    const direct = reply("msg_a", "bot_coder", "streaming", true, 2);
    expect(pendingApprovals([later], room([direct, ask("msg_late", 3)])).map((p) => p.handoff.id)).toEqual([
      "hnd_2",
    ]);
    expect(
      pendingApprovals([first, later], room([ask("msg_ask", 1), direct, ask("msg_late", 3)])).map(
        (p) => p.handoff.id,
      ),
    ).toEqual(["hnd_1"]);
    expect(
      pendingApprovals(
        [first, later],
        room([ask("msg_ask", 1), ask("msg_late", 3), reply("msg_b", "bot_coder", "streaming", true, 4)]),
      ).map((p) => p.handoff.id),
    ).toEqual(["hnd_2"]);
  });

  it("往上找到最开始派活的房间", () => {
    const top = handoff("hnd_1", "coder", "waiting");
    const child = handoff("hnd_2", "tester", "running", {
      parent_handoff_id: "hnd_1",
      origin_room_id: "room_coder",
    });
    expect(rootRoomOf(child, [top, child])).toBe("room_lead");
    expect(rootRoomOf(child, [child])).toBe("room_coder");
  });
});
