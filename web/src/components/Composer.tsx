import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { ArrowUp, Plus, Square } from "lucide-react";
import { loadDraft, saveDraft, withExample } from "../api/drafts";
import { withDelegate, type Prefill } from "../api/harnessPick";
import { draftAfter, groupCommands, matchCommands, slashQuery, type SlashCommand } from "../api/slash";
import type { Bot, EditQueuedRequest, QueuedId, QueuedInput } from "../api/types";
import { BotAvatar } from "./BotAvatar";
import { QueueList } from "./QueueList";
import { cn } from "@/lib/utils";

const MAX_INPUT_PX = 220;

interface Props {
  roomId: string;
  prefill: Prefill | null;
  onPrefilled(): void;
  controls: ReactNode;
  commands: readonly SlashCommand[];
  disabledReason: string | null;
  replying: boolean;
  steerTo: string | null;
  members: readonly Bot[];
  queue: readonly QueuedInput[];
  onSend(content: string): Promise<void>;
  onQueue(content: string): Promise<void>;
  onEditQueued(id: QueuedId, edit: EditQueuedRequest): Promise<void>;
  onCancelQueued(id: QueuedId): Promise<void>;
  onStop(): Promise<void>;
}

export function mentionAt(text: string, caret: number): { start: number; query: string } | null {
  const before = text.slice(0, caret);
  const start = before.lastIndexOf("@");
  if (start < 0) return null;
  const query = before.slice(start + 1);
  return /\s/.test(query) ? null : { start, query };
}

