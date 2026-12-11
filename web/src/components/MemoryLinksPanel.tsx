import { useCallback, useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import { api } from "../api/client";
import { linkReason, memoryLabel, sortLinks } from "../api/memoryLinks";
import type { MemoryLink } from "../api/types";
import { useBots } from "./BotDirectoryContext";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";

export function MemoryLinksPanel() {
  const bots = useBots();
  const [links, setLinks] = useState<MemoryLink[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    setBusy(true);
    try {
      setLinks(sortLinks(await api.memoryLinks()));
      setError(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setBusy(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const name = (id: string) => bots.find((bot) => bot.id === id)?.name;
  const now = Date.now();

  return (
    <div className="flex flex-col gap-3 p-3.5 text-xs">
      <div className="flex items-center justify-between px-0.5">
        <span className="text-xs font-medium text-foreground">
          记忆关联{links ? `（${links.length}）` : ""}
        </span>
        <Button variant="ghost" size="xs" disabled={busy} onClick={() => void load()}>
          <RefreshCw className="h-3 w-3" />
          {busy ? "刷新中…" : "刷新"}
        </Button>
      </div>

      {error && (
        <div role="alert" className="rounded-md border border-destructive/30 bg-destructive/10 px-3 py-2 text-destructive">
          {error}
        </div>
      )}

      {links === null ? (
        !error && <p className="px-0.5 text-muted-foreground">加载中…</p>
      ) : links.length === 0 ? (
        <p className="px-0.5 text-muted-foreground">暂无关联记忆。</p>
      ) : (
        <ol className="flex flex-col divide-y divide-border rounded-lg border border-border bg-card" aria-label="记忆关联">
          {links.map((link) => (
            <li key={`${link.a}|${link.b}`} data-recommended={link.recommended} className="flex flex-col gap-1 p-3">
              <div className="flex items-center justify-between gap-2">
                <span className="font-medium text-foreground">
                  {memoryLabel(link.a, name)} ↔ {memoryLabel(link.b, name)}
                </span>
                {link.recommended && <Badge variant="secondary">联动</Badge>}
              </div>
              <p className="text-[11px] text-muted-foreground">{linkReason(link, now)}</p>
            </li>
          ))}
        </ol>
      )}
    </div>
  );
}
