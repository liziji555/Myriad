import { describe, expect, it } from "vitest";
import {
  hashSeed,
  MASCOT_COLORS,
  MASCOT_SHAPES,
  mascotStateFromPresence,
  mascotTimingFor,
  resolveMascotColor,
  resolveMascotShape,
} from "./mascotShapes";
import { globalBotSignalsOf } from "./presence";
import type { Bot } from "./types";

function fakeBot(overrides: Partial<Bot> = {}): Bot {
  return {
    id: "bot-1",
    name: "助手",
    kind: "assistant",
    tier: "mid",
    persona: "",
    enabled: true,
    created_at: 1,
    harness: "builtin",
    harness_command: "",
    is_master: false,
    role: "",
    avatar_shape: "",
    avatar_color: "",
    avatar_image: "",
    ...overrides,
  };
}

describe("mascotShapes", () => {
  it("resolves master defaults and sub-bots deterministically", () => {
    const masterShape = resolveMascotShape("b-master", "", true);
    const masterColor = resolveMascotColor("b-master", "", true);
    expect(masterShape.id).toBe("ball");
    expect(masterColor.id).toBe("black");

    const subColor1 = resolveMascotColor("b-sub-1", "", false);
    const subColor2 = resolveMascotColor("b-sub-1", "", false);
    expect(subColor1.id).toBe(subColor2.id);
    expect(subColor1.id).not.toBe("black");

    expect(resolveMascotShape("b-sub-1", "star", false).id).toBe("star");
    expect(resolveMascotShape("b-sub-1", "cat", false).id).toBe("ghost");
    expect(resolveMascotShape("b-sub-1", "clover", false).id).toBe("cloud");
    expect(resolveMascotShape("b-sub-1", "sparkle", false).id).toBe("star");
    expect(resolveMascotShape("b-sub-1", "blob", false).id).toBe("ball");
    expect(resolveMascotShape("b-sub-1", "gear", false).id).toBe("hexagon");
    expect(resolveMascotShape("b-sub-1", "whale", false).id).toBe("penguin");
    expect(resolveMascotColor("b-sub-1", "teal", false).id).toBe("cyan");
    expect(resolveMascotColor("b-sub-1", "pink", false).id).toBe("magenta");
    expect(resolveMascotColor("b-sub-1", "aurora", false).id).toBe("blue");
    expect(MASCOT_SHAPES.length).toBe(20);
    expect(new Set(MASCOT_SHAPES.map((s) => s.id)).size).toBe(MASCOT_SHAPES.length);
    expect(MASCOT_COLORS.length).toBe(11);
    // 没存造型的 Bot：新角色和它以前在最早 8 款里的造型一一对应
    const firstEight = ["blob", "pebble", "squircle", "tablet", "wedge", "hex", "cloud", "teardrop"];
    for (let i = 0; i < 200; i++) {
      const old = firstEight[hashSeed(`shape:bot-${i}`) % firstEight.length]!;
      expect(resolveMascotShape(`bot-${i}`, null, false).id).toBe(resolveMascotShape("x", old, false).id);
    }
  });

  it("maps tool names and presence states into granular mascot animations", () => {
    expect(mascotStateFromPresence("off")).toBe("sleeping");
    expect(mascotStateFromPresence("approval")).toBe("waiting");
    expect(mascotStateFromPresence("writing")).toBe("thinking");
    expect(mascotStateFromPresence("tool", "grep")).toBe("searching");
    expect(mascotStateFromPresence("tool", "ask_bot")).toBe("sending");
    expect(mascotStateFromPresence("tool", "shell")).toBe("working");
    expect(mascotStateFromPresence("idle")).toBe("idle");

    const timing = mascotTimingFor("bot-xyz");
    expect(timing.delaySec).toBeLessThanOrEqual(0);
    expect(timing.speed).toBeGreaterThanOrEqual(0.9);
  });

  it("aggregates cross-room global bot signals including unread done and sleeping states", () => {
    const master = fakeBot({ id: "m1", name: "主控", is_master: true });
    const worker = fakeBot({ id: "w1", name: "前端" });
    const sleeper = fakeBot({ id: "s1", name: "暂停", enabled: false });

    const signals = globalBotSignalsOf(
      [master, worker, sleeper],
      {
        "room-1": {
          messages: [
            {
              id: "msg-1",
              seq: 1,
              room_id: "room-1",
              sender: { kind: "bot", bot_id: "w1" },
              kind: "chat",
              content: "",
              state: "streaming",
              steps: [
                {
                  id: "c1",
                  tool: "grep",
                  title: "搜索代码",
                  state: "running",
                },
              ],
              mentions: [],
              reply_to: [],
              error: null,
              rev: 1,
              hop: 0,
              created_at: 10,
              updated_at: 10,
            },
          ],
          hasMore: false,
          loaded: true,
          queue: [],
        },
      },
      {},
      { m1: "done" },
    );

    expect(signals.m1?.mascotState).toBe("done");
    expect(signals.m1?.stopTarget).toBeUndefined();
    expect(signals.w1?.mascotState).toBe("searching");
    expect(signals.w1?.activeTool).toBe("grep");
    expect(signals.w1?.stopTarget).toEqual({ kind: "chat", roomId: "room-1" });
    expect(signals.s1?.mascotState).toBe("sleeping");
    expect(signals.s1?.stopTarget).toBeUndefined();

    // 当一个 Bot 同时有「等你验收」的任务和进行中的回复时，视觉保留 waiting，但仍保留可停止的回复目标。
    const mixed = globalBotSignalsOf(
      [worker],
      {
        "room-2": {
          messages: [],
          hasMore: false,
          loaded: true,
          activity: {
            room_id: "room-2",
            routing: false,
            speaking: "w1",
            speakers: ["w1"],
            queued: [],
            handled_seq: 0,
          },
          queue: [],
        },
      },
      {
        "room-2": [
          {
            id: "task-1",
            room_id: "room-2",
            title: "重构",
            scope: "",
            acceptance: "",
            owner_bot_id: "w1",
            state: "review",
            note: "",
            created_by: { kind: "user" },
            workdir: null,
            branch: null,
            artifacts: [],
            rev: 1,
            created_at: 1,
            updated_at: 2,
          },
        ],
      },
      {},
    );
    expect(mixed.w1?.mascotState).toBe("waiting");
    expect(mixed.w1?.stopTarget).toEqual({ kind: "chat", roomId: "room-2" });
    expect(mixed.w1?.stopLabel).toBe("停止回复");

    // 当一个 Bot 同时有一个待验收任务和另一个运行中任务时，停止按钮明确标出被停止任务的标题。
    const twoTasks = globalBotSignalsOf(
      [worker],
      {},
      {
        "room-2": [
          {
            id: "task-review",
            room_id: "room-2",
            title: "更新文档",
            scope: "",
            acceptance: "",
            owner_bot_id: "w1",
            state: "review",
            note: "",
            created_by: { kind: "user" },
            workdir: null,
            branch: null,
            artifacts: [],
            rev: 1,
            created_at: 1,
            updated_at: 2,
          },
          {
            id: "task-working",
            room_id: "room-2",
            title: "重构搜索",
            scope: "",
            acceptance: "",
            owner_bot_id: "w1",
            state: "working",
            note: "",
            created_by: { kind: "user" },
            workdir: null,
            branch: null,
            artifacts: [],
            rev: 1,
            created_at: 3,
            updated_at: 4,
          },
        ],
      },
      {},
    );
    expect(twoTasks.w1?.mascotState).toBe("waiting");
    expect(twoTasks.w1?.stopTarget).toEqual({ kind: "task", taskId: "task-working" });
    expect(twoTasks.w1?.stopLabel).toBe("停止任务「重构搜索」");
  });
});
