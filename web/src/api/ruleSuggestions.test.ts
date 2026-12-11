import { describe, expect, it } from "vitest";
import { offered, ruleBar } from "./ruleSuggestions";

describe("ruleBar", () => {
  it("记住、撤销、再记住", () => {
    const saving = ruleBar(offered, { type: "save" });
    expect(saving).toEqual({ phase: "saving" });
    // 存的时候再点一次不会重复发请求。
    expect(ruleBar(saving, { type: "save" })).toBe(saving);
    const saved = ruleBar(saving, { type: "saved", id: "exp_1" });
    expect(saved).toEqual({ phase: "saved", id: "exp_1" });
    const undoing = ruleBar(saved, { type: "undo" });
    expect(undoing).toEqual({ phase: "undoing", id: "exp_1" });
    expect(ruleBar(undoing, { type: "undone" })).toEqual(offered);
  });

  it("忽略后就不显示了，存过的不能忽略", () => {
    expect(ruleBar(offered, { type: "ignore" })).toEqual({ phase: "ignored" });
    const saved = ruleBar(ruleBar(offered, { type: "save" }), {
      type: "saved",
      id: "exp_1",
    });
    expect(ruleBar(saved, { type: "ignore" })).toBe(saved);
  });

  it("存不成、撤不掉时留在原处并写明原因", () => {
    const failed = ruleBar(ruleBar(offered, { type: "save" }), {
      type: "failed",
      error: "连不上",
    });
    expect(failed).toEqual({ phase: "offered", error: "连不上" });
    expect(ruleBar(failed, { type: "save" })).toEqual({ phase: "saving" });
    const saved = ruleBar(ruleBar(offered, { type: "save" }), {
      type: "saved",
      id: "exp_1",
    });
    const stuck = ruleBar(ruleBar(saved, { type: "undo" }), {
      type: "failed",
      error: "没了",
    });
    expect(stuck).toEqual({ phase: "saved", id: "exp_1", error: "没了" });
  });
});
