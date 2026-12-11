import { useEffect, useState } from "react";
import { api } from "../api/client";
import type { SpendRow, UsageSummary } from "../api/types";
import { dailyBudget, money, spendDetail, tokens } from "../api/usage";
import { Badge } from "@/components/ui/badge";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { cn } from "@/lib/utils";

const REFRESH_MS = 15_000;

type BreakdownKey = "models" | "bots" | "tasks";

interface Props {
  refreshKey: number;
}

export function UsagePanel({ refreshKey }: Props) {
  const [summary, setSummary] = useState<UsageSummary | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [breakdown, setBreakdown] = useState<BreakdownKey>("models");

  useEffect(() => {
    let stale = false;
    const load = () =>
      api.usage().then(
        (next) => {
          if (stale) return;
          setSummary(next);
          setError(null);
        },
        (cause: unknown) => {
          if (!stale) setError(cause instanceof Error ? cause.message : String(cause));
        },
      );
    void load();
    const timer = setInterval(load, REFRESH_MS);
    return () => {
      stale = true;
      clearInterval(timer);
    };
  }, [refreshKey]);

  if (!summary) {
    return (
      <div className="p-4 text-xs text-muted-foreground">
        {error ? `加载失败：${error}` : "加载中…"}
      </div>
    );
  }

  const budget = dailyBudget(summary);
  const { currency, today } = summary;
  const peak = Math.max(...summary.days.map((day) => day.spend.cost), 0);

  const tabs: readonly { id: BreakdownKey; label: string; rows: readonly SpendRow[]; empty: string }[] = [
    { id: "models", label: "模型", rows: summary.models, empty: "今日暂无模型调用。" },
    { id: "bots", label: "队员", rows: summary.bots, empty: "今日暂无队员调用。" },
    { id: "tasks", label: "任务", rows: summary.tasks, empty: "今日暂无任务花费。" },
  ];
  const activeTab = tabs.find((t) => t.id === breakdown) ?? tabs[0]!;

  return (
    <div className="flex flex-col gap-3 p-3.5 text-xs">
      {error && (
        <div role="status" className="rounded-md border border-border bg-muted/50 px-3 py-2 text-[11px] text-muted-foreground">
          刷新失败，显示上次数据：{error}
        </div>
      )}

      {/* 今日花费 */}
      <Card data-level={budget.level}>
        <CardHeader className="pb-1.5">
          <div className="flex items-center justify-between gap-2">
            <CardTitle>今日花费</CardTitle>
            <Badge variant="outline">
              单任务 {summary.task_limit > 0 ? money(summary.task_limit, currency) : "不限"}
            </Badge>
          </div>
        </CardHeader>
        <CardContent className="flex flex-col gap-3">
          <div className="flex items-baseline gap-1.5 tabular-nums">
            <strong className="text-2xl font-semibold tracking-tight text-foreground">
              {today.cost.toFixed(2)}
            </strong>
            <span className="text-xs text-muted-foreground">{currency}</span>
            {summary.daily_limit > 0 && (
              <span className="text-xs text-muted-foreground">
                / {summary.daily_limit.toFixed(2)}
              </span>
            )}
            {budget.percent !== null && (
              <Badge
                variant={budget.level === "over" ? "destructive" : "secondary"}
                className="ml-auto tabular-nums"
              >
                {budget.percent}%
              </Badge>
            )}
          </div>

          {budget.percent !== null && (
            <div
              className="h-1.5 w-full overflow-hidden rounded-full bg-muted"
              role="progressbar"
              aria-label="今日预算占比"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={budget.percent}
            >
              <div
                className={cn(
                  "h-full rounded-full transition-all",
                  budget.level === "over" ? "bg-destructive" : "bg-primary",
                )}
                style={{ width: `${Math.min(budget.percent, 100)}%` }}
              />
            </div>
          )}

          <div className="grid grid-cols-3 gap-2 border-t border-border pt-2.5 tabular-nums">
            <div className="flex flex-col gap-0.5">
              <span className="text-[11px] text-muted-foreground">调用</span>
              <span className="font-medium text-foreground">{today.calls} 次</span>
            </div>
            <div className="flex flex-col gap-0.5">
              <span className="text-[11px] text-muted-foreground">输入</span>
              <span className="font-medium text-foreground">
                {tokens(today.input_tokens)}
                {today.cached_tokens > 0 ? ` (${tokens(today.cached_tokens)})` : ""}
              </span>
            </div>
            <div className="flex flex-col gap-0.5">
              <span className="text-[11px] text-muted-foreground">输出</span>
              <span className="font-medium text-foreground">{tokens(today.output_tokens)}</span>
            </div>
          </div>
        </CardContent>
      </Card>

      {/* 7 日趋势 */}
      <Card>
        <CardHeader className="pb-2">
          <div className="flex items-center justify-between gap-2">
            <CardTitle>近 7 天</CardTitle>
            <span className="text-[11px] text-muted-foreground tabular-nums">
              峰值 {money(peak, currency)}
            </span>
          </div>
        </CardHeader>
        <CardContent>
          <ol className="grid grid-cols-7 items-end gap-1.5" aria-label="最近 7 天花费">
            {summary.days.map((day, idx) => {
              const pct = peak > 0 ? Math.max((day.spend.cost / peak) * 100, day.spend.cost > 0 ? 8 : 0) : 0;
              const shortDate = day.label.length >= 5 ? day.label.slice(-5) : day.label;
              const isToday = idx === summary.days.length - 1;
              return (
                <li
                  key={day.key}
                  className="flex flex-col items-center gap-1"
                  title={`${day.label}：${money(day.spend.cost, currency)}（${spendDetail(day.spend)}）`}
                >
                  <div className="flex h-14 w-full items-end rounded bg-muted/60 p-0.5" aria-hidden="true">
                    <span
                      className={cn(
                        "w-full rounded-xs transition-all",
                        isToday ? "bg-primary" : "bg-muted-foreground/45",
                      )}
                      style={{ height: `${pct}%` }}
                    />
                  </div>
                  <span className={cn("text-[10px] tabular-nums", isToday ? "font-medium text-foreground" : "text-muted-foreground")}>
                    {isToday ? "今天" : shortDate}
                  </span>
                </li>
              );
            })}
          </ol>
        </CardContent>
      </Card>

      {/* 分类明细 */}
      <Card>
        <CardHeader className="pb-2">
          <div className="flex items-center justify-between gap-2">
            <CardTitle>今日明细</CardTitle>
            <div className="flex items-center gap-0.5 rounded-md border border-border bg-muted/50 p-0.5" role="tablist" aria-label="明细维度">
              {tabs.map((item) => (
                <button
                  key={item.id}
                  type="button"
                  role="tab"
                  aria-selected={breakdown === item.id}
                  onClick={() => setBreakdown(item.id)}
                  className={cn(
                    "rounded px-2 py-0.5 text-[11px] font-medium transition-colors cursor-pointer",
                    breakdown === item.id
                      ? "bg-background text-foreground shadow-xs"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  {item.label}
                </button>
              ))}
            </div>
          </div>
        </CardHeader>
        <CardContent>
          {activeTab.rows.length === 0 ? (
            <p className="py-2 text-xs text-muted-foreground">{activeTab.empty}</p>
          ) : (
            <ul className="flex flex-col divide-y divide-border">
              {activeTab.rows.map((row) => (
                <li key={row.key} className="flex flex-col gap-0.5 py-2 first:pt-0 last:pb-0">
                  <div className="flex items-center justify-between gap-2">
                    <span className="truncate font-medium text-foreground">{row.label}</span>
                    <span className="shrink-0 font-medium text-foreground tabular-nums">
                      {money(row.spend.cost, currency)}
                    </span>
                  </div>
                  <span className="text-[11px] text-muted-foreground tabular-nums">{spendDetail(row.spend)}</span>
                </li>
              ))}
            </ul>
          )}
        </CardContent>
      </Card>
    </div>
  );
}
