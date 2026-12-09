import { describe, expect, it } from "vitest";
import { linkReason, memoryLabel, sortLinks } from "./memoryLinks";
import type { MemoryLink } from "./types";

const DAY = 86_400_000;

function link(patch: Partial<MemoryLink>): MemoryLink {
  return { a: "shared/a.md", b: "shared/b.md", count: 1, weight: 1, last_at: 0, recommended: false, ...patch };
}

describe("memory links", () => {
  it("names shared and private notes", () => {
    const names = (id: string) => (id === "bot_1" ? "Butler" : undefined);
    expect(memoryLabel("shared/dir/a.md", names)).toBe("共享 · dir/a.md");
    expect(memoryLabel("bot:bot_1/x.md", names)).toBe("Butler · x.md");
    expect(memoryLabel("bot:gone/x.md", names)).toBe("gone · x.md");
  });

  it("explains each link", () => {
    expect(linkReason(link({ count: 3, weight: 2.4, last_at: 0, recommended: true }), 2 * DAY + 5)).toBe(
      "一起读过 3 次，最近一次2 天前，分量 2.40：读一篇时会递上另一篇",
    );
    expect(linkReason(link({ last_at: 10 }), 20)).toContain("今天");
    expect(linkReason(link({}), 0)).toContain("暂不推荐");
  });

  it("puts recommended, heavier links first", () => {
    const sorted = sortLinks([
      link({ a: "x", weight: 3 }),
      link({ a: "y", weight: 1.6, recommended: true }),
      link({ a: "z", weight: 2, recommended: true }),
    ]);
    expect(sorted.map((l) => l.a)).toEqual(["z", "y", "x"]);
  });
});
