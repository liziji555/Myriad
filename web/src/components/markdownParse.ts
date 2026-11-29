/** Bot 回复用的 Markdown 子集：解析成块和行内片段，由 `Markdown.tsx` 画成 React 节点（不经过 HTML 字符串）。 */

export type Inline =
  | { kind: "text"; text: string }
  | { kind: "code"; text: string }
  | { kind: "strong" | "em" | "del"; children: Inline[] }
  | { kind: "link"; href: string; children: Inline[] }
  | { kind: "break" };

export interface ListItem {
  /** 任务列表的勾选状态；普通列表项是 null。 */
  checked: boolean | null;
  blocks: Block[];
}

export type Align = "left" | "center" | "right" | null;

export type Block =
  | { kind: "paragraph"; inlines: Inline[] }
  | { kind: "heading"; level: number; inlines: Inline[] }
  | { kind: "code"; lang: string; text: string }
  | { kind: "quote"; blocks: Block[] }
  | { kind: "list"; ordered: boolean; start: number; items: ListItem[] }
  | { kind: "table"; align: Align[]; head: Inline[][]; rows: Inline[][][] }
  | { kind: "rule" };

const FENCE = /^ {0,3}(`{3,}|~{3,})\s*([^\s`]*)[^`]*$/;
const HEADING = /^ {0,3}(#{1,6})\s+(.*?)\s*#*\s*$/;
const RULE = /^ {0,3}([-*_])(?:\s*\1){2,}\s*$/;
const BULLET = /^( {0,3})([-*+])\s+(.*)$/;
const ORDERED = /^( {0,3})(\d{1,9})[.)]\s+(.*)$/;
const QUOTE = /^ {0,3}>\s?(.*)$/;
const TABLE_SEP = /^ {0,3}\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;

/** 只放行这几种链接，其余（比如 `javascript:`）当普通文字。 */
export function safeHref(href: string): string | null {
  const value = href.trim();
  return /^(https?:\/\/|mailto:)/i.test(value) ? value : null;
}

function splitRow(line: string): string[] {
  let row = line.trim();
  if (row.startsWith("|")) row = row.slice(1);
  if (row.endsWith("|") && !row.endsWith("\\|")) row = row.slice(0, -1);
  const cells: string[] = [];
  let cell = "";
  let inCode = false;
  for (let i = 0; i < row.length; i += 1) {
    const ch = row[i]!;
    if (ch === "\\" && row[i + 1] === "|") {
      cell += "|";
      i += 1;
    } else if (ch === "`") {
      inCode = !inCode;
      cell += ch;
    } else if (ch === "|" && !inCode) {
      cells.push(cell.trim());
      cell = "";
    } else {
      cell += ch;
    }
  }
  cells.push(cell.trim());
  return cells;
}

function startsBlock(line: string): boolean {
  return (
    FENCE.test(line) ||
    HEADING.test(line) ||
    RULE.test(line) ||
    BULLET.test(line) ||
    ORDERED.test(line) ||
    QUOTE.test(line)
  );
}

export function parseMarkdown(source: string): Block[] {
  return parseLines(source.replace(/\r\n?/g, "\n").split("\n"));
}

