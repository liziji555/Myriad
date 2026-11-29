import { describe, expect, it } from "vitest";
import {
  MASCOT_COLORS,
  MASCOT_SHAPES,
  SUB_BOT_SHAPES,
  colorSwatch,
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
  it("主控默认是鲲鹏 + 沧溟，v1 的黑白灵珠自动换成鲲鹏；子 Bot 稳定分配且不会拿到鲲鹏", () => {
    expect(resolveMascotShape("b-master", "", true).id).toBe("kunpeng");
    expect(resolveMascotColor("b-master", "", true).id).toBe("abyss");
    // v1 存下来的主控默认形象。
    expect(resolveMascotShape("b-master", "orb", true, "obsidian").id).toBe("kunpeng");
    expect(resolveMascotColor("b-master", "obsidian", true, "orb").id).toBe("abyss");
    // 主控手动换过的形象照用。
    expect(resolveMascotShape("b-master", "cat", true, "rose").id).toBe("cat");
    expect(resolveMascotColor("b-master", "rose", true, "cat").id).toBe("rose");

    const subColor1 = resolveMascotColor("b-sub-1", "", false);
    expect(resolveMascotColor("b-sub-1", "", false).id).toBe(subColor1.id);
    expect(["abyss", "obsidian", "slate"]).not.toContain(subColor1.id);
    expect(resolveMascotShape("b-sub-1", "cat", false).id).toBe("cat");
    expect(resolveMascotColor("b-sub-1", "aurora", false).id).toBe("aurora");
    // 鲲鹏留给主控：别的 Bot 存了也不用。
    expect(resolveMascotShape("b-sub-1", "kunpeng", false).id).not.toBe("kunpeng");
    for (let i = 0; i < 40; i++) {
      expect(resolveMascotShape(`b-${i}`, "", false).id).not.toBe("kunpeng");
    }

    expect(MASCOT_SHAPES.length).toBe(13);
    expect(SUB_BOT_SHAPES.length).toBe(12);
    expect(MASCOT_COLORS.length).toBe(13);
    for (const shape of MASCOT_SHAPES) {
      expect(shape.path.startsWith("M ")).toBe(true);
      expect(shape.eyes).toHaveLength(2);
    }
  });

  it("色票：纯色用浅色墨色，渐变色给出 CSS 渐变", () => {
    expect(colorSwatch(MASCOT_COLORS.find((c) => c.id === "cobalt")!)).toBe("#2F6BD8");
    expect(colorSwatch(MASCOT_COLORS.find((c) => c.id === "abyss")!)).toMatch(/^linear-gradient\(135deg/);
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
