import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowDown,
  ChevronRight,
  Loader2,
  RotateCcw,
  ShieldAlert,
  Sparkles,
  Wrench,
} from "lucide-react";
import { approvalChoices, type ApprovalChoice } from "../api/approvals";
import type { RoomChat } from "../api/chat";
import { formatRewindSummary, isRewindConflict } from "../api/checkpoints";
import { outputPreview, STEP_LABEL } from "../api/steps";
import type { TaskBoard } from "../api/tasks";
import type { TaskActions } from "../api/useWorkspace";
import type {
  ApprovalDecision,
  ApprovalId,
  Bot,
  CheckpointInfo,
  Message,
  RewindReport,
  Task,
  TaskId,
  ToolStep,
} from "../api/types";
import { BotAvatar } from "./BotAvatar";
import { Markdown } from "./Markdown";
import { splitMentions } from "./mentions";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

type Decide = (id: ApprovalId, decision: ApprovalDecision) => Promise<void>;

interface Props {
  chat: RoomChat | undefined;
  bots: readonly Bot[];
  tasks: readonly Task[];
  runs: TaskBoard["runs"];
  taskActions: TaskActions;
  members: readonly Bot[];
  onShowTask(taskId: TaskId): void;
  loadError: string | null;
  onRetry(): void;
  onLoadOlder(): Promise<void>;
  onDecide: Decide;
  checkpoints?: ReadonlyMap<string, CheckpointInfo>;
  onRewindCheckpoint?(checkpointId: string, force: boolean): Promise<RewindReport>;
  onExample(text: string): void;
  hidden?: boolean;
}

const STARTER_PROMPTS = [
  "帮我检查当前项目的目录结构，列出最值得优化的 3 个点",
  "分析最近一次提交的改动风险，并给出测试建议",
  "帮我写一份清晰的任务拆分计划，先确认方案再动手",
];

function formatClock(ts: number): string {
  const d = new Date(ts);
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}

