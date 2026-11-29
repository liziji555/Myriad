import { Fragment, useMemo, useState, type ReactNode } from "react";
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
                <span key={at} className="sa-mention">
                  {piece.text}
                </span>
              ) : (
                piece.text
              ),
            )}
          </Fragment>
        );
      case "code":
        return <code key={index}>{inline.text}</code>;
      case "break":
        return <br key={index} />;
      case "link":
        return (
          <a key={index} href={inline.href} target="_blank" rel="noreferrer noopener">
            {renderInlines(inline.children, mentions)}
          </a>
        );
      case "strong":
        return <strong key={index}>{renderInlines(inline.children, mentions)}</strong>;
      case "em":
        return <em key={index}>{renderInlines(inline.children, mentions)}</em>;
      case "del":
        return <del key={index}>{renderInlines(inline.children, mentions)}</del>;
    }
  });
}

function CodeBlock({ lang, text }: { lang: string; text: string }) {
  const [copied, setCopied] = useState(false);
  const copy = () => {
    void navigator.clipboard?.writeText(text).then(() => {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    });
  };
  return (
    <div className="sa-md-code">
      <div className="sa-md-code-head">
        <span>{lang || "代码"}</span>
        <button type="button" onClick={copy}>
          {copied ? "已复制" : "复制"}
        </button>
      </div>
      <pre>
        <code>{text}</code>
      </pre>
    </div>
  );
}

function renderBlocks(blocks: Block[], mentions: readonly string[]): ReactNode {
  return blocks.map((block, index) => {
    switch (block.kind) {
      case "paragraph":
        return <p key={index}>{renderInlines(block.inlines, mentions)}</p>;
      case "heading": {
        const Tag = `h${Math.min(block.level + 2, 6)}` as "h3" | "h4" | "h5" | "h6";
        return (
          <Tag key={index} data-level={block.level}>
            {renderInlines(block.inlines, mentions)}
          </Tag>
        );
      }
      case "code":
        return <CodeBlock key={index} lang={block.lang} text={block.text} />;
      case "quote":
        return <blockquote key={index}>{renderBlocks(block.blocks, mentions)}</blockquote>;
      case "rule":
        return <hr key={index} />;
      case "list": {
        const items = block.items.map((item, at) => {
          const only = item.blocks.length === 1 ? item.blocks[0] : undefined;
          // 只有一段话的列表项不套 <p>，行距才紧。
          const body =
            only?.kind === "paragraph"
              ? renderInlines(only.inlines, mentions)
              : renderBlocks(item.blocks, mentions);
          return (
            <li key={at} data-task={item.checked === null ? undefined : item.checked}>
              {item.checked !== null && (
                <input type="checkbox" checked={item.checked} readOnly disabled />
              )}
              {body}
            </li>
          );
        });
        return block.ordered ? (
          <ol key={index} start={block.start}>
            {items}
          </ol>
        ) : (
          <ul key={index}>{items}</ul>
        );
      }
      case "table":
        return (
          <div key={index} className="sa-md-table">
            <table>
              <thead>
                <tr>
                  {block.head.map((cell, at) => (
                    <th key={at} style={{ textAlign: block.align[at] ?? undefined }}>
                      {renderInlines(cell, mentions)}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {block.rows.map((row, at) => (
                  <tr key={at}>
                    {row.map((cell, column) => (
                      <td key={column} style={{ textAlign: block.align[column] ?? undefined }}>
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
  });
}

interface Props {
  content: string;
  /** 这条消息实际点到的 Bot 名字，用来高亮 `@名字`。 */
  mentions?: readonly string[];
  /** 正文末尾追加的东西（流式输出时的光标）。 */
  tail?: ReactNode;
}

const NO_MENTIONS: readonly string[] = [];

/** Bot 回复的正文：按 Markdown 画出来。 */
export function Markdown({ content, mentions = NO_MENTIONS, tail }: Props) {
  const blocks = useMemo(() => parseMarkdown(content), [content]);
  return (
    <div className="sa-msg-body sa-md">
      {renderBlocks(blocks, mentions)}
      {tail}
    </div>
  );
}
