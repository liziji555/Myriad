import { Fragment, useMemo, useState, type ReactNode } from "react";
import { Check, Copy } from "lucide-react";
import { parseMarkdown, type Block, type Inline } from "./markdownParse";
import { splitMentions } from "./mentions";

function renderInlines(inlines: Inline[], mentions: readonly string[]): ReactNode {
  return inlines.map((inline, index) => {
    switch (inline.kind) {
      case "text":
        return (
          <Fragment key={index}>
            {splitMentions(inline.text, mentions).map((piece, at) =>
              piece.mention ? (
                <span
                  key={at}
                  className="rounded-md bg-primary/12 px-1 py-0.5 font-medium text-primary"
                >
                  {piece.text}
                </span>
              ) : (
                piece.text
              ),
            )}
          </Fragment>
        );
      case "code":
        return (
          <code
            key={index}
            className="rounded-md bg-muted px-1.5 py-0.5 font-mono text-[12.5px] text-foreground"
          >
            {inline.text}
          </code>
        );
      case "break":
        return <br key={index} />;
      case "link":
        return (
          <a
            key={index}
            href={inline.href}
            target="_blank"
            rel="noreferrer noopener"
            className="text-primary underline decoration-primary/40 underline-offset-2 hover:decoration-primary"
          >
            {renderInlines(inline.children, mentions)}
          </a>
        );
      case "strong":
        return (
          <strong key={index} className="font-semibold text-foreground">
            {renderInlines(inline.children, mentions)}
          </strong>
        );
      case "em":
        return <em key={index}>{renderInlines(inline.children, mentions)}</em>;
      case "del":
        return (
          <del key={index} className="opacity-65">
            {renderInlines(inline.children, mentions)}
          </del>
        );
    }
  });
}

function CodeBlock({ lang, text, tail }: { lang: string; text: string; tail?: ReactNode }) {
  const [copied, setCopied] = useState(false);

  const copy = () => {
    void navigator.clipboard?.writeText(text).then(() => {
      setCopied(true);
      setTimeout(() => setCopied(false), 1600);
    });
  };

  return (
    <div className="my-2.5 overflow-hidden rounded-xl border border-border bg-muted/55">
      <div className="flex items-center justify-between border-b border-border/70 bg-muted/70 px-3.5 py-1.5 text-[11px] text-muted-foreground">
        <span className="font-mono uppercase tracking-wide">{lang || "code"}</span>
        <button
          type="button"
          onClick={copy}
          className="inline-flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[11px] text-muted-foreground transition-colors hover:bg-accent hover:text-foreground cursor-pointer"
        >
          {copied ? <Check className="h-3 w-3 text-emerald-500" /> : <Copy className="h-3 w-3" />}
          {copied ? "已复制" : "复制"}
        </button>
      </div>
      <pre className="overflow-x-auto p-3.5 font-mono text-[12.5px] leading-relaxed text-foreground">
        <code>
          {text}
          {tail}
        </code>
      </pre>
    </div>
  );
}

function renderBlock(block: Block, index: number, mentions: readonly string[], tail?: ReactNode): ReactNode {
  switch (block.kind) {
    case "heading": {
      const cls =
        block.level <= 2
          ? "mt-4 mb-2 text-[15px] font-semibold tracking-tight text-foreground"
          : "mt-3 mb-1.5 text-[14px] font-semibold text-foreground";
      return (
        <div key={index} className={cls}>
          {renderInlines(block.inlines, mentions)}
          {tail}
        </div>
      );
    }
    case "paragraph":
      return (
        <p key={index} className="my-2 leading-[1.7] text-foreground/95 first:mt-0 last:mb-0">
          {renderInlines(block.inlines, mentions)}
          {tail}
        </p>
      );
    case "code":
      return <CodeBlock key={index} lang={block.lang} text={block.text} tail={tail} />;
    case "list": {
      const Tag = block.ordered ? "ol" : "ul";
      return (
        <Tag
          key={index}
          start={block.ordered ? block.start : undefined}
          className={
            block.ordered
              ? "my-2 list-decimal space-y-1 pl-5 leading-[1.65]"
              : "my-2 list-disc space-y-1 pl-5 leading-[1.65]"
          }
        >
          {block.items.map((item, at) => (
            <li key={at} className="text-foreground/95">
              {item.blocks.map((inner, bAt) =>
                renderBlock(
                  inner,
                  bAt,
                  mentions,
                  at === block.items.length - 1 && bAt === item.blocks.length - 1 ? tail : undefined,
                ),
              )}
            </li>
          ))}
        </Tag>
      );
    }
    case "quote":
      return (
        <blockquote
          key={index}
          className="my-2.5 border-l-2 border-primary/50 pl-3.5 text-muted-foreground"
        >
          {block.blocks.map((inner, at) =>
            renderBlock(inner, at, mentions, at === block.blocks.length - 1 ? tail : undefined),
          )}
        </blockquote>
      );
    case "rule":
      return <hr key={index} className="my-3 border-border" />;
    case "table":
      return (
        <div key={index} className="my-2.5 overflow-x-auto rounded-xl border border-border">
          <table className="w-full border-collapse text-left text-xs">
            <thead className="bg-muted/60">
              <tr>
                {block.head.map((cell, at) => (
                  <th key={at} className="border-b border-border px-3 py-2 font-medium text-foreground">
                    {renderInlines(cell, mentions)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody className="divide-y divide-border/70">
              {block.rows.map((row, rAt) => (
                <tr key={rAt} className="hover:bg-accent/50">
                  {row.map((cell, cAt) => (
                    <td key={cAt} className="px-3 py-2 text-foreground/90">
                      {renderInlines(cell, mentions)}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
  }
}

export function Markdown({
  text,
  source,
  content,
  mentions = [],
  streaming = false,
}: {
  text?: string;
  source?: string;
  content?: string;
  mentions?: readonly string[];
  streaming?: boolean;
}) {
  const raw = content ?? source ?? text ?? "";
  const blocks = useMemo(() => parseMarkdown(raw), [raw]);
  const cursor = streaming ? (
    <span
      className="ml-0.5 inline-block h-3.5 w-1.5 animate-pulse rounded-xs bg-primary align-middle"
      aria-hidden="true"
    />
  ) : undefined;

  return (
    <div className="min-w-0 break-words text-[14px]">
      {blocks.length === 0 && streaming ? cursor : null}
      {blocks.map((block, index) =>
        renderBlock(block, index, mentions, index === blocks.length - 1 ? cursor : undefined),
      )}
    </div>
  );
}