function parseLines(lines: string[]): Block[] {
  const blocks: Block[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i]!;
    if (line.trim() === "") {
      i += 1;
      continue;
    }
    const fence = FENCE.exec(line);
    if (fence) {
      const marker = fence[1]!;
      // 围栏自己缩进了几格（比如在列表项里），代码每行就去掉几格。
      const indent = /^ */.exec(line)![0].length;
      const body: string[] = [];
      i += 1;
      // 没写完的代码块（还在流式输出）一直算到末尾。
      while (i < lines.length) {
        const current = lines[i]!;
        const close = /^ {0,3}(`{3,}|~{3,})\s*$/.exec(current);
        if (close && close[1]![0] === marker[0] && close[1]!.length >= marker.length) break;
        body.push(current.slice(Math.min(indent, /^ */.exec(current)![0].length)));
        i += 1;
      }
      i += 1;
      blocks.push({ kind: "code", lang: fence[2] ?? "", text: body.join("\n") });
      continue;
    }
    const heading = HEADING.exec(line);
    if (heading) {
      blocks.push({
        kind: "heading",
        level: heading[1]!.length,
        inlines: parseInline(heading[2]!),
      });
      i += 1;
      continue;
    }
    if (RULE.test(line)) {
      blocks.push({ kind: "rule" });
      i += 1;
      continue;
    }
    if (QUOTE.test(line)) {
      const inner: string[] = [];
      while (i < lines.length) {
        const match = QUOTE.exec(lines[i]!);
        if (!match) break;
        inner.push(match[1]!);
        i += 1;
      }
      blocks.push({ kind: "quote", blocks: parseLines(inner) });
      continue;
    }
    const first = BULLET.exec(line) ?? ORDERED.exec(line);
    if (first) {
      const ordered = !BULLET.test(line);
      const pattern = ordered ? ORDERED : BULLET;
      const items: ListItem[] = [];
      const start = ordered ? Number(first[2]) : 1;
      while (i < lines.length) {
        const match = pattern.exec(lines[i]!);
        if (!match) break;
        const indent = match[1]!.length + match[2]!.length + (ordered ? 2 : 1);
        const body = [match[3]!];
        i += 1;
        while (i < lines.length) {
          const next = lines[i]!;
          if (next.trim() === "") {
            // 空行之后还缩进着的内容仍属于这一项。
            const after = lines[i + 1];
            if (after !== undefined && /^\s{2,}\S/.test(after)) {
              body.push("");
              i += 1;
              continue;
            }
            break;
          }
          const lead = /^\s*/.exec(next)![0].length;
          if (lead >= 2) {
            body.push(next.slice(Math.min(lead, indent)));
          } else if (startsBlock(next) || TABLE_SEP.test(next)) {
            break;
          } else {
            body.push(next);
          }
          i += 1;
        }
        const task = /^\[([ xX])\]\s+/.exec(body[0]!);
        if (task) body[0] = body[0]!.slice(task[0].length);
        items.push({
          checked: task ? task[1] !== " " : null,
          blocks: parseLines(body),
        });
        while (i < lines.length && lines[i]!.trim() === "") {
          const after = lines[i + 1];
          if (after !== undefined && pattern.test(after)) i += 1;
          else break;
        }
      }
      blocks.push({ kind: "list", ordered, start, items });
      continue;
    }
    const next = lines[i + 1];
    if (line.includes("|") && next !== undefined && TABLE_SEP.test(next) && next.includes("-")) {
      const head = splitRow(line);
      const seps = splitRow(next);
      if (head.length === seps.length) {
        const align = seps.map<Align>((cell) => {
          const left = cell.startsWith(":");
          const right = cell.endsWith(":");
          return left && right ? "center" : right ? "right" : left ? "left" : null;
        });
        const rows: Inline[][][] = [];
        i += 2;
        while (
          i < lines.length &&
          lines[i]!.trim() !== "" &&
          lines[i]!.includes("|") &&
          !startsBlock(lines[i]!)
        ) {
          const cells = splitRow(lines[i]!);
          rows.push(head.map((_, column) => parseInline(cells[column] ?? "")));
          i += 1;
        }
        blocks.push({ kind: "table", align, head: head.map((cell) => parseInline(cell)), rows });
        continue;
      }
    }
    const text = [line];
    i += 1;
    while (i < lines.length) {
      const current = lines[i]!;
      if (current.trim() === "" || startsBlock(current)) break;
      const following = lines[i + 1];
      if (current.includes("|") && following !== undefined && TABLE_SEP.test(following)) break;
      text.push(current);
      i += 1;
    }
    blocks.push({ kind: "paragraph", inlines: parseInline(text.join("\n")) });
  }
  return blocks;
}

const WORD = /[\p{L}\p{N}]/u;

export function parseInline(source: string, inLink = false): Inline[] {
  const out: Inline[] = [];
  let text = "";
  const flush = () => {
    if (text !== "") out.push({ kind: "text", text });
    text = "";
  };
  let i = 0;
  while (i < source.length) {
    const ch = source[i]!;
    if (ch === "\\" && i + 1 < source.length && /[\\`*_{}[\]()#+\-.!|~>]/.test(source[i + 1]!)) {
      text += source[i + 1]!;
      i += 2;
      continue;
    }
    if (ch === "\n") {
      flush();
      out.push({ kind: "break" });
      i += 1;
      continue;
    }
    if (ch === "`") {
      let run = 1;
      while (source[i + run] === "`") run += 1;
      const fence = "`".repeat(run);
      let end = source.indexOf(fence, i + run);
      while (end >= 0 && source[end + run] === "`") {
        let skip = end;
        while (source[skip] === "`") skip += 1;
        end = source.indexOf(fence, skip);
      }
      if (end >= 0) {
        flush();
        let code = source.slice(i + run, end).replace(/\n/g, " ");
        if (code.length > 2 && code.startsWith(" ") && code.endsWith(" ")) code = code.slice(1, -1);
        out.push({ kind: "code", text: code });
        i = end + run;
        continue;
      }
      text += fence;
      i += run;
      continue;
    }
    if (ch === "[" && !inLink) {
      const close = matchBracket(source, i);
      if (close > 0 && source[close + 1] === "(") {
        const end = matchParen(source, close + 1);
        if (end > 0) {
          const href = safeHref(source.slice(close + 2, end).split(/\s+/)[0] ?? "");
          if (href) {
            flush();
            out.push({ kind: "link", href, children: parseInline(source.slice(i + 1, close), true) });
            i = end + 1;
            continue;
          }
        }
      }
    }
    if (!inLink && ch === "h" && /^https?:\/\//.test(source.slice(i, i + 8)) && !WORD.test(source[i - 1] ?? "")) {
      const match = /^https?:\/\/[^\s<>"'`，。；、！？）】》]+/.exec(source.slice(i));
      if (match) {
        const href = match[0].replace(/[.,;:!?)\]*_~]+$/, "");
        flush();
        out.push({ kind: "link", href, children: [{ kind: "text", text: href }] });
        i += href.length;
        continue;
      }
    }
    if (ch === "*" || ch === "_" || ch === "~") {
      let run = 1;
      while (source[i + run] === ch) run += 1;
      const size = ch === "~" ? 2 : Math.min(run, 2);
      const before = source[i - 1] ?? "";
      const after = source[i + size] ?? "";
      // `_` 夹在词中间（snake_case）不算强调。
      const opens =
        run >= size && after !== "" && !/\s/.test(after) && !(ch === "_" && WORD.test(before));
      if (opens) {
        const marker = ch.repeat(size);
        let end = source.indexOf(marker, i + size);
        while (end >= 0) {
          const prev = source[end - 1]!;
          const follow = source[end + size] ?? "";
          const escaped = prev === "\\";
          const ok =
            !/\s/.test(prev) &&
            !escaped &&
            !(ch === "_" && WORD.test(follow)) &&
            !(size === 1 && (source[end + 1] === ch || prev === ch));
          if (ok) break;
          end = source.indexOf(marker, end + 1);
        }
        const inner = end >= 0 ? source.slice(i + size, end) : "";
        if (end >= 0 && inner !== "" && !inner.includes("\n\n")) {
          flush();
          out.push({
            kind: ch === "~" ? "del" : size === 2 ? "strong" : "em",
            children: parseInline(inner, inLink),
          });
          i = end + size;
          continue;
        }
      }
      text += ch.repeat(run);
      i += run;
      continue;
    }
    text += ch;
    i += 1;
  }
  flush();
  return out;
}

/** 链接地址的右括号：地址里成对的括号（维基百科那种）算在地址里。 */
function matchParen(source: string, open: number): number {
  let depth = 0;
  for (let i = open; i < source.length; i += 1) {
    const ch = source[i]!;
    if (ch === "\\") i += 1;
    else if (ch === "(") depth += 1;
    else if (ch === ")") {
      depth -= 1;
      if (depth === 0) return i;
    } else if (ch === "\n") return -1;
  }
  return -1;
}

function matchBracket(source: string, open: number): number {
  let depth = 0;
  for (let i = open; i < source.length; i += 1) {
    const ch = source[i]!;
    if (ch === "\\") i += 1;
    else if (ch === "[") depth += 1;
    else if (ch === "]") {
      depth -= 1;
      if (depth === 0) return i;
    } else if (ch === "\n" && source[i + 1] === "\n") return -1;
  }
  return -1;
}
