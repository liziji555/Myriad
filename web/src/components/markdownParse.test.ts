import { describe, expect, it } from "vitest";
import { parseInline, parseMarkdown, safeHref } from "./markdownParse";

describe("parseInline", () => {
  it("反引号是代码，里面的星号不算强调", () => {
    expect(parseInline("用 `a*b*c` 和 **粗体**")).toEqual([
      { kind: "text", text: "用 " },
      { kind: "code", text: "a*b*c" },
      { kind: "text", text: " 和 " },
      { kind: "strong", children: [{ kind: "text", text: "粗体" }] },
    ]);
  });

  it("没闭合的记号按原样显示（流式输出到一半）", () => {
    expect(parseInline("写到 `一半 和 **一半")).toEqual([
      { kind: "text", text: "写到 `一半 和 **一半" },
    ]);
  });

  it("snake_case 和乘号不算强调", () => {
    expect(parseInline("sa_tool_name 2 * 3 * 4")).toEqual([
      { kind: "text", text: "sa_tool_name 2 * 3 * 4" },
    ]);
  });

  it("链接只放行 http、https、mailto", () => {
    expect(safeHref("javascript:alert(1)")).toBeNull();
    expect(parseInline("[x](javascript:alert(1))")).toEqual([
      { kind: "text", text: "[x](javascript:alert(1))" },
    ]);
    expect(parseInline("[PR](https://a.b/c) 见 https://x.y/z。")).toEqual([
      { kind: "link", href: "https://a.b/c", children: [{ kind: "text", text: "PR" }] },
      { kind: "text", text: " 见 " },
      { kind: "link", href: "https://x.y/z", children: [{ kind: "text", text: "https://x.y/z" }] },
      { kind: "text", text: "。" },
    ]);
  });
});

describe("parseMarkdown", () => {
  it("标题、列表、代码块、表格", () => {
    const blocks = parseMarkdown(
      [
        "## 结果",
        "",
        "1. 第一",
        "2. 第二",
        "   - 子项",
        "",
        "```rust",
        "fn main() {}",
        "```",
        "",
        "| 名字 | 数 |",
        "|---|--:|",
        "| a | 1 |",
      ].join("\n"),
    );
    expect(blocks.map((block) => block.kind)).toEqual(["heading", "list", "code", "table"]);
    const list = blocks[1];
    if (list?.kind !== "list") throw new Error("不是列表");
    expect(list.ordered).toBe(true);
    expect(list.items).toHaveLength(2);
    expect(list.items[1]!.blocks.map((block) => block.kind)).toEqual(["paragraph", "list"]);
    expect(blocks[2]).toEqual({ kind: "code", lang: "rust", text: "fn main() {}" });
    const table = blocks[3];
    if (table?.kind !== "table") throw new Error("不是表格");
    expect(table.align).toEqual([null, "right"]);
    expect(table.rows).toHaveLength(1);
  });

  it("没写完的代码块算到末尾，里面的内容不解析", () => {
    expect(parseMarkdown("```\n# 不是标题\n**x**")).toEqual([
      { kind: "code", lang: "", text: "# 不是标题\n**x**" },
    ]);
  });

  it("段落里的换行保留", () => {
    expect(parseMarkdown("第一行\n第二行")).toEqual([
      {
        kind: "paragraph",
        inlines: [
          { kind: "text", text: "第一行" },
          { kind: "break" },
          { kind: "text", text: "第二行" },
        ],
      },
    ]);
  });

  it("任务列表和引用", () => {
    const blocks = parseMarkdown("- [x] 做完\n- [ ] 没做\n\n> 引用");
    const list = blocks[0];
    if (list?.kind !== "list") throw new Error("不是列表");
    expect(list.items.map((item) => item.checked)).toEqual([true, false]);
    expect(blocks[1]?.kind).toBe("quote");
  });

  it("表格后面紧跟的列表不算表格行", () => {
    const blocks = parseMarkdown("| a | b |\n|---|---|\n| 1 | 2 |\n- 用 `x | y` 这种写法");
    expect(blocks.map((block) => block.kind)).toEqual(["table", "list"]);
  });

  it("缩进的代码块去掉围栏的缩进", () => {
    expect(parseMarkdown("  ```py\n  if x:\n      y()\n  ```")).toEqual([
      { kind: "code", lang: "py", text: "if x:\n    y()" },
    ]);
  });
});

describe("链接", () => {
  it("地址里成对的括号保留", () => {
    expect(parseInline("[锈](https://en.wikipedia.org/wiki/Rust_(language))。")).toEqual([
      {
        kind: "link",
        href: "https://en.wikipedia.org/wiki/Rust_(language)",
        children: [{ kind: "text", text: "锈" }],
      },
      { kind: "text", text: "。" },
    ]);
  });

  it("文字本身是网址时只有一个链接，指向括号里的地址", () => {
    expect(parseInline("[https://a.b](https://c.d)")).toEqual([
      { kind: "link", href: "https://c.d", children: [{ kind: "text", text: "https://a.b" }] },
    ]);
  });
});
