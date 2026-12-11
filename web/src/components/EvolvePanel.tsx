import { useCallback, useEffect, useRef, useState } from "react";
import {
  EVOLVE_CHANGED,
  evolveApi,
  formatDiffValue,
  isFeatureDisabled,
  type CandidateDetail,
  type EvolutionMode,
  type EvolutionSettings,
  type EvolveCandidate,
  type GeneImportReport,
  type GenePack,
  type RedTeamReport,
  type TidyReport,
} from "../api/evolve";
import type { Experience } from "../api/types";

const MAX_VISIBLE_CANDIDATES = 3;

const MODE_OPTIONS: readonly { id: EvolutionMode; label: string; hint: string }[] = [
  { id: "off", label: "关", hint: "暂停自动提炼与候选推荐" },
  { id: "distill_only", label: "仅提炼", hint: "只出草稿与建议，由你手动拍板" },
  { id: "semi_auto", label: "半自动", hint: "过红队与门禁后自动准备 5 单试用" },
];

/**
 * 右栏「进化」轻抽屉：4 块极简结构，默认不打扰主对话。
 * 1) 顶部简报条 + 试用态一键退回 + 闲时整理
 * 2) 待拍板的改进卡片（最多 3 条，可展开 Diff 与红队体检，支持「试用 5 单」与「淘汰」）
 * 3) 当前生效的规矩与经验（支持一键停用/恢复）
 */