export function Composer({
  roomId,
  prefill,
  onPrefilled,
  controls,
  commands,
  disabledReason,
  replying,
  steerTo,
  members,
  queue,
  onSend,
  onQueue,
  onEditQueued,
  onCancelQueued,
  onStop,
}: Props) {
  const input = useRef<HTMLTextAreaElement>(null);
  const [caret, setCaret] = useState(0);
  const [picked, setPicked] = useState(0);
  const [dismissed, setDismissed] = useState(false);
  const [adding, setAdding] = useState(false);
  const [text, setDraft] = useState(() => loadDraft(roomId));
  const setText = (next: string) => {
    setDraft(next);
    saveDraft(roomId, next);
  };
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const canSend = !disabledReason && !sending && text.trim() !== "";

  const run = async (action: () => Promise<void>, onDone?: () => void) => {
    setError(null);
    try {
      await action();
      onDone?.();
      return true;
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      return false;
    }
  };

  const queueing = replying || queue.length > 0;

  const send = async (now = false) => {
    if (!canSend) return;
    setSending(true);
    const sent = text;
    await run(
      () => (queueing && !now ? onQueue(sent) : onSend(sent)),
      () =>
        setDraft((current) => {
          if (current !== sent) return current;
          saveDraft(roomId, "");
          return "";
        }),
    );
    setSending(false);
  };

  const fit = () => {
    const el = input.current;
    if (!el) return;
    el.style.height = "auto";
    const wanted = el.scrollHeight;
    el.style.height = `${Math.min(wanted, MAX_INPUT_PX)}px`;
    el.style.overflowY = wanted > MAX_INPUT_PX ? "auto" : "hidden";
  };
  useLayoutEffect(fit, [text]);

  useEffect(() => {
    const el = input.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    let width = el.clientWidth;
    const observer = new ResizeObserver(() => {
      if (el.clientWidth === width) return;
      width = el.clientWidth;
      fit();
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    if (prefill === null) return;
    const next =
      typeof prefill === "string" ? withExample(text, prefill) : withDelegate(text, prefill.mention, prefill.replace);
    setText(next);
    setCaret(next.length);
    onPrefilled();
    requestAnimationFrame(() => {
      input.current?.focus();
      input.current?.setSelectionRange(next.length, next.length);
    });
  }, [prefill]);

  const slash = dismissed ? null : adding ? "" : slashQuery(text);
  const commandOptions = slash === null ? [] : matchCommands(commands, slash);
  const mention = dismissed || slash !== null ? null : mentionAt(text, caret);
  const options = mention
    ? members.filter((bot) => bot.name.toLowerCase().startsWith(mention.query.toLowerCase()))
    : [];
  const count = slash === null ? options.length : commandOptions.length;
  const index = Math.min(picked, count - 1);
  const choice = slash === null ? options[index] : undefined;
  const command = slash === null ? undefined : commandOptions[index];
  const noMatch =
    count === 0 &&
    (slash !== null ||
      (mention !== null && mention.query !== "" && (mention.start === 0 || /\s/.test(text[mention.start - 1]))));

  const commandMenu = useRef<HTMLDivElement>(null);
  useEffect(() => {
    commandMenu.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [command?.id]);

  const runCommand = (item: SlashCommand) => {
    const query = slashQuery(text);
    const draft = !adding ? "" : query === null ? text : text.slice(1 + query.length);
    const next = draftAfter(item, draft);
    setText(next);
    setAdding(false);
    setPicked(0);
    if (item.insert === undefined) {
      item.run();
      return;
    }
    const position = item.insert.length;
    setCaret(position);
    requestAnimationFrame(() => {
      input.current?.focus();
      input.current?.setSelectionRange(position, position);
    });
  };

  const toggleAdding = () => {
    input.current?.focus();
    setAdding(!(adding && !dismissed));
    setDismissed(false);
    setPicked(0);
  };

  const complete = (bot: Bot) => {
    if (!mention) return;
    const next = `${text.slice(0, mention.start)}@${bot.name} ${text.slice(caret)}`;
    const position = mention.start + bot.name.length + 2;
    setText(next);
    setCaret(position);
    setPicked(0);
    requestAnimationFrame(() => {
      input.current?.focus();
      input.current?.setSelectionRange(position, position);
    });
  };

  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (count > 0 && !event.nativeEvent.isComposing) {
      const step = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
      if (step !== 0) {
        event.preventDefault();
        setPicked((index + step + count) % count);
        return;
      }
      const plainEnter = event.key === "Enter" && !event.shiftKey;
      if (command ? plainEnter : event.key === "Enter" || event.key === "Tab") {
        event.preventDefault();
        if (command) runCommand(command);
        else if (choice) complete(choice);
        return;
      }
    }
    if ((count > 0 || noMatch) && event.key === "Escape" && !event.nativeEvent.isComposing) {
      event.preventDefault();
      setDismissed(true);
      setAdding(false);
      return;
    }
    if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
    event.preventDefault();
    void send();
  };

  return (
    <footer className="shrink-0 px-4 pt-2 pb-4">
      <div className="relative mx-auto w-full max-w-[780px]">
        {error && (
          <p
            role="alert"
            className="mb-2 rounded-xl border border-destructive/30 bg-destructive/10 px-3 py-2 text-xs text-destructive"
          >
            {error}
          </p>
        )}

        {/* @点名浮层 */}
        {choice && (
          <ul
            className="sa-menu-up absolute bottom-[calc(100%+8px)] left-0 z-30 max-h-60 w-72 overflow-y-auto rounded-xl border border-border p-1.5"
            role="listbox"
            aria-label="点名一个 Bot"
          >
            {options.map((bot) => (
              <li
                key={bot.id}
                role="option"
                aria-selected={bot.id === choice.id}
                onMouseDown={(event) => {
                  event.preventDefault();
                  complete(bot);
                }}
                className={cn(
                  "flex items-center gap-2 rounded-lg px-2.5 py-2 text-xs cursor-pointer transition-colors",
                  bot.id === choice.id ? "bg-primary/12 text-foreground" : "hover:bg-accent",
                )}
              >
                <BotAvatar id={bot.id} name={bot.name} size={22} />
                <span className="font-medium">@{bot.name}</span>
                <span className="truncate text-[11px] text-muted-foreground">{bot.persona.split("\n")[0]}</span>
              </li>
            ))}
          </ul>
        )}

        {/* /命令与技能浮层 */}
        {command && (
          <div
            ref={commandMenu}
            className="sa-menu-up absolute bottom-[calc(100%+8px)] left-0 z-30 max-h-72 w-80 overflow-y-auto rounded-xl border border-border p-1.5"
            role="listbox"
            aria-label="命令"
            onMouseDown={(event) => event.preventDefault()}
          >
            {groupCommands(commandOptions).map(({ group, items }) => (
              <div key={group} role="group" aria-label={group} className="mb-1 last:mb-0">
                <p className="px-2.5 py-1 text-[11px] font-medium text-muted-foreground" aria-hidden="true">
                  {group}
                </p>
                {items.map((item) => (
                  <div
                    key={item.id}
                    role="option"
                    aria-selected={item.id === command.id}
                    onMouseDown={(event) => {
                      event.preventDefault();
                      runCommand(item);
                    }}
                    className={cn(
                      "flex items-center justify-between gap-2 rounded-lg px-2.5 py-2 text-xs cursor-pointer transition-colors",
                      item.id === command.id ? "bg-primary/12 text-foreground" : "hover:bg-accent",
                    )}
                  >
                    <span className="font-medium">{item.title}</span>
                    {item.hint && <span className="truncate text-[11px] text-muted-foreground">{item.hint}</span>}
                  </div>
                ))}
              </div>
            ))}
          </div>
        )}

        {noMatch && (
          <p
            className="sa-menu-up absolute bottom-[calc(100%+8px)] left-0 z-30 rounded-xl border border-border px-3 py-2 text-xs text-muted-foreground"
            role="status"
          >
            {slash === null ? "没有匹配的 Bot" : "没有匹配的命令"}，按 Esc 关掉
          </p>
        )}

        <QueueList
          items={queue}
          onEdit={(id, edit) => run(() => onEditQueued(id, edit))}
          onCancel={(id) => run(() => onCancelQueued(id))}
        />

        {/* DeepSeek 风格悬浮圆角输入框 */}
        <div
          className={cn(
            "flex flex-col rounded-2xl border border-input bg-card shadow-sm transition-all duration-150 focus-within:border-ring/70 focus-within:ring-3 focus-within:ring-ring/15",
            disabledReason !== null && "opacity-70",
          )}
        >
          <textarea
            ref={input}
            rows={1}
            value={text}
            disabled={disabledReason !== null}
            aria-label="输入消息"
            placeholder={
              disabledReason ??
              (steerTo
                ? `回车排队，等${steerTo}说完再发；点「插话」立即送达`
                : queueing
                  ? "回车排到队列末尾…"
                  : "给 Myriad 发消息…（@ 点名，/ 技能和命令）")
            }
            onChange={(event) => {
              setText(event.target.value);
              setCaret(event.target.selectionStart);
              setDismissed(false);
              setAdding(false);
              setPicked(0);
            }}
            onBlur={() => setAdding(false)}
            onSelect={(event) => setCaret(event.currentTarget.selectionStart)}
            onKeyDown={onKeyDown}
            className="block w-full resize-none bg-transparent px-4 pt-3.5 pb-1.5 text-[14px] leading-relaxed text-foreground outline-none placeholder:text-muted-foreground/75 disabled:cursor-not-allowed"
          />

          <div className="flex flex-wrap items-center gap-1.5 px-2.5 pt-1 pb-2.5">
            <button
              type="button"
              disabled={disabledReason !== null}
              aria-label="技能和命令"
              aria-expanded={adding && !dismissed}
              title="技能和命令（或输入 /）"
              onMouseDown={(event) => {
                event.preventDefault();
                toggleAdding();
              }}
              onClick={(event) => {
                if (event.detail === 0) toggleAdding();
              }}
              className={cn(
                "inline-flex h-7.5 w-7.5 shrink-0 items-center justify-center rounded-full text-muted-foreground transition-colors hover:bg-accent hover:text-foreground cursor-pointer",
                adding && !dismissed && "bg-primary/12 text-primary",
              )}
            >
              <Plus className="h-4 w-4" />
            </button>

            {controls}

            <div className="flex shrink-0 items-center gap-1.5">
              {replying && (
                <button
                  type="button"
                  onClick={() => void run(onStop)}
                  className="inline-flex h-7.5 items-center gap-1 rounded-full border border-destructive/30 bg-destructive/10 px-2.5 text-xs font-medium text-destructive transition-colors hover:bg-destructive/15 cursor-pointer"
                >
                  <Square className="h-3 w-3 fill-current" />
                  停止
                </button>
              )}
              {replying && (
                <button
                  type="button"
                  disabled={!canSend}
                  title="立即插话给正在工作的 Bot"
                  onClick={() => void send(true)}
                  className="inline-flex h-7.5 items-center rounded-full border border-border px-2.5 text-xs font-medium text-foreground transition-colors hover:bg-accent disabled:opacity-40 cursor-pointer"
                >
                  插话
                </button>
              )}
              <button
                type="button"
                disabled={!canSend}
                aria-label={sending ? "发送中…" : queueing ? "排队" : "发送"}
                title={sending ? "发送中…" : queueing ? "排到待发队列（回车）" : "发送（回车）"}
                onClick={() => void send()}
                className="inline-flex h-8 w-8 items-center justify-center rounded-full bg-primary text-primary-foreground shadow-xs transition-all duration-150 hover:brightness-105 active:scale-95 disabled:pointer-events-none disabled:opacity-35 cursor-pointer"
              >
                <ArrowUp className="h-4 w-4" />
              </button>
            </div>
          </div>
        </div>
      </div>
    </footer>
  );
}
