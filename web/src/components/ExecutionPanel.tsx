import { useEffect, useState } from "react";
import { ListTodo, Square } from "lucide-react";
import { ago, EXEC_LABEL, elapsed, type ExecCard } from "../api/execution";
import { STEP_LABEL, stepIcon } from "../api/steps";
import type { ModelTier, TaskId } from "../api/types";
import { BotAvatar } from "./BotAvatar";
import { Icon } from "./Icon";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";

const TIER: Record<ModelTier, string> = { cheap: "便宜", mid: "中档", strong: "强档" };
const RECENT = 4;

interface Props {
  cards: readonly ExecCard[];
  onJump(card: ExecCard): void;
  onStop(card: ExecCard): void;
  onShowTask(taskId: TaskId): void;
}

function useNow(ticking: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    setNow(Date.now());
    if (!ticking) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [ticking]);
  return now;
}

export function ExecutionPanel({ cards, onJump, onStop, onShowTask }: Props) {
  const now = useNow(cards.some((card) => card.since !== undefined));
  if (cards.length === 0) {
    return <div className="p-4 text-xs text-muted-foreground">暂无房间成员。</div>;
  }
  return (
    <ul className="flex flex-col gap-2.5 p-3.5 text-xs" aria-label="执行态势">
      {cards.map((card) => (
        <ExecItem key={card.botId} card={card} now={now} onJump={onJump} onStop={onStop} onShowTask={onShowTask} />
      ))}
    </ul>
  );
}

function ExecItem({ card, now, onJump, onStop, onShowTask }: { card: ExecCard; now: number } & Omit<Props, "cards">) {
  const busy = card.since !== undefined;
  const recent = card.steps.slice(-RECENT);
  const hidden = card.steps.length - recent.length;
  return (
    <li>
      <Card data-state={card.state} data-busy={busy}>
        <CardContent className="flex flex-col gap-2 pt-3">
          <div className="flex items-center gap-2">
            <BotAvatar id={card.botId} name={card.name} state={card.state} size={22} />
            <span className="truncate font-medium text-foreground">{card.name}</span>
            <Badge variant="outline" className="shrink-0">
              {TIER[card.tier]}
            </Badge>
            <Badge variant={busy ? "default" : "secondary"} className="shrink-0">
              {EXEC_LABEL[card.state]}
            </Badge>
            <span className="ml-auto shrink-0 text-[11px] text-muted-foreground tabular-nums">
              {busy ? (
                <time>{elapsed(now - card.since!)}</time>
              ) : card.lastAt !== undefined ? (
                <time>{ago(now - card.lastAt)}</time>
              ) : null}
            </span>
          </div>

          {card.state !== "idle" && card.state !== "off" && (
            <p className="text-xs text-muted-foreground leading-relaxed">{card.text}</p>
          )}

          {card.taskTitle && (
            <Button
              variant="ghost"
              size="xs"
              className="w-fit justify-start px-1.5 text-foreground"
              onClick={() => card.taskId && onShowTask(card.taskId)}
            >
              <ListTodo className="h-3 w-3" />
              <span className="truncate">{card.taskTitle}</span>
            </Button>
          )}

          {card.steps.length > 0 && (
            <div className="flex flex-col gap-1.5 rounded-md border border-border bg-muted/40 p-2">
              <div className="flex items-center justify-between text-[11px] text-muted-foreground tabular-nums">
                <span>
                  {card.done}/{card.steps.length} 步完成
                </span>
                {card.failed > 0 && <span className="text-destructive">{card.failed} 失败</span>}
              </div>
              <ul className="flex flex-col gap-1" aria-label="最近步骤">
                {hidden > 0 && <li className="text-[11px] text-muted-foreground">+{hidden} 步已折叠</li>}
                {recent.map((step) => (
                  <li key={step.id} className="flex items-center gap-1.5 text-[11px]">
                    <Icon name={stepIcon(step.tool)} size={12} />
                    <span className="min-w-0 flex-1 truncate text-foreground" title={step.title}>
                      {step.title}
                    </span>
                    <span className="shrink-0 text-muted-foreground">{STEP_LABEL[step.state]}</span>
                  </li>
                ))}
              </ul>
            </div>
          )}

          {((card.messageId && busy) || card.stoppable) && (
            <div className="flex items-center gap-1.5 pt-0.5">
              {card.stoppable && (
                <Button variant="outline" size="xs" onClick={() => onStop(card)}>
                  <Square className="h-3 w-3" />
                  停止
                </Button>
              )}
              {card.messageId && busy && (
                <Button
                  variant={card.state === "approval" ? "default" : "ghost"}
                  size="xs"
                  onClick={() => onJump(card)}
                >
                  {card.state === "approval" ? "去批准" : "定位消息"}
                </Button>
              )}
            </div>
          )}
        </CardContent>
      </Card>
    </li>
  );
}