export function EvolvePanel() {
  const [candidates, setCandidates] = useState<EvolveCandidate[] | null>(null);
  const [experiences, setExperiences] = useState<Experience[] | null>(null);
  const [settings, setSettings] = useState<EvolutionSettings | null>(null);
  const [budgetDraft, setBudgetDraft] = useState("1.00");
  const [savedNotice, setSavedNotice] = useState(false);
  const [unavailable, setUnavailable] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [expandedId, setExpandedId] = useState<string | null>(null);
  const [details, setDetails] = useState<Record<string, CandidateDetail>>({});
  const [redteams, setRedteams] = useState<Record<string, RedTeamReport>>({});
  const [tidyResult, setTidyResult] = useState<TidyReport | null>(null);
  const [geneMessage, setGeneMessage] = useState<string | null>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);

  const load = useCallback(async () => {
    setBusy("load");
    try {
      const [cands, exps, cfg] = await Promise.all([
        evolveApi.listCandidates(),
        evolveApi.listExperiences(),
        evolveApi.getSettings().catch(() => ({ mode: "distill_only" as const, daily_budget_usd: 1.0 })),
      ]);
      setCandidates(cands);
      setExperiences(exps);
      setSettings(cfg);
      setBudgetDraft(cfg.daily_budget_usd.toFixed(2));
      setUnavailable(false);
      setError(null);
    } catch (cause) {
      if (isFeatureDisabled(cause)) {
        setUnavailable(true);
        setError(null);
      } else {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    }
    setBusy(null);
  }, []);

  useEffect(() => {
    void load();
    const onChanged = () => void load();
    window.addEventListener(EVOLVE_CHANGED, onChanged);
    return () => window.removeEventListener(EVOLVE_CHANGED, onChanged);
  }, [load]);

  const toggleDiff = async (id: string) => {
    if (expandedId === id) {
      setExpandedId(null);
      return;
    }
    setExpandedId(id);
    if (!details[id]) {
      try {
        const detail = await evolveApi.getCandidate(id);
        setDetails((prev) => ({ ...prev, [id]: detail }));
      } catch (cause) {
        setError(cause instanceof Error ? cause.message : String(cause));
      }
    }
    if (!redteams[id]) {
      try {
        const report = await evolveApi.redteamCandidate(id);
        setRedteams((prev) => ({ ...prev, [id]: report }));
      } catch {
        // 红队体检失败不阻塞 Diff 展示
      }
    }
  };

  const act = async (key: string, fn: () => Promise<unknown>) => {
    setBusy(key);
    try {
      await fn();
      setError(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    await load();
  };

  const saveSettings = async (next: EvolutionSettings) => {
    setBusy("settings");
    setSavedNotice(false);
    try {
      const saved = await evolveApi.saveSettings(next);
      setSettings(saved);
      setBudgetDraft(saved.daily_budget_usd.toFixed(2));
      setSavedNotice(true);
      setError(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setBusy(null);
  };

  const handleExportGene = async () => {
    setBusy("export");
    setGeneMessage(null);
    try {
      const pack = await evolveApi.exportGenePack();
      const blob = new Blob([JSON.stringify(pack, null, 2)], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = `myriad-gene-pack-${pack.sha256.slice(0, 8)}.json`;
      a.click();
      URL.revokeObjectURL(url);
      setGeneMessage(`已导出脱敏基因包（${pack.experiences.length} 条经验，SHA-256: ${pack.sha256.slice(0, 12)}）`);
      setError(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setBusy(null);
  };

  const handleImportGene = async (file: File) => {
    setBusy("import");
    setGeneMessage(null);
    try {
      const text = await file.text();
      const pack = JSON.parse(text) as GenePack;
      const report: GeneImportReport = await evolveApi.importGenePack(pack);
      setGeneMessage(`已导入基因包：新增 ${report.imported} 条候选经验，跳过 ${report.skipped} 条（未改写现行配置）`);
      setError(null);
      await load();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setBusy(null);
  };

  if (unavailable) {
    return (
      <div className="sa-members">
        <p className="sa-panel-empty">
          当前后端是默认极简内核，未启用高级自进化接口。你仍可在对话中直接纠正 Bot 并点击「记住这条规矩」；如需完整候选试用与闲时整理，请使用带{" "}
          <code>evolution</code> 特性的构建启动。
        </p>
      </div>
    );
  }

  const trialCandidate = candidates?.find((c) => c.state === "试用") ?? null;
  const pendingCandidates = (candidates ?? []).filter((c) => c.state === "候选");
  const activeExperiences = (experiences ?? []).filter((e) => e.state === "active");
  const retiredExperiences = (experiences ?? []).filter((e) => e.state === "retired").slice(0, 8);
  const totalAvoided = (experiences ?? []).reduce((sum, e) => sum + (e.cites ?? 0) + (e.wins ?? 0), 0);

  return (
    <div className="sa-members">
      {error && (
        <p className="sa-form-error" role="alert">
          进化数据同步失败：{error}
        </p>
      )}

      {/* 1. 顶部简报条 */}
      <section className="sa-audit-entry" aria-label="进化状态简报">
        <div className="sa-audit-head">
          <span className="sa-audit-who">进化简报</span>
          <span className="sa-row-meta">
            已避坑 {totalAvoided} 次 · 生效规矩 {activeExperiences.length} · 待拍板 {pendingCandidates.length}
          </span>
        </div>
        <p className="sa-audit-summary">
          {trialCandidate
            ? `正在试用候选 ${trialCandidate.id}（已完成 ${trialCandidate.trial_completed}/${trialCandidate.trial_target} 单，连续失败 2 次将自动回滚）`
            : "当前运行稳定正式版，无试用中的候选改动。"}
        </p>
        <div className="sa-audit-buttons">
          {trialCandidate && (
            <button
              type="button"
              className="sa-button"
              disabled={busy !== null}
              onClick={() => void act("rollback", () => evolveApi.rollbackTrial("用户在进化抽屉手动退回"))}
            >
              立即退回
            </button>
          )}
          <button
            type="button"
            className="sa-button sa-button-quiet"
            disabled={busy !== null}
            onClick={() =>
              void act("tidy", async () => {
                const report = await evolveApi.sleepTidy();
                setTidyResult(report);
              })
            }
          >
            {busy === "tidy" ? "整理中…" : "闲时整理"}
          </button>
        </div>
        {tidyResult && (
          <p className="sa-row-meta" style={{ marginTop: 6 }}>
            已整理：合并 {tidyResult.merged} 条重复、停用 {tidyResult.disabled} 条低胜率、归档 {tidyResult.archived}{" "}
            条过期（保护 {tidyResult.untouched_user_rules} 条你定的规矩未动）。
          </p>
        )}
      </section>

      {/* 2. 待拍板的改进卡片（最多 3 条） */}
      <section aria-label="待拍板的改进">
        <div className="sa-audit-head" style={{ margin: "12px 0 6px" }}>
          <span className="sa-audit-who">待你拍板的改进</span>
          <span className="sa-row-meta">最多显示 {MAX_VISIBLE_CANDIDATES} 条</span>
        </div>
        {candidates === null ? (
          <p className="sa-panel-empty">正在加载…</p>
        ) : pendingCandidates.length === 0 ? (
          <p className="sa-panel-empty">目前没有待拍板的候选改进。</p>
        ) : (
          <ol className="sa-audit">
            {pendingCandidates.slice(0, MAX_VISIBLE_CANDIDATES).map((c) => {
              const expanded = expandedId === c.id;
              const detail = details[c.id];
              const rt = redteams[c.id];
              return (
                <li key={c.id} className="sa-audit-entry">
                  <div className="sa-audit-head">
                    <span className="sa-audit-who">
                      {c.item} / {c.entry}
                    </span>
                    <span className="sa-row-meta">
                      {c.id} · {c.method}
                    </span>
                  </div>
                  <p className="sa-audit-summary">{c.note || "无变更说明"}</p>
                  {rt && (
                    <p className="sa-row-meta" style={{ marginBottom: 6 }}>
                      {rt.passed
                        ? "红队体检：通过"
                        : `红队预警（${rt.findings.length}）：${rt.findings.map((f) => f.message).join("；")}`}
                    </p>
                  )}
                  <div className="sa-audit-buttons">
                    <button
                      type="button"
                      className="sa-button sa-button-quiet"
                      onClick={() => void toggleDiff(c.id)}
                    >
                      {expanded ? "收起改动" : "看改动 Diff"}
                    </button>
                    <button
                      type="button"
                      className="sa-button"
                      disabled={busy !== null || Boolean(trialCandidate) || (rt ? !rt.passed : false)}
                      title={trialCandidate ? "已有候选正在试用中" : "开启 5 单试用模式，连续失败 2 次自动回滚"}
                      onClick={() => void act(`trial:${c.id}`, () => evolveApi.startTrial(c.id, 5))}
                    >
                      试用 5 单
                    </button>
                    <button
                      type="button"
                      className="sa-button sa-button-quiet"
                      disabled={busy !== null}
                      onClick={() => void act(`reject:${c.id}`, () => evolveApi.rejectCandidate(c.id, "用户在抽屉淘汰"))}
                    >
                      淘汰
                    </button>
                  </div>
                  {expanded && detail && (
                    <div className="sa-row-meta" style={{ marginTop: 8, whiteSpace: "pre-wrap", wordBreak: "break-word" }}>
                      {detail.diff.items.length === 0 ? (
                        <p>无字段差异</p>
                      ) : (
                        detail.diff.items.map((item) =>
                          item.entries.map((entry) => (
                            <div key={`${item.item}:${entry.key}`} style={{ marginBottom: 6 }}>
                              <strong>
                                [{item.item}] {entry.label}
                              </strong>
                              <div>- {formatDiffValue(entry.before)}</div>
                              <div>+ {formatDiffValue(entry.after)}</div>
                            </div>
                          )),
                        )
                      )}
                    </div>
                  )}
                </li>
              );
            })}
          </ol>
        )}
      </section>

      {/* 3. 当前生效的规矩与经验 */}
      <section aria-label="生效的规矩与经验">
        <div className="sa-audit-head" style={{ margin: "12px 0 6px" }}>
          <span className="sa-audit-who">生效的规矩与经验</span>
          <span className="sa-row-meta">{activeExperiences.length} 条</span>
        </div>
        {experiences === null ? (
          <p className="sa-panel-empty">正在加载…</p>
        ) : activeExperiences.length === 0 && retiredExperiences.length === 0 ? (
          <p className="sa-panel-empty">还没有经验记录。在对话中纠正 Bot 时点击「记住这条规矩」即可立即生效。</p>
        ) : (
          <ol className="sa-audit">
            {activeExperiences.map((exp) => (
              <li key={exp.id} className="sa-audit-entry" data-enabled="true">
                <div className="sa-audit-head">
                  <span className="sa-audit-who">{exp.origin === "user" ? "你定的规矩" : "学到的经验"}</span>
                  <span className="sa-row-meta">
                    {exp.uses > 0 ? `胜率 ${Math.round((exp.wins / exp.uses) * 100)}%（${exp.wins}/${exp.uses}）` : "尚未命中"}
                  </span>
                </div>
                <p className="sa-audit-summary">{exp.body}</p>
                <div className="sa-audit-buttons">
                  <button
                    type="button"
                    className="sa-button sa-button-quiet"
                    disabled={busy !== null}
                    onClick={() => void act(`exp:${exp.id}`, () => evolveApi.setExperienceState(exp.id, "retired"))}
                  >
                    停用
                  </button>
                </div>
              </li>
            ))}
            {retiredExperiences.map((exp) => (
              <li key={exp.id} className="sa-audit-entry" data-enabled="false">
                <div className="sa-audit-head">
                  <span className="sa-audit-who">{exp.origin === "user" ? "你定的规矩" : "学到的经验"}</span>
                  <span className="sa-row-meta">已停用</span>
                </div>
                <p className="sa-audit-summary">{exp.body}</p>
                <div className="sa-audit-buttons">
                  <button
                    type="button"
                    className="sa-button sa-button-quiet"
                    disabled={busy !== null}
                    onClick={() => void act(`exp:${exp.id}`, () => evolveApi.setExperienceState(exp.id, "active"))}
                  >
                    恢复
                  </button>
                </div>
              </li>
            ))}
          </ol>
        )}
      </section>

      {/* 4. 底部设置栏：进化档位 + 每日预算上限 */}
      {settings && (
        <section className="sa-audit-entry" style={{ marginTop: 14 }} aria-label="进化档位与预算设置">
          <div className="sa-audit-head">
            <span className="sa-audit-who">进化设置</span>
            <span className="sa-row-meta">
              {MODE_OPTIONS.find((m) => m.id === settings.mode)?.hint ?? ""}
            </span>
          </div>
          <div className="sa-audit-buttons" role="radiogroup" aria-label="进化档位" style={{ marginTop: 6 }}>
            {MODE_OPTIONS.map((opt) => (
              <button
                key={opt.id}
                type="button"
                role="radio"
                aria-checked={settings.mode === opt.id}
                className={settings.mode === opt.id ? "sa-button" : "sa-button sa-button-quiet"}
                disabled={busy !== null}
                title={opt.hint}
                onClick={() => void saveSettings({ ...settings, mode: opt.id })}
              >
                {opt.label}
              </button>
            ))}
          </div>
          <form
            style={{ display: "flex", alignItems: "center", gap: 8, marginTop: 10 }}
            onSubmit={(event) => {
              event.preventDefault();
              const parsed = Number.parseFloat(budgetDraft);
              if (Number.isNaN(parsed)) {
                setError("请输入有效的数字预算");
                return;
              }
              void saveSettings({ ...settings, daily_budget_usd: parsed });
            }}
          >
            <label className="sa-row-meta" htmlFor="sa-evolve-budget">
              每日预算上限 ($)
            </label>
            <input
              id="sa-evolve-budget"
              type="number"
              min={0}
              max={100}
              step={0.1}
              value={budgetDraft}
              onChange={(event) => {
                setBudgetDraft(event.target.value);
                setSavedNotice(false);
              }}
              style={{ width: 76, padding: "4px 6px" }}
            />
            <button type="submit" className="sa-button sa-button-quiet" disabled={busy !== null}>
              保存
            </button>
            {savedNotice && <span className="sa-row-meta">已保存</span>}
          </form>
          <div className="sa-audit-buttons" style={{ marginTop: 10 }}>
            <button
              type="button"
              className="sa-button sa-button-quiet"
              disabled={busy !== null}
              onClick={() => void handleExportGene()}
            >
              {busy === "export" ? "导出中…" : "导出基因包"}
            </button>
            <button
              type="button"
              className="sa-button sa-button-quiet"
              disabled={busy !== null}
              onClick={() => fileInputRef.current?.click()}
            >
              {busy === "import" ? "导入中…" : "导入基因包"}
            </button>
            <input
              ref={fileInputRef}
              type="file"
              accept=".json,application/json"
              style={{ display: "none" }}
              onChange={(event) => {
                const file = event.target.files?.[0];
                event.target.value = "";
                if (file) void handleImportGene(file);
              }}
            />
          </div>
          {geneMessage && (
            <p className="sa-row-meta" style={{ marginTop: 6 }}>
              {geneMessage}
            </p>
          )}
        </section>
      )}
    </div>
  );
}
