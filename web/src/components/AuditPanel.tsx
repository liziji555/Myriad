import { useCallback, useEffect, useRef, useState } from "react";
import { RefreshCw } from "lucide-react";
import { AUDIT_KINDS, appendAudit, auditTime, auditWho, type AuditKind } from "../api/audit";
import { api } from "../api/client";
import type { AuditEntry, Room, Task } from "../api/types";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

const PAGE = 50;

type Scope = "room" | "task" | "all";

interface Props {
  room: Room;
  task: Task | null;
}

export function AuditPanel({ room, task }: Props) {
  const [scope, setScope] = useState<Scope>("room");
  const [kind, setKind] = useState<AuditKind>("all");
  const [entries, setEntries] = useState<AuditEntry[] | null>(null);
  const [hasMore, setHasMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const latest = useRef(0);

  const effective: Scope = scope === "task" && !task ? "room" : scope;
  const roomId = effective === "room" ? room.id : undefined;
  const taskId = effective === "task" ? task?.id : undefined;

  const load = useCallback(
    async (before?: number) => {
      const ticket = ++latest.current;
      setBusy(true);
      try {
        const page = await api.audit({ room: roomId, task: taskId, kind, before, limit: PAGE });
        if (ticket !== latest.current) return;
        setEntries((have) => (before === undefined ? page.entries : appendAudit(have ?? [], page.entries)));
        setHasMore(page.has_more);
        setError(null);
      } catch (cause) {
        if (ticket !== latest.current) return;
        setError(cause instanceof Error ? cause.message : String(cause));
      }
      setBusy(false);
    },
    [roomId, taskId, kind],
  );

  useEffect(() => {
    setEntries(null);
    void load();
  }, [load]);

  const scopes: { id: Scope; label: string }[] = [
    { id: "room", label: "当前房间" },
    ...(task ? [{ id: "task" as const, label: task.title }] : []),
    { id: "all", label: "全部" },
  ];
  const oldest = entries?.[entries.length - 1];

  return (
    <div className="flex flex-col gap-3 p-3.5 text-xs">
      <div className="flex flex-col gap-1.5">
        <div className="flex flex-wrap items-center gap-1" role="group" aria-label="范围">
          {scopes.map(({ id, label }) => (
            <button
              key={id}
              type="button"
              aria-pressed={effective === id}
              onClick={() => setScope(id)}
              className={cn(
                "rounded-md border px-2 py-1 text-[11px] font-medium transition-colors cursor-pointer",
                effective === id
                  ? "border-primary bg-primary text-primary-foreground"
                  : "border-border bg-card text-muted-foreground hover:text-foreground",
              )}
            >
              {label}
            </button>
          ))}
          <Button variant="ghost" size="xs" className="ml-auto" disabled={busy} onClick={() => void load()}>
            <RefreshCw className="h-3 w-3" />
          </Button>
        </div>

        <div className="flex flex-wrap items-center gap-1" role="group" aria-label="分类">
          {AUDIT_KINDS.map(({ id, label }) => (
            <button
              key={id}
              type="button"
              aria-pressed={kind === id}
              onClick={() => setKind(id)}
              className={cn(
                "rounded-md px-2 py-0.5 text-[11px] transition-colors cursor-pointer",
                kind === id
                  ? "bg-secondary font-medium text-foreground"
                  : "text-muted-foreground hover:bg-accent hover:text-foreground",
              )}
            >
              {label}
            </button>
          ))}
        </div>
      </div>

      {error && (
        <div role="alert" className="rounded-md border border-destructive/30 bg-destructive/10 px-3 py-2 text-destructive">
          {error}
        </div>
      )}

      {entries === null ? (
        !error && <p className="px-0.5 text-muted-foreground">加载中…</p>
      ) : entries.length === 0 ? (
        <p className="px-0.5 text-muted-foreground">暂无审计记录。</p>
      ) : (
        <ol className="flex flex-col divide-y divide-border rounded-lg border border-border bg-card" aria-label="审计记录">
          {entries.map((entry) => (
            <li key={entry.id} data-actor={entry.actor} className="flex flex-col gap-1 p-3">
              <div className="flex items-center justify-between gap-2">
                <span className="font-medium text-foreground">{auditWho(entry)}</span>
                <time className="text-[11px] text-muted-foreground tabular-nums" dateTime={new Date(entry.at).toISOString()}>
                  {auditTime(entry.at)}
                </time>
              </div>
              <p className="text-xs text-foreground/90 leading-relaxed">{entry.summary}</p>
              {entry.detail && (
                <details className="mt-1">
                  <summary className="cursor-pointer text-[11px] text-muted-foreground hover:text-foreground">
                    详情
                  </summary>
                  <pre className="mt-1 overflow-x-auto rounded border border-border bg-muted/40 p-2 font-mono text-[11px] text-muted-foreground whitespace-pre-wrap break-all">
                    {entry.detail}
                  </pre>
                </details>
              )}
              <Badge variant="outline" className="mt-0.5 w-fit font-mono text-[10px]">
                {entry.action}
              </Badge>
            </li>
          ))}
        </ol>
      )}

      {hasMore && oldest && (
        <Button variant="outline" size="sm" disabled={busy} onClick={() => void load(oldest.id)}>
          加载更早记录
        </Button>
      )}
    </div>
  );
}
