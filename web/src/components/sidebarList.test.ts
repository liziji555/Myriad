import { describe, expect, it } from "vitest";
import type { Bot } from "../api/types";
import { displayRole, previewText, shortTime } from "./Sidebar";

describe("左栏列表", () => {
  it("预览去掉 Markdown 记号，代码块写成 [代码]", () => {
    expect(previewText("**好了**\n- 第一条\n```ts\nconst a = 1;\n```\n看 [这里](http://x)")).toBe(
      "好了 - 第一条 [代码] 看 这里",
    );
  });

  it("时间：今天写时分，昨天写昨天，更早写月/日", () => {
    const now = new Date(2026, 11, 8, 18, 0).getTime();
    expect(shortTime(new Date(2026, 11, 8, 9, 5).getTime(), now)).toBe("09:05");
    expect(shortTime(new Date(2026, 11, 7, 23, 0).getTime(), now)).toBe("昨天");
    expect(shortTime(new Date(2026, 10, 3).getTime(), now)).toBe("11/3");
    expect(shortTime(new Date(2025, 0, 2).getTime(), now)).toBe("2025/1/2");
  });

  it("主 Bot 的旧默认职务显示成总管，别的原样", () => {
    const bot = { role: "主控中枢", is_master: true } as Bot;
    expect(displayRole(bot)).toBe("总管");
    expect(displayRole({ ...bot, role: "前端" })).toBe("前端");
    expect(displayRole({ ...bot, is_master: false })).toBe("主控中枢");
  });
});
