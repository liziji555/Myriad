import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import {
  ResultCardView,
  TaskActionBar,
  draftResumePlan,
  formatResultCost,
  formatResultDuration,
  resolveResultFileDiff,
} from "./TaskCards";
import type { TaskActions } from "../api/useWorkspace";
import type { Bot, ResultCard, Task } from "../api/types";

const sampleBot = (id: string, name: string): Bot => ({
  id,
  name,
  kind: "assistant",
  tier: "strong",
  persona: "",
  enabled: true,
  created_at: 1,
  harness: "builtin",
  harness_command: "",
  is_master: false,
  role: "后端",
  avatar_shape: "",
  avatar_color: "",
  avatar_image: "",
});

const sampleDraft = (patch: Partial<Task> = {}): Task => ({
  id: "task_draft",
  room_id: "room_1",
  title: "迁移数据表",
  scope: "确认目标表后执行迁移",
  acceptance: "",
  owner_bot_id: null,
  state: "draft",
  note: "",
  created_by: { kind: "user" },
  workdir: null,
  branch: null,
  artifacts: [],
  rev: 1,
  created_at: 1,
  updated_at: 1,
  ...patch,
});

const stubActions = (): TaskActions => ({
  create: vi.fn(async () => sampleDraft()),
  accept: vi.fn(async () => {}),
  reject: vi.fn(async () => {}),
  resume: vi.fn(async () => {}),
  stop: vi.fn(async () => {}),
  cancel: vi.fn(async () => {}),
  loadRuns: vi.fn(async () => {}),
  loadPlan: vi.fn(async () => ({ task_id: "task_draft", current: null, revisions: [] })),
});

describe("TaskActionBar draft questions", () => {
  it("renders both owner picker and answer input for questioned unassigned drafts", () => {
    const task = sampleDraft({ note: "迁哪张表？" });
    const html = renderToStaticMarkup(
      createElement(TaskActionBar, {
        task,
        actions: stubActions(),
        members: [sampleBot("bot_1", "后端")],
      }),
    );
    expect(html).toContain("负责的 Bot");
    expect(html).toContain("后端");
    expect(html).toContain("写下你的回答");
    expect(html).toContain("回答并开工");
  });

  it("keeps answer optional for ordinary drafts without a pending question", async () => {
    const task = sampleDraft({ note: "" });
    const html = renderToStaticMarkup(
      createElement(TaskActionBar, {
        task,
        actions: stubActions(),
        members: [sampleBot("bot_1", "后端")],
      }),
    );
    expect(html).toContain("负责的 Bot");
    expect(html).not.toContain("写下你的回答");
    expect(html).toContain("开工");

    const actions = stubActions();
    const plan = draftResumePlan(task, "", "bot_1");
    expect(plan.hasQuestion).toBe(false);
    expect(plan.canSubmit).toBe(true);
    await plan.submit(actions);
    expect(actions.resume).toHaveBeenCalledWith("task_draft", "", "bot_1");
  });

  it("submits both selected owner and answer together for questioned drafts", async () => {
    const task = sampleDraft({ note: "迁哪张表？" });
    const actions = stubActions();

    // 没填回答前不能开工
    const missingAnswer = draftResumePlan(task, "   ", "bot_1");
    expect(missingAnswer.hasQuestion).toBe(true);
    expect(missingAnswer.canSubmit).toBe(false);

    // 没选负责人前不能开工
    const missingOwner = draftResumePlan(task, "users", "");
    expect(missingOwner.canSubmit).toBe(false);

    // 同时选负责人和填回答后，一次 resume 同时送达
    const ready = draftResumePlan(task, "users", "bot_1");
    expect(ready.canSubmit).toBe(true);
    await ready.submit(actions);
    expect(actions.resume).toHaveBeenCalledWith("task_draft", "users", "bot_1");
  });
});

