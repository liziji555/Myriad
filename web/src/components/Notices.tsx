import { useState } from "react";
import { X } from "lucide-react";
import type { Notice, NoticeId, TaskId } from "../api/types";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

interface Props {
  notices: readonly Notice[];
  onDismiss(id: NoticeId): Promise<void>;
  onShowTask(taskId: TaskId): void;
  onShowUsage(): void;
}

export function Notices({ notices, onDismiss, onShowTask, onShowUsage }: Props) {
  const [error, setError] = useState<string | null>(null);
  if (notices.length === 0) return null;
  return (
    <ul className="flex flex-col gap-1.5 border-b border-border bg-background px-4 py-2" aria-label="提醒">
      {notices.map((notice) => (
        <li
          key={notice.id}
          data-level={notice.level}
          role="status"
          className={cn(
            "flex items-center justify-between gap-3 rounded-md border px-3 py-1.5 text-xs",
            notice.level === "warning"
              ? "border-amber-500/30 bg-amber-500/10 text-foreground"
              : "border-border bg-muted/50 text-foreground",
          )}
        >
          <p className="min-w-0 flex-1 leading-relaxed">{notice.text}</p>
          <div className="flex shrink-0 items-center gap-1">
            {notice.task_id && (
              <Button variant="ghost" size="xs" onClick={() => onShowTask(notice.task_id!)}>
                看任务
              </Button>
            )}
            {(notice.kind === "budget" || notice.kind === "spend") && (
              <Button variant="ghost" size="xs" onClick={onShowUsage}>
                看用量
              </Button>
            )}
            <Button
              variant="ghost"
              size="icon"
              className="h-6 w-6"
              aria-label="收起提醒"
              onClick={() => {
                setError(null);
                onDismiss(notice.id).catch((cause: unknown) =>
                  setError(cause instanceof Error ? cause.message : String(cause)),
                );
              }}
            >
              <X className="h-3.5 w-3.5" />
            </Button>
          </div>
        </li>
      ))}
      {error && (
        <li className="text-xs text-destructive" role="alert">
          收起失败：{error}
        </li>
      )}
    </ul>
  );
}
