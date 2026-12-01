import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import { TaskActionBar, draftResumePlan } from "./TaskCards";
import type { TaskActions } from "../api/useWorkspace";
import type { Bot, Task } from "../api/types";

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