describe("ResultCardView", () => {
  const sampleCard = (): ResultCard => ({
    conclusion: "已补齐结果卡字段并接入 Diff 查看接口",
    files: [
      { path: "crates/sa-engine/src/result_card.rs", change: "新增" },
      { path: "web/src/components/TaskCards.tsx", change: "修改" },
    ],
    checks: [
      {
        command: "cargo test -p sa-engine",
        passed: 18,
        failed: 0,
        status: "passed",
        detail: "18 passed; 0 failed",
      },
      {
        command: "cargo clippy",
        status: "passed",
        detail: "步骤客观验收通过",
      },
    ],
    cost: 0.42,
    currency: "CNY",
    duration_ms: 95_000,
    node_count: 3,
    retry_count: 1,
    estimate_comparison: {
      estimated_cost: 0.8,
      actual_cost: 0.42,
      estimated_minutes: 5,
      actual_seconds: 95,
      summary: "花费实际 0.42 / 预计 0.80 CNY（低于预估）；耗时实际 1 分 35 秒 / 预计 5 分钟（按时完成）",
    },
    branch: "sa/task-result-card",
    pr_url: undefined,
    workdir: "/tmp/task-workdir",
  });

  it("renders all required P1-6 fields and all five action buttons", () => {
    const task = sampleDraft({
      id: "task_rev",
      state: "review",
      owner_bot_id: "bot_1",
      title: "实现结构化结果卡",
    });
    const html = renderToStaticMarkup(
      createElement(ResultCardView, {
        card: sampleCard(),
        task,
        taskId: task.id,
        detailContent: "已补齐结果卡字段并接入 Diff 查看接口\n\n详细变更见文件列表。",
        latest: true,
        actions: stubActions(),
        onShowTask: vi.fn(),
        onPrefill: vi.fn(),
      }),
    );

    expect(html).toContain("已补齐结果卡字段并接入 Diff 查看接口");
    expect(html).toContain("crates/sa-engine/src/result_card.rs");
    expect(html).toContain("web/src/components/TaskCards.tsx");
    expect(html).toContain("cargo test -p sa-engine");
    expect(html).toContain("通过 18 / 失败 0");
    expect(html).toContain("cargo clippy");
    expect(html).toContain("未记录用例数");
    expect(html).toContain("¥0.42");
    expect(html).toContain("1 分 35 秒");
    expect(html).toContain("3 个");
    expect(html).toContain("1 次");
    expect(html).toContain("花费实际 0.42 / 预计 0.80 CNY");
    expect(html).toContain("sa/task-result-card");
    // 01 §6 规定的五个按钮 + 待验收主按钮
    expect(html).toContain("验收通过");
    expect(html).toContain("打开结果");
    expect(html).toContain("看修改");
    expect(html).toContain("继续改");
    expect(html).toContain("开分支/PR");
    expect(html).toContain("退回");
  });

  it("formats cost and duration cleanly across units", () => {
    expect(formatResultCost(0.42, "CNY")).toBe("¥0.42");
    expect(formatResultCost(1.5, "USD")).toBe("$1.50");
    expect(formatResultCost(0.0025, "CNY")).toBe("¥0.0025");
    expect(formatResultDuration(12_400)).toBe("12 秒");
    expect(formatResultDuration(120_000)).toBe("2 分钟");
    expect(formatResultDuration(95_000)).toBe("1 分 35 秒");
  });

  it("resolves saved diff safely for inherited object property names like constructor", () => {
    const savedPatch = {
      path: "constructor",
      binary: false,
      truncated: false,
      patch: "@@ -0,0 +1 @@\n+hello\n",
    };
    const card: ResultCard = {
      ...sampleCard(),
      files: [{ path: "constructor", change: "新增", diff: savedPatch }],
    };
    const emptyCache = new Map<string, typeof savedPatch>();
    expect(resolveResultFileDiff(card, emptyCache, "constructor")).toEqual(savedPatch);
    expect(resolveResultFileDiff(card, emptyCache, "toString")).toBeUndefined();
  });
});
