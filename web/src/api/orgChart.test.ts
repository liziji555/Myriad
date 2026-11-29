import { describe, expect, it } from "vitest";
import {
  buildOrgChart,
  edgePath,
  formatElapsed,
  handoffTrees,
  ORG_COLUMNS,
  pillWidth,
  visibleHandoffs,
} from "./orgChart";
import type { Bot, BotHandoff } from "./types";

const bot = (id: string, patch: Partial<Bot> = {}): Bot =>
  ({
    id,
    name: id,
    kind: "assistant",
    persona: "",
    tier: "mid",
    enabled: true,
    harness: "builtin",
    harness_command: "",
    is_master: false,
    role: "",
    avatar_shape: "",
    avatar_color: "",
    avatar_image: "",
    created_at: 1,
    ...patch,
  }) as Bot;

const handoff = (id: string, patch: Partial<BotHandoff> = {}): BotHandoff => ({
  id,
  root_id: id,
  parent_handoff_id: null,
  origin_room_id: "room_m",
  target_room_id: "room_t",
  from_bot_id: "master",
  to_bot_id: "coder",
  origin_message_id: null,
  target_message_id: null,
  prompt: "做事",
  mode: "wait",
  state: "running",
  result_summary: "",
  error: "",
  depth: 1,
  created_at: 1,
  updated_at: 1,
  completed_at: null,
  ...patch,
});

const team = [
  bot("coder", { name: "Coder", role: "工程" }),
  bot("master", { name: "主控", is_master: true, role: "主控中枢" }),
  bot("tester", { name: "Tester", role: "工程" }),
  bot("writer", { name: "Writer" }),
];

describe("buildOrgChart", () => {
  it("主控居中在最上面，其余按职责分组，未分组的排最后", () => {
    const chart = buildOrgChart(team, []);
    const master = chart.nodes.find((n) => n.botId === "master")!;
    expect(master.x).toBe(chart.width / 2);
    expect(chart.nodes.every((n) => n === master || n.y > master.y)).toBe(true);
    expect(chart.groups.map((g) => g.label)).toEqual(["工程", "未分组"]);
    expect(chart.groups[0]!.botIds).toEqual(["coder", "tester"]);
    // 同组挨着排，未分组的排在最后。
    const order = chart.nodes.filter((n) => !n.isMaster).map((n) => n.botId);
    expect(order).toEqual(["coder", "tester", "writer"]);
    expect(chart.nodes.find((n) => n.botId === "coder")!.group).toBe("工程");
    const writer = chart.nodes.find((n) => n.botId === "writer")!;
    expect(chart.height).toBeGreaterThan(writer.y);
  });

  it("节点互不重叠，人多时换行", () => {
    const many = [bot("m", { is_master: true }), ...Array.from({ length: 8 }, (_, i) => bot(`b${i}`))];
    const chart = buildOrgChart(many, []);
    const spots = new Set(chart.nodes.map((n) => `${n.x},${n.y}`));
    expect(spots.size).toBe(chart.nodes.length);
    const rows = new Set(chart.nodes.filter((n) => !n.isMaster).map((n) => n.y));
    expect(rows.size).toBe(Math.ceil(8 / ORG_COLUMNS));
  });

  it("坐标不随委派状态变化", () => {
    const idle = buildOrgChart(team, []);
    const busy = buildOrgChart(team, [handoff("h1"), handoff("h2", { to_bot_id: "tester" })]);
    expect(busy.nodes.map((n) => [n.botId, n.x, n.y])).toEqual(idle.nodes.map((n) => [n.botId, n.x, n.y]));
  });

  it("同一方向的委派合成一条线，计数在办与等待", () => {
    const chart = buildOrgChart(
      team,
      [
        handoff("h1", { created_at: 10 }),
        handoff("h2", { created_at: 20, state: "waiting" }),
        handoff("h3", { created_at: 30, state: "done" }),
        handoff("h4", { from_bot_id: "coder", to_bot_id: "tester", created_at: 25 }),
      ],
      "all",
    );
    const line = chart.edges.find((e) => e.id === "master>coder")!;
    expect(line.total).toBe(3);
    expect(line.open).toBe(2);
    expect(line.waiting).toBe(1);
    expect(line.lastState).toBe("done");
    expect(line.openSince).toBe(10);
    expect(line.handoffIds).toEqual(["h3", "h2", "h1"]);
    const master = chart.nodes.find((n) => n.botId === "master")!;
    expect(master.delegated).toBe(2);
    expect(chart.nodes.find((n) => n.botId === "tester")!.assigned).toBe(1);
  });

  it("只看进行中时，结束的委派不画线；不认识的 Bot 不画", () => {
    const list = [
      handoff("h1", { state: "done" }),
      handoff("h2", { to_bot_id: "ghost" }),
      handoff("h3", { to_bot_id: "tester" }),
    ];
    expect(visibleHandoffs(list, "active").map((h) => h.id)).toEqual(["h2", "h3"]);
    const chart = buildOrgChart(team, list, "active");
    expect(chart.edges.map((e) => e.id)).toEqual(["master>tester"]);
  });

  it("标签胶囊按中英文估宽", () => {
    expect(pillWidth("进行中 · 2 分")).toBeGreaterThan(pillWidth("done ×2"));
  });

  it("连线是从起点到终点的贝塞尔曲线，同一行向上拱起", () => {
    const chart = buildOrgChart(team, []);
    const [master, coder, tester] = ["master", "coder", "tester"].map(
      (id) => chart.nodes.find((n) => n.botId === id)!,
    );
    expect(edgePath(master!, coder!)).toMatch(/^M [\d.]+ [\d.]+ C /);
    const arc = edgePath(coder!, tester!);
    const startY = Number(arc.split(" ")[2]);
    expect(startY).toBeLessThan(coder!.y);
  });
});

describe("handoffTrees", () => {
  const list = [
    handoff("root", { created_at: 1, state: "waiting" }),
    handoff("c2", { parent_handoff_id: "root", root_id: "root", created_at: 3, state: "done" }),
    handoff("c1", { parent_handoff_id: "root", root_id: "root", created_at: 2 }),
    handoff("old", { created_at: 0, state: "done" }),
    handoff("orphan", { parent_handoff_id: "gone", root_id: "gone", created_at: 5, state: "failed" }),
  ];

  it("按父子拼成树：根新的在前，子节点按派的先后", () => {
    const trees = handoffTrees(list);
    expect(trees.map((t) => t.handoff.id)).toEqual(["orphan", "root", "old"]);
    expect(trees[1]!.children.map((c) => c.handoff.id)).toEqual(["c1", "c2"]);
  });

  it("只看进行中时留下还有没结束节点的树；可以只看包含某几件的树", () => {
    expect(handoffTrees(list, "active").map((t) => t.handoff.id)).toEqual(["root"]);
    expect(handoffTrees(list, "all", new Set(["c2"])).map((t) => t.handoff.id)).toEqual(["root"]);
  });
});

describe("formatElapsed", () => {
  it("秒、分、小时", () => {
    expect(formatElapsed(3_400)).toBe("3 秒");
    expect(formatElapsed(125_000)).toBe("2 分");
    expect(formatElapsed(3_900_000)).toBe("1 小时 5 分");
    expect(formatElapsed(7_200_000)).toBe("2 小时");
  });
});
