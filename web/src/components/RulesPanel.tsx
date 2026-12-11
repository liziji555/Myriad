import { useCallback, useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import { auditTime } from "../api/audit";
import { api } from "../api/client";
import { ruleKind, ruleRows, statChips, type RuleRow } from "../api/reflexStats";
import type { ReflexId } from "../api/types";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";

export function RulesPanel() {
  const [rows, setRows] = useState<RuleRow[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<ReflexId | "all" | null>(null);

  const load = useCallback(async () => {
    setBusy("all");
    try {
      const [rules, stats] = await Promise.all([api.listReflexes(), api.reflexStats()]);
      setRows(ruleRows(rules, stats));
      setError(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setBusy(null);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const act = async (id: ReflexId, run: () => Promise<unknown>) => {
    setBusy(id);
    try {
      await run();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    await load();
  };

  return (
    <div className="flex flex-col gap-3 p-3.5 text-xs">
      <div className="flex items-center justify-between px-0.5">
        <span className="text-xs font-medium text-foreground">
          反射规则{rows ? `（${rows.length}）` : ""}
        </span>
        <Button variant="ghost" size="xs" disabled={busy !== null} onClick={() => void load()}>
          <RefreshCw className="h-3 w-3" />
          {busy === "all" ? "刷新中…" : "刷新"}
        </Button>
      </div>

      {error && (
        <div role="alert" className="rounded-md border border-destructive/30 bg-destructive/10 px-3 py-2 text-destructive">
          {error}
        </div>
      )}

      {rows === null ? (
        !error && <p className="px-0.5 text-muted-foreground">加载中…</p>
      ) : rows.length === 0 ? (
        <p className="px-0.5 text-muted-foreground">暂无规则。</p>
      ) : (
        <ol className="flex flex-col divide-y divide-border rounded-lg border border-border bg-card" aria-label="规则命中">
          {rows.map((row) => {
            const { rule, stats } = row;
            const chips = statChips(row);
            return (
              <li
                key={rule.id}
                data-enabled={rule.enabled}
                className="flex flex-col gap-1.5 p-3"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="truncate font-medium text-foreground">{rule.name}</span>
                  <div className="flex items-center gap-1 shrink-0">
                    <Badge variant={rule.enabled ? "secondary" : "outline"}>{ruleKind(rule)}</Badge>
                    {!rule.enabled && <Badge variant="outline">已停用</Badge>}
                  </div>
                </div>
                <p className="text-[11px] text-muted-foreground tabular-nums">
                  {chips.length === 0 ? "未命中" : chips.map((c) => `${c.label} ${c.value}`).join(" · ")}
                  {stats.last_hit_at !== null && ` · ${auditTime(stats.last_hit_at)}`}
                </p>
                <div className="flex items-center gap-1.5 pt-0.5">
                  {rule.kind === "guard" && rule.enabled && (
                    <Button
                      variant="outline"
                      size="xs"
                      disabled={busy !== null}
                      title="累计 3 次误拦自动停用"
                      onClick={() => void act(rule.id, () => api.overrideReflex(rule.id))}
                    >
                      拦错了
                    </Button>
                  )}
                  <Button
                    variant="ghost"
                    size="xs"
                    disabled={busy !== null}
                    onClick={() => void act(rule.id, () => api.setReflexEnabled(rule.id, !rule.enabled))}
                  >
                    {rule.enabled ? "停用" : "启用"}
                  </Button>
                </div>
              </li>
            );
          })}
        </ol>
      )}
    </div>
  );
}