export function ApprovalCard({
  id,
  tool,
  reason,
  choices,
  onDecide,
}: {
  id: ApprovalId;
  tool: string;
  reason: string;
  expiresAt?: number;
  choices: readonly ApprovalChoice[];
  onDecide: Decide;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const act = async (decision: ApprovalDecision) => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await onDecide(id, decision);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="my-2 rounded-xl border border-amber-500/35 bg-amber-500/6 p-3.5 text-xs">
      <div className="flex items-start gap-2">
        <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0 text-amber-500" />
        <div className="min-w-0 flex-1">
          <div className="font-medium text-foreground">{tool}</div>
          {reason && <p className="mt-1 text-[11.5px] leading-relaxed text-muted-foreground">{reason}</p>}
          {error && <p className="mt-1.5 text-[11px] text-destructive">{error}</p>}
          <div className="mt-2.5 flex flex-wrap gap-1.5">
            {choices.map((c) => (
              <Button
                key={c.decision}
                variant={c.decision === "deny" ? "outline" : "default"}
                size="xs"
                disabled={busy}
                onClick={() => void act(c.decision)}
              >
                {c.label}
              </Button>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}

function ToolStepsView({ steps, onDecide }: { steps: readonly ToolStep[]; onDecide: Decide }) {
  const [open, setOpen] = useState(false);
  if (steps.length === 0) return null;
  const running = steps.some((s) => s.state === "running");
  const failed = steps.some((s) => s.state === "error" || s.state === "denied");
  const waitingSteps = steps.filter((s) => s.state === "waiting" && s.approval);

  return (
    <div className="mb-2">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        className="inline-flex items-center gap-1.5 rounded-full border border-border/80 bg-muted/50 px-2.5 py-1 text-[11.5px] font-medium text-muted-foreground transition-colors hover:bg-muted hover:text-foreground cursor-pointer"
      >
        {running ? (
          <Loader2 className="h-3 w-3 animate-spin text-primary" />
        ) : failed ? (
          <AlertTriangle className="h-3 w-3 text-destructive" />
        ) : (
          <Wrench className="h-3 w-3 text-muted-foreground" />
        )}
        <span>
          {running
            ? `正在执行工具（${steps.length} 步）…`
            : `已调用 ${steps.length} 个工具步骤`}
        </span>
        <ChevronRight className={cn("h-3 w-3 transition-transform duration-150", open && "rotate-90")} />
      </button>

      {waitingSteps.map((step) =>
        step.approval ? (
          <ApprovalCard
            key={step.approval.id}
            id={step.approval.id}
            tool={step.title || step.tool}
            reason={step.approval.reason}
            expiresAt={step.approval.expires_at}
            choices={approvalChoices(step.approval, step.tool)}
            onDecide={onDecide}
          />
        ) : null,
      )}

      <div className="sa-collapse" data-open={open}>
        <div className="sa-collapse-inner">
          <div className="mt-2 space-y-1.5 rounded-xl border border-border/80 bg-muted/35 p-2.5">
            {steps.map((step) => {
              const preview = step.output ? outputPreview(step.output) : null;
              return (
                <div key={step.id} className="rounded-lg bg-background/80 px-2.5 py-2 text-xs">
                  <div className="flex items-center justify-between gap-2">
                    <span className="truncate font-medium text-foreground">{step.title || step.tool}</span>
                    <span
                      className={cn(
                        "shrink-0 rounded-full px-1.5 py-0.5 text-[10px] font-medium",
                        step.state === "running"
                          ? "bg-primary/12 text-primary"
                          : step.state === "error" || step.state === "denied"
                            ? "bg-destructive/12 text-destructive"
                            : step.state === "waiting"
                              ? "bg-amber-500/12 text-amber-600 dark:text-amber-400"
                              : "bg-emerald-500/12 text-emerald-600 dark:text-emerald-400",
                      )}
                    >
                      {STEP_LABEL[step.state]}
                    </span>
                  </div>
                  {preview && (
                    <pre className="mt-1.5 max-h-36 overflow-auto rounded-md bg-muted/70 p-2 font-mono text-[11px] leading-relaxed text-foreground/85">
                      {preview.text}
                    </pre>
                  )}
                </div>
              );
            })}
          </div>
        </div>
      </div>
    </div>
  );
}

export function Timeline({
  chat,
  bots,
  members,
  loadError,
  onRetry,
  onLoadOlder,
  onDecide,
  checkpoints,
  onRewindCheckpoint,
  onExample,
  hidden = false,
}: Props) {
  const scroller = useRef<HTMLDivElement>(null);
  const pinnedRef = useRef(true);
  const [showJump, setShowJump] = useState(false);
  const [loadingOlder, setLoadingOlder] = useState(false);
  const [rewindingId, setRewindingId] = useState<string | null>(null);
  const [rewindTip, setRewindTip] = useState<Record<string, string>>({});

  const messages = chat?.messages ?? [];
  const botMap = useMemo(() => new Map(bots.map((b) => [b.id, b])), [bots]);
  const mentionNames = useMemo(() => members.map((b) => b.name), [members]);

  const scrollToBottom = (smooth = false) => {
    const el = scroller.current;
    if (!el) return;
    el.scrollTo({ top: el.scrollHeight, behavior: smooth ? "smooth" : "auto" });
    pinnedRef.current = true;
    setShowJump(false);
  };

  useLayoutEffect(() => {
    if (pinnedRef.current) scrollToBottom(false);
  }, [messages.length, messages[messages.length - 1]?.content]);

  useEffect(() => {
    if (!hidden && pinnedRef.current) scrollToBottom(false);
  }, [hidden]);

  const onScroll = () => {
    const el = scroller.current;
    if (!el) return;
    const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
    const pinned = distance < 72;
    pinnedRef.current = pinned;
    setShowJump(!pinned && messages.length > 0);
  };

  const handleLoadOlder = async () => {
    if (loadingOlder) return;
    setLoadingOlder(true);
    try {
      await onLoadOlder();
    } finally {
      setLoadingOlder(false);
    }
  };

  const handleRewind = async (cp: CheckpointInfo) => {
    if (!onRewindCheckpoint || rewindingId) return;
    setRewindingId(cp.id);
    try {
      const report = await onRewindCheckpoint(cp.id, false);
      setRewindTip((prev) => ({ ...prev, [cp.id]: formatRewindSummary(report) }));
    } catch (cause) {
      if (isRewindConflict(cause)) {
        const report = await onRewindCheckpoint(cp.id, true);
        setRewindTip((prev) => ({ ...prev, [cp.id]: formatRewindSummary(report) }));
      } else {
        setRewindTip((prev) => ({
          ...prev,
          [cp.id]: cause instanceof Error ? cause.message : String(cause),
        }));
      }
    } finally {
      setRewindingId(null);
    }
  };

  return (
    <div className="relative flex min-h-0 flex-1 flex-col">
      <div ref={scroller} onScroll={onScroll} className="flex-1 overflow-y-auto px-4 py-6">
        <div className="mx-auto flex w-full max-w-[780px] flex-col gap-5">
          {loadError && (
            <div
              role="alert"
              className="flex items-center justify-between gap-3 rounded-xl border border-destructive/30 bg-destructive/10 px-4 py-3 text-xs text-destructive"
            >
              <span>消息加载失败：{loadError}</span>
              <Button variant="outline" size="xs" onClick={onRetry}>
                重试
              </Button>
            </div>
          )}

          {chat?.hasMore && (
            <div className="flex justify-center">
              <Button
                variant="ghost"
                size="xs"
                className="rounded-full"
                disabled={loadingOlder}
                onClick={() => void handleLoadOlder()}
              >
                {loadingOlder ? "加载中…" : "加载更早的消息"}
              </Button>
            </div>
          )}

          {messages.length === 0 && !loadError && (
            <div className="flex flex-col items-center justify-center py-16 text-center">
              <div className="mb-4 flex h-12 w-12 items-center justify-center rounded-2xl bg-primary/12 text-primary">
                <Sparkles className="h-6 w-6" />
              </div>
              <h2 className="text-lg font-semibold tracking-tight text-foreground">
                {members.length === 1 ? `与 ${members[0]!.name} 开始对话` : "开始你的协作会话"}
              </h2>
              <p className="mt-1.5 max-w-md text-xs leading-relaxed text-muted-foreground">
                输入任何想法、代码任务或问题；支持随时切换内置模型与本地 CLI Harness，也可用{" "}
                <kbd className="rounded bg-muted px-1 py-0.5 font-mono text-[11px] text-foreground">@</kbd> 点名或{" "}
                <kbd className="rounded bg-muted px-1 py-0.5 font-mono text-[11px] text-foreground">/</kbd> 调用技能。
              </p>
              <div className="mt-6 grid w-full max-w-xl gap-2 sm:grid-cols-3">
                {STARTER_PROMPTS.map((prompt) => (
                  <button
                    key={prompt}
                    type="button"
                    onClick={() => onExample(prompt)}
                    className="rounded-xl border border-border/80 bg-card p-3 text-left text-xs leading-relaxed text-foreground/85 transition-all duration-150 hover:border-primary/40 hover:bg-accent cursor-pointer"
                  >
                    {prompt}
                  </button>
                ))}
              </div>
            </div>
          )}

          {messages.map((msg: Message) => {
            if (msg.sender.kind === "user") {
              return (
                <div key={msg.id} data-message-id={msg.id} className="flex flex-col items-end gap-1">
                  <div className="max-w-[82%] rounded-2xl rounded-tr-sm bg-primary/12 px-4 py-2.5 text-[14px] leading-relaxed text-foreground">
                    {splitMentions(msg.content, mentionNames).map((piece, idx) =>
                      piece.mention ? (
                        <span key={idx} className="font-medium text-primary">
                          {piece.text}
                        </span>
                      ) : (
                        <span key={idx} className="whitespace-pre-wrap break-words">
                          {piece.text}
                        </span>
                      ),
                    )}
                  </div>
                  <span className="px-1 text-[10.5px] text-muted-foreground/70">
                    {formatClock(msg.created_at)}
                  </span>
                </div>
              );
            }

            const botId = msg.sender.bot_id;
            const bot = botMap.get(botId);
            const cp = checkpoints?.get(msg.id);

            return (
              <article key={msg.id} data-message-id={msg.id} className="flex items-start gap-3">
                <div className="mt-0.5 shrink-0">
                  <BotAvatar
                    id={bot?.id ?? botId}
                    name={bot?.name ?? "Bot"}
                    state={msg.state === "streaming" ? "thinking" : msg.state === "failed" ? "error" : "idle"}
                    size={28}
                  />
                </div>
                <div className="min-w-0 flex-1">
                  <div className="mb-1 flex items-center gap-2">
                    <span className="text-xs font-semibold text-foreground">{bot?.name ?? "Bot"}</span>
                    <span className="text-[10.5px] text-muted-foreground/70">{formatClock(msg.created_at)}</span>
                    {msg.state === "streaming" && (
                      <span className="inline-flex items-center gap-1 text-[11px] text-primary">
                        <Loader2 className="h-3 w-3 animate-spin" />
                        思考中
                      </span>
                    )}
                    {msg.state === "failed" && (
                      <span className="rounded bg-destructive/12 px-1.5 py-0.5 text-[10.5px] text-destructive">
                        回复中断
                      </span>
                    )}
                  </div>

                  {msg.steps && msg.steps.length > 0 && (
                    <ToolStepsView steps={msg.steps} onDecide={onDecide} />
                  )}

                  {msg.content ? (
                    <Markdown
                      text={msg.content}
                      mentions={mentionNames}
                      streaming={msg.state === "streaming"}
                    />
                  ) : msg.state === "streaming" ? (
                    <div className="flex items-center gap-1.5 py-1 text-xs text-muted-foreground">
                      <span className="h-1.5 w-1.5 animate-bounce rounded-full bg-primary [animation-delay:-0.2s]" />
                      <span className="h-1.5 w-1.5 animate-bounce rounded-full bg-primary [animation-delay:-0.1s]" />
                      <span className="h-1.5 w-1.5 animate-bounce rounded-full bg-primary" />
                    </div>
                  ) : null}

                  {cp && onRewindCheckpoint && (
                    <div className="mt-2 flex flex-wrap items-center gap-2">
                      <button
                        type="button"
                        disabled={rewindingId === cp.id}
                        onClick={() => void handleRewind(cp)}
                        className="inline-flex items-center gap-1 rounded-full border border-border px-2.5 py-0.5 text-[11px] text-muted-foreground transition-colors hover:bg-accent hover:text-foreground cursor-pointer"
                      >
                        <RotateCcw className="h-3 w-3" />
                        {rewindingId === cp.id ? "回滚中…" : `回滚本轮改动（${cp.files.length} 个文件）`}
                      </button>
                      {rewindTip[cp.id] && (
                        <span className="text-[11px] text-muted-foreground">{rewindTip[cp.id]}</span>
                      )}
                    </div>
                  )}
                </div>
              </article>
            );
          })}
        </div>
      </div>

      {showJump && (
        <button
          type="button"
          onClick={() => scrollToBottom(true)}
          aria-label="回到底部"
          className="absolute right-6 bottom-4 z-10 inline-flex items-center gap-1 rounded-full border border-border bg-popover/95 px-3 py-1.5 text-xs font-medium text-foreground shadow-md backdrop-blur-md transition-transform hover:scale-105 cursor-pointer"
        >
          <ArrowDown className="h-3.5 w-3.5" />
          最新消息
        </button>
      )}
    </div>
  );
}
