import { useState, type KeyboardEvent } from "react";
import { ArrowDown, ArrowUp, Pencil, X } from "lucide-react";
import type { EditQueuedRequest, QueuedId, QueuedInput } from "../api/types";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";

interface Props {
  items: readonly QueuedInput[];
  onEdit(id: QueuedId, edit: EditQueuedRequest): Promise<boolean>;
  onCancel(id: QueuedId): Promise<boolean>;
}

export function QueueList({ items, onEdit, onCancel }: Props) {
  const [editing, setEditing] = useState<{ id: QueuedId; text: string } | null>(null);
  if (items.length === 0) return null;
  const open = editing && items.some((item) => item.id === editing.id) ? editing : null;

  const save = async () => {
    if (!open || open.text.trim() === "") return;
    if (await onEdit(open.id, { content: open.text })) setEditing(null);
  };
  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.nativeEvent.isComposing) return;
    if (event.key === "Escape") {
      event.preventDefault();
      setEditing(null);
    } else if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault();
      void save();
    }
  };

  return (
    <section
      className="mx-auto mb-2 w-full max-w-[820px] rounded-lg border border-border bg-card px-3 py-2 text-xs"
      aria-label="待发队列"
    >
      <p className="mb-1.5 text-[11px] font-medium text-muted-foreground">
        待发队列 · {items.length} 条
      </p>
      <ol className="flex flex-col divide-y divide-border">
        {items.map((item, index) => (
          <li key={item.id} className="flex items-start gap-2 py-1.5 first:pt-0 last:pb-0">
            <span className="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center rounded bg-muted font-mono text-[10px] text-muted-foreground">
              {index + 1}
            </span>
            {open?.id === item.id ? (
              <Textarea
                aria-label="编辑待发消息"
                rows={2}
                autoFocus
                className="min-h-[52px] flex-1"
                value={open.text}
                onChange={(event) => setEditing({ id: item.id, text: event.target.value })}
                onKeyDown={onKeyDown}
              />
            ) : (
              <span className="min-w-0 flex-1 text-foreground leading-relaxed break-words">
                {item.content}
              </span>
            )}
            <span className="flex shrink-0 items-center gap-0.5">
              {open?.id === item.id ? (
                <>
                  <Button size="xs" disabled={open.text.trim() === ""} onClick={() => void save()}>
                    保存
                  </Button>
                  <Button variant="ghost" size="xs" onClick={() => setEditing(null)}>
                    取消
                  </Button>
                </>
              ) : (
                <>
                  <Button
                    variant="ghost"
                    size="icon"
                    className="h-6 w-6"
                    aria-label="上移"
                    disabled={index === 0}
                    onClick={() => void onEdit(item.id, { offset: -1 })}
                  >
                    <ArrowUp className="h-3 w-3" />
                  </Button>
                  <Button
                    variant="ghost"
                    size="icon"
                    className="h-6 w-6"
                    aria-label="下移"
                    disabled={index === items.length - 1}
                    onClick={() => void onEdit(item.id, { offset: 1 })}
                  >
                    <ArrowDown className="h-3 w-3" />
                  </Button>
                  <Button
                    variant="ghost"
                    size="icon"
                    className="h-6 w-6"
                    aria-label="编辑"
                    onClick={() => setEditing({ id: item.id, text: item.content })}
                  >
                    <Pencil className="h-3 w-3" />
                  </Button>
                  <Button
                    variant="ghost"
                    size="icon"
                    className="h-6 w-6"
                    aria-label="取消发送"
                    onClick={() => void onCancel(item.id)}
                  >
                    <X className="h-3 w-3" />
                  </Button>
                </>
              )}
            </span>
          </li>
        ))}
      </ol>
    </section>
  );
}
