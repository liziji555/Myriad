import { describe, expect, it } from "vitest";
import { isLightHex, nextTheme, parseCustomTheme, parseTheme } from "./theme";

describe("parseTheme", () => {
  it("认得 2.0 四种主题与旧版 light/dark 兼容写法", () => {
    expect(parseTheme("system")).toBe("system");
    expect(parseTheme("obsidian")).toBe("obsidian");
    expect(parseTheme("paper")).toBe("paper");
    expect(parseTheme("slate")).toBe("slate");
    expect(parseTheme("dark")).toBe("obsidian");
    expect(parseTheme("light")).toBe("paper");
  });
  it("没存过、存的不认识时跟着系统", () => {
    expect(parseTheme(null)).toBe("system");
    expect(parseTheme("")).toBe("system");
    expect(parseTheme("blue")).toBe("system");
  });
});

describe("nextTheme", () => {
  it("四种主题轮换一圈回到原处", () => {
    expect(nextTheme("system")).toBe("obsidian");
    expect(nextTheme("obsidian")).toBe("paper");
    expect(nextTheme("paper")).toBe("slate");
    expect(nextTheme("slate")).toBe("system");
  });
});

describe("双色 DIY 主题派生", () => {
  it("合法十六进制颜色被保留，非法值被忽略", () => {
    expect(parseCustomTheme('{"bg":"#101218","accent":"#14B8A6"}')).toEqual({
      bg: "#101218",
      accent: "#14b8a6",
    });
    expect(parseCustomTheme('{"bg":"red","accent":"#xyz"}')).toEqual({});
    expect(parseCustomTheme("not-json")).toEqual({});
  });
  it("根据底色亮度正确判定前景文字明暗", () => {
    expect(isLightHex("#faf9f7")).toBe(true);
    expect(isLightHex("#0c0c0e")).toBe(false);
    expect(isLightHex("#11151c")).toBe(false);
  });
});
