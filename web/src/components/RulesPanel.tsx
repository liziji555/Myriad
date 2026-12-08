import { useCallback, useEffect, useState } from "react";
import { auditTime } from "../api/audit";
import { api } from "../api/client";
import { ruleKind, ruleRows, statChips, toggled, type RuleRow } from "../api/reflexStats";
import type { ReflexId } from "../api/types";

/**
 * 右栏的「规则命中」页：每条反射规则亮了、拦了、放了、拦错了各多少次。
 * 拦截被你说拦错 3 次，或拦下后那一步照样失败 3 次，程序会自动停用它；停用的留在这里，可以重新打开。
 */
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
    <div className="sa-members">
      {error && (
        <p className="sa-form-error" role="alert">
          规则没拉到：{error}
        </p>
      )}
      {rows === null ? (
        !error && <p className="sa-panel-empty">正在加载…</p>
      ) : rows.length === 0 ? (
        <p className="sa-panel-empty">还没有规则。Bot 用 reflex 工具建的规则、失败免疫起草的规则都会列在这里。</p>
      ) : (
        <ol className="sa-audit" aria-label="规则命中">
          {rows.map((row) => {
            const { rule, stats } = row;
            const chips = statChips(row);
            return (
              <li key={rule.id} className="sa-audit-entry" data-enabled={rule.enabled}>
                <div className="sa-audit-head">
                  <span className="sa-audit-who">{rule.name}</span>
                  <span className="sa-row-meta">
                    {ruleKind(rule)}
                    {rule.enabled ? "" : " · 已停用"}
                  </span>
                </div>
                <p className="sa-audit-summary">
                  {chips.length === 0 ? "还没命中过" : chips.map((c) => `${c.label} ${c.value}`).join(" · ")}
                  {stats.last_hit_at !== null && ` · 最近 ${auditTime(stats.last_hit_at)}`}
                </p>
                <div className="sa-audit-buttons">
                  {rule.kind === "guard" && rule.enabled && (
                    <button
                      type="button"
                      className="sa-button sa-button-quiet"
                      disabled={busy !== null}
                      title="攒够 3 次自动停用"
                      onClick={() => void act(rule.id, () => api.overrideReflex(rule.id))}
                    >
                      拦错了
                    </button>
                  )}
                  <button
                    type="button"
                    className="sa-button sa-button-quiet"
                    disabled={busy !== null}
                    onClick={() => void act(rule.id, () => api.updateReflex(rule.id, toggled(rule)))}
                  >
                    {rule.enabled ? "停用" : "重新打开"}
                  </button>
                </div>
              </li>
            );
          })}
        </ol>
      )}
      <div className="sa-audit-buttons">
        <button type="button" className="sa-button sa-button-quiet" disabled={busy !== null} onClick={() => void load()}>
          {busy === "all" ? "正在刷新…" : "刷新"}
        </button>
      </div>
    </div>
  );
}
