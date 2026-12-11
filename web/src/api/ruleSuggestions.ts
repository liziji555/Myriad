import type { ExperienceId } from "./types";

/** 「记住这条规矩」那一行现在的样子。 */
export type RuleBar =
  | { readonly phase: "offered"; readonly error?: string }
  | { readonly phase: "saving" }
  | {
      readonly phase: "saved";
      readonly id: ExperienceId;
      readonly error?: string;
    }
  | { readonly phase: "undoing"; readonly id: ExperienceId }
  | { readonly phase: "ignored" };

export type RuleAction =
  | { readonly type: "save" }
  | { readonly type: "saved"; readonly id: ExperienceId }
  | { readonly type: "ignore" }
  | { readonly type: "undo" }
  | { readonly type: "undone" }
  | { readonly type: "failed"; readonly error: string };

export const offered: RuleBar = { phase: "offered" };

/** 点了按钮、请求回来之后这一行怎么变。存不成、撤不掉时停在原处并写明原因，可以再点一次。 */
export function ruleBar(bar: RuleBar, action: RuleAction): RuleBar {
  switch (action.type) {
    case "save":
      return bar.phase === "offered" ? { phase: "saving" } : bar;
    case "saved":
      return bar.phase === "saving" ? { phase: "saved", id: action.id } : bar;
    case "ignore":
      return bar.phase === "offered" ? { phase: "ignored" } : bar;
    case "undo":
      return bar.phase === "saved" ? { phase: "undoing", id: bar.id } : bar;
    case "undone":
      // 撤销了就回到没记住的样子，想要可以再记一次。
      return bar.phase === "undoing" ? offered : bar;
    case "failed":
      if (bar.phase === "saving")
        return { phase: "offered", error: action.error };
      if (bar.phase === "undoing")
        return { phase: "saved", id: bar.id, error: action.error };
      return bar;
  }
}
