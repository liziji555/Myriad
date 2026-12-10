import { describe, expect, it } from "vitest";
import { delegateTarget, harnessChoices, withDelegate } from "./harnessPick";
import type { Bot, HarnessProbe } from "./types";

const probe = (harness: HarnessProbe["harness"], available: boolean, version: string | null = null): HarnessProbe => ({
  harness,
  program: harness,
  label: { claude_code: "Claude Code", codex: "Codex", open_code: "OpenCode", acp: "Cursor Agent (ACP)" }[harness as string] ?? harness,
  available,
  path: null,
  version,
});

const bot = (id: string, name: string, harness: Bot["harness"], extra: Partial<Bot> = {}): Bot =>
  ({ id, name, harness, enabled: true, is_master: false, ...extra }) as Bot;

describe("harnessChoices", () => {
  it("puts installed harnesses first, shows versions and skips ACP", () => {
    const choices = harnessChoices([
      probe("claude_code", false),
      probe("codex", true, "0.41.0"),
      probe("acp", true),
      probe("open_code", true),
    ]);
    expect(choices.map((c) => [c.harness, c.available, c.note])).toEqual([
      ["codex", true, "0.41.0"],
      ["open_code", true, "已安装"],
      ["claude_code", false, "本机没装 claude_code"],
    ]);
  });
});

describe("delegateTarget", () => {
  const master = bot("m", "主Bot", "builtin", { is_master: true });

  it("uses a room member that already runs the harness", () => {
    const codex = bot("c", "小码", "codex");
    expect(delegateTarget("codex", "Codex", [master, codex], [master, codex])).toEqual({ kind: "member", bot: codex });
  });

  it("invites a team bot that is not in the room, skipping disabled ones", () => {
    const off = bot("x", "旧Codex", "codex", { enabled: false });
    const codex = bot("c", "Codex", "codex");
    expect(delegateTarget("codex", "Codex", [master], [master, off, codex])).toEqual({ kind: "invite", bot: codex });
  });

  it("creates a bot with a mention-friendly unique name", () => {
    const clash = bot("o", "claudecode", "builtin");
    expect(delegateTarget("claude_code", "Claude Code", [master], [master, clash])).toEqual({
      kind: "create",
      name: "ClaudeCode2",
    });
  });
});

describe("withDelegate", () => {
  it("puts the mention first and swaps an earlier delegate instead of adding a second", () => {
    expect(withDelegate("", "Codex", ["Codex"])).toBe("@Codex ");
    expect(withDelegate("修一下登录", "Codex", ["Codex"])).toBe("@Codex 修一下登录");
    expect(withDelegate("@ClaudeCode 修一下登录", "Codex", ["ClaudeCode", "Codex"])).toBe("@Codex 修一下登录");
    expect(withDelegate("@小美 看看", "Codex", ["ClaudeCode", "Codex"])).toBe("@Codex @小美 看看");
  });

  it("keeps line breaks, indentation and code blocks as they were", () => {
    const code = "```\n  fn main() {}\n```";
    expect(withDelegate(code, "Codex", ["Codex"])).toBe(`@Codex\n${code}`);
    expect(withDelegate(`@ClaudeCode\n${code}`, "Codex", ["ClaudeCode", "Codex"])).toBe(`@Codex\n${code}`);
    expect(withDelegate(`@ClaudeCode 看看\n${code}`, "Codex", ["ClaudeCode"])).toBe(`@Codex 看看\n${code}`);
  });
});
