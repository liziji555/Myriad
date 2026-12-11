import { useCallback, useEffect, useRef, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Download,
  RotateCcw,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Upload,
} from "lucide-react";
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
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Separator } from "@/components/ui/separator";

const MAX_VISIBLE_CANDIDATES = 3;

const MODE_OPTIONS: readonly { id: EvolutionMode; label: string; hint: string }[] = [
  { id: "off", label: "关", hint: "暂停自动提炼" },
  { id: "distill_only", label: "仅提炼", hint: "仅出草稿，手动拍板" },
  { id: "semi_auto", label: "半自动", hint: "过门后准备 5 单试用" },
];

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
      setGeneMessage(`已导出 ${pack.experiences.length} 条脱敏经验（${pack.sha256.slice(0, 10)}）`);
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
      setGeneMessage(`导入 ${report.imported} 条候选，跳过 ${report.skipped} 条`);
      setError(null);
      await load();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setBusy(null);
  };

  if (unavailable) {
    return (
      <div className="p-4 text-xs text-muted-foreground leading-relaxed">
        当前后端未启用 <code className="rounded bg-muted px-1 py-0.5 text-foreground">evolution</code>{" "}
        特性；对话内的「记住这条规矩」仍可直接使用。
      </div>
    );
  }

  const trialCandidate = candidates?.find((c) => c.state === "试用") ?? null;
  const pendingCandidates = (candidates ?? []).filter((c) => c.state === "候选");
  const activeExperiences = (experiences ?? []).filter((e) => e.state === "active");
  const retiredExperiences = (experiences ?? []).filter((e) => e.state === "retired").slice(0, 8);
  const totalAvoided = (experiences ?? []).reduce((sum, e) => sum + (e.cites ?? 0) + (e.wins ?? 0), 0);

  return (
    <div className="flex flex-col gap-4 p-3.5 text-xs">
      {error && (
        <div
          role="alert"
          className="rounded-md border border-destructive/30 bg-destructive/10 px-3 py-2 text-xs text-destructive"
        >
          {error}
        </div>
      )}

      {/* 1. 顶部简报 */}
      <Card>
        <CardHeader className="pb-2">
          <div className="flex items-center justify-between gap-2">
            <CardTitle className="flex items-center gap-1.5">
              <Sparkles className="h-3.5 w-3.5 text-muted-foreground" />
              进化状态
            </CardTitle>
            <div className="flex items-center gap-1.5 text-[11px] text-muted-foreground tabular-nums">
              <span>避坑 {totalAvoided}</span>
              <span>·</span>
              <span>规矩 {activeExperiences.length}</span>
              <span>·</span>
              <span>待审 {pendingCandidates.length}</span>
            </div>
          </div>
        </CardHeader>
        <CardContent className="flex flex-col gap-2.5">
          {trialCandidate ? (
            <div className="flex items-center justify-between gap-2 rounded-md border border-border bg-muted/50 px-2.5 py-2">
              <div className="flex flex-col gap-0.5">
                <span className="font-medium text-foreground">
                  试用中 · {trialCandidate.id}（{trialCandidate.trial_completed}/{trialCandidate.trial_target}）
                </span>
                <span className="text-[11px] text-muted-foreground">连续失败 2 次自动回滚</span>
              </div>
              <Button
                variant="destructive"
                size="xs"
                disabled={busy !== null}
                onClick={() => void act("rollback", () => evolveApi.rollbackTrial("用户在进化抽屉手动退回"))}
              >
                <RotateCcw className="h-3 w-3" />
                退回
              </Button>
            </div>
          ) : (
            <p className="text-xs text-muted-foreground">当前运行稳定正式版。</p>
          )}

          <div className="flex items-center gap-2">
            <Button
              variant="outline"
              size="sm"
              disabled={busy !== null}
              onClick={() =>
                void act("tidy", async () => {
                  const report = await evolveApi.sleepTidy();
                  setTidyResult(report);
                })
              }
            >
              {busy === "tidy" ? "整理中…" : "闲时整理"}
            </Button>
            {tidyResult && (
              <span className="text-[11px] text-muted-foreground">
                合并 {tidyResult.merged} · 停用 {tidyResult.disabled} · 归档 {tidyResult.archived}
              </span>
            )}
          </div>
        </CardContent>
      </Card>

      {/* 2. 待拍板的改进 */}
      <section className="flex flex-col gap-2" aria-label="待拍板的改进">
        <div className="flex items-center justify-between px-0.5">
          <h4 className="text-xs font-medium text-foreground">待拍板</h4>
          <span className="text-[11px] text-muted-foreground">{pendingCandidates.length} 条</span>
        </div>
        {candidates === null ? (
          <p className="px-0.5 text-xs text-muted-foreground">加载中…</p>
        ) : pendingCandidates.length === 0 ? (
          <p className="px-0.5 text-xs text-muted-foreground">暂无待审候选。</p>
        ) : (
          <div className="flex flex-col gap-2">
            {pendingCandidates.slice(0, MAX_VISIBLE_CANDIDATES).map((c) => {
              const expanded = expandedId === c.id;
              const detail = details[c.id];
              const rt = redteams[c.id];
              return (
                <Card key={c.id}>
                  <CardContent className="flex flex-col gap-2 pt-3">
                    <div className="flex items-center justify-between gap-2">
                      <span className="truncate font-medium text-foreground">
                        {c.item} / {c.entry}
                      </span>
                      <Badge variant="outline" className="shrink-0">
                        {c.id}
                      </Badge>
                    </div>
                    <p className="text-xs text-muted-foreground leading-relaxed">{c.note || "无说明"}</p>
                    {rt && (
                      <div className="flex items-center gap-1.5 text-[11px]">
                        {rt.passed ? (
                          <Badge variant="secondary" className="gap-1">
                            <ShieldCheck className="h-3 w-3" /> 红队通过
                          </Badge>
                        ) : (
                          <Badge variant="destructive" className="gap-1">
                            <ShieldAlert className="h-3 w-3" /> 红队拦截（{rt.findings.length}）
                          </Badge>
                        )}
                      </div>
                    )}
                    <div className="flex items-center gap-1.5 pt-0.5">
                      <Button variant="ghost" size="xs" onClick={() => void toggleDiff(c.id)}>
                        {expanded ? <ChevronDown className="h-3 w-3" /> : <ChevronRight className="h-3 w-3" />}
                        Diff
                      </Button>
                      <Button
                        size="xs"
                        disabled={busy !== null || Boolean(trialCandidate) || (rt ? !rt.passed : false)}
                        onClick={() => void act(`trial:${c.id}`, () => evolveApi.startTrial(c.id, 5))}
                      >
                        试用 5 单
                      </Button>
                      <Button
                        variant="outline"
                        size="xs"
                        disabled={busy !== null}
                        onClick={() => void act(`reject:${c.id}`, () => evolveApi.rejectCandidate(c.id, "用户在抽屉淘汰"))}
                      >
                        淘汰
                      </Button>
                    </div>
                    {expanded && detail && (
                      <div className="mt-1 rounded-md border border-border bg-muted/40 p-2 font-mono text-[11px] leading-relaxed whitespace-pre-wrap break-all text-muted-foreground">
                        {detail.diff.items.length === 0
                          ? "无字段差异"
                          : detail.diff.items.map((item) =>
                              item.entries.map((entry) => (
                                <div key={`${item.item}:${entry.key}`} className="mb-1.5 last:mb-0">
                                  <div className="font-semibold text-foreground">
                                    [{item.item}] {entry.label}
                                  </div>
                                  <div>- {formatDiffValue(entry.before)}</div>
                                  <div>+ {formatDiffValue(entry.after)}</div>
                                </div>
                              )),
                            )}
                      </div>
                    )}
                  </CardContent>
                </Card>
              );
            })}
          </div>
        )}
      </section>

      <Separator />

      {/* 3. 生效规矩与经验 */}
      <section className="flex flex-col gap-2" aria-label="生效的规矩与经验">
        <div className="flex items-center justify-between px-0.5">
          <h4 className="text-xs font-medium text-foreground">规矩与经验</h4>
          <span className="text-[11px] text-muted-foreground">{activeExperiences.length} 条生效</span>
        </div>
        {experiences === null ? (
          <p className="px-0.5 text-xs text-muted-foreground">加载中…</p>
        ) : activeExperiences.length === 0 && retiredExperiences.length === 0 ? (
          <p className="px-0.5 text-xs text-muted-foreground">暂无记录。</p>
        ) : (
          <div className="flex flex-col divide-y divide-border rounded-lg border border-border bg-card">
            {activeExperiences.map((exp) => (
              <div key={exp.id} className="flex items-start justify-between gap-2.5 p-2.5">
                <div className="flex min-w-0 flex-col gap-1">
                  <div className="flex items-center gap-1.5">
                    <Badge variant={exp.origin === "user" ? "default" : "secondary"}>
                      {exp.origin === "user" ? "规矩" : "经验"}
                    </Badge>
                    {exp.uses > 0 && (
                      <span className="text-[11px] text-muted-foreground tabular-nums">
                        {Math.round((exp.wins / exp.uses) * 100)}%（{exp.wins}/{exp.uses}）
                      </span>
                    )}
                  </div>
                  <p className="text-xs text-foreground leading-relaxed break-words">{exp.body}</p>
                </div>
                <Button
                  variant="ghost"
                  size="xs"
                  className="shrink-0"
                  disabled={busy !== null}
                  onClick={() => void act(`exp:${exp.id}`, () => evolveApi.setExperienceState(exp.id, "retired"))}
                >
                  停用
                </Button>
              </div>
            ))}
            {retiredExperiences.map((exp) => (
              <div key={exp.id} className="flex items-start justify-between gap-2.5 p-2.5 opacity-60">
                <div className="flex min-w-0 flex-col gap-1">
                  <Badge variant="outline" className="w-fit">
                    已停用
                  </Badge>
                  <p className="text-xs text-muted-foreground leading-relaxed break-words">{exp.body}</p>
                </div>
                <Button
                  variant="ghost"
                  size="xs"
                  className="shrink-0"
                  disabled={busy !== null}
                  onClick={() => void act(`exp:${exp.id}`, () => evolveApi.setExperienceState(exp.id, "active"))}
                >
                  恢复
                </Button>
              </div>
            ))}
          </div>
        )}
      </section>

      <Separator />

      {/* 4. 底部设置与基因包 */}
      {settings && (
        <section className="flex flex-col gap-3" aria-label="进化设置">
          <div className="flex items-center justify-between px-0.5">
            <h4 className="text-xs font-medium text-foreground">档位与迁移</h4>
            <span className="text-[11px] text-muted-foreground">
              {MODE_OPTIONS.find((m) => m.id === settings.mode)?.hint}
            </span>
          </div>

          <div
            className="grid grid-cols-3 gap-1 rounded-md border border-border bg-muted/50 p-1"
            role="radiogroup"
            aria-label="进化档位"
          >
            {MODE_OPTIONS.map((opt) => (
              <Button
                key={opt.id}
                role="radio"
                aria-checked={settings.mode === opt.id}
                variant={settings.mode === opt.id ? "default" : "ghost"}
                size="xs"
                className="w-full"
                disabled={busy !== null}
                onClick={() => void saveSettings({ ...settings, mode: opt.id })}
              >
                {opt.label}
              </Button>
            ))}
          </div>

          <form
            className="flex items-center gap-2"
            onSubmit={(event) => {
              event.preventDefault();
              const parsed = Number.parseFloat(budgetDraft);
              if (Number.isNaN(parsed)) {
                setError("请输入有效数字");
                return;
              }
              void saveSettings({ ...settings, daily_budget_usd: parsed });
            }}
          >
            <label className="shrink-0 text-xs text-muted-foreground" htmlFor="sa-evolve-budget">
              日预算 ($)
            </label>
            <Input
              id="sa-evolve-budget"
              type="number"
              min={0}
              max={100}
              step={0.1}
              value={budgetDraft}
              className="w-20"
              onChange={(event) => {
                setBudgetDraft(event.target.value);
                setSavedNotice(false);
              }}
            />
            <Button type="submit" variant="outline" size="sm" disabled={busy !== null}>
              保存
            </Button>
            {savedNotice && <span className="text-[11px] text-muted-foreground">已保存</span>}
          </form>

          <div className="flex items-center gap-2">
            <Button variant="outline" size="sm" disabled={busy !== null} onClick={() => void handleExportGene()}>
              <Download className="h-3.5 w-3.5" />
              导出基因包
            </Button>
            <Button
              variant="outline"
              size="sm"
              disabled={busy !== null}
              onClick={() => fileInputRef.current?.click()}
            >
              <Upload className="h-3.5 w-3.5" />
              导入基因包
            </Button>
            <input
              ref={fileInputRef}
              type="file"
              accept=".json,application/json"
              className="hidden"
              onChange={(event) => {
                const file = event.target.files?.[0];
                event.target.value = "";
                if (file) void handleImportGene(file);
              }}
            />
          </div>
          {geneMessage && <p className="text-[11px] text-muted-foreground">{geneMessage}</p>}
        </section>
      )}
    </div>
  );
}
