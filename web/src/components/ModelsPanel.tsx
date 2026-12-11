import { useEffect, useState } from "react";
import { Plus, RefreshCw, Trash2 } from "lucide-react";
import { api } from "../api/client";
import {
  KINDS,
  MODELS_CHANGED,
  TIERS,
  draftOf,
  keepsKey,
  draftProblem,
  providerInput,
  saveRequest,
  type ModelsDraft,
  type ProviderDraft,
} from "../api/models";
import type { ModelTier, ProviderKind, TestModelResult, TierChoice } from "../api/types";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Separator } from "@/components/ui/separator";

const selectClass =
  "flex h-8 w-full rounded-md border border-input bg-background px-2.5 text-xs text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40";

export function ModelsPanel() {
  const [draft, setDraft] = useState<ModelsDraft | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState(false);
  const [busy, setBusy] = useState(false);
  const [testing, setTesting] = useState<ModelTier | null>(null);
  const [results, setResults] = useState<Partial<Record<ModelTier, TestModelResult>>>({});

  const load = () => {
    setError(null);
    setSaved(false);
    setResults({});
    api
      .models()
      .then((settings) => setDraft(draftOf(settings)))
      .catch((cause: unknown) => setError(cause instanceof Error ? cause.message : String(cause)));
  };
  useEffect(load, []);

  if (!draft) {
    return <div className="p-4 text-xs text-muted-foreground">{error ?? "加载中…"}</div>;
  }

  const change = (next: ModelsDraft) => {
    setDraft(next);
    setSaved(false);
    setResults({});
  };
  const setProvider = (index: number, patch: Partial<ProviderDraft>) => {
    const old = draft.providers[index].name.trim();
    const providers = draft.providers.map((p, i) => (i === index ? { ...p, ...patch } : p));
    const next = { ...draft, providers };
    const name = patch.name?.trim();
    if (name !== undefined && name !== old) {
      for (const { id } of TIERS) {
        if (next[id].provider === old) next[id] = { ...next[id], provider: name };
      }
    }
    change(next);
  };
  const setTier = (tier: ModelTier, patch: Partial<TierChoice>) =>
    change({ ...draft, [tier]: { ...draft[tier], ...patch } });

  const problem = draftProblem(draft);

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      setDraft(draftOf(await api.saveModels(saveRequest(draft))));
      setSaved(true);
      window.dispatchEvent(new Event(MODELS_CHANGED));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setBusy(false);
  };

  const test = async (tier: ModelTier) => {
    const choice = draft[tier];
    const provider = draft.providers.find((p) => p.name.trim() === choice.provider);
    if (!provider) return;
    setTesting(tier);
    let result: TestModelResult;
    try {
      result = await api.testModel({ provider: providerInput(provider), model: choice.model });
    } catch (cause) {
      result = { ok: false, message: cause instanceof Error ? cause.message : String(cause) };
    }
    setResults((old) => ({ ...old, [tier]: result }));
    setTesting(null);
  };

  return (
    <div className="flex flex-col gap-4 p-3.5 text-xs">
      <section className="flex flex-col gap-2.5" aria-labelledby="sa-models-providers">
        <div className="flex items-center justify-between px-0.5">
          <h3 id="sa-models-providers" className="text-xs font-medium text-foreground">
            模型服务
          </h3>
          <Button
            variant="outline"
            size="xs"
            onClick={() =>
              change({
                ...draft,
                providers: [
                  ...draft.providers,
                  { name: "", kind: "openai_compat", base_url: "", api_key: "", has_key: false, saved: false, saved_url: null },
                ],
              })
            }
          >
            <Plus className="h-3 w-3" />
            添加
          </Button>
        </div>

        {draft.providers.map((provider, index) => (
          <Card key={index}>
            <CardContent className="flex flex-col gap-2.5 pt-3">
              <div className="grid grid-cols-2 gap-2">
                <div className="flex flex-col gap-1">
                  <Label>名称</Label>
                  <Input
                    value={provider.name}
                    maxLength={24}
                    spellCheck={false}
                    placeholder="deepseek"
                    disabled={provider.saved}
                    onChange={(event) => setProvider(index, { name: event.target.value })}
                  />
                </div>
                <div className="flex flex-col gap-1">
                  <Label>接口协议</Label>
                  <select
                    className={selectClass}
                    value={provider.kind}
                    onChange={(event) => setProvider(index, { kind: event.target.value as ProviderKind })}
                  >
                    {KINDS.map(({ id, label }) => (
                      <option key={id} value={id}>
                        {label}
                      </option>
                    ))}
                  </select>
                </div>
              </div>
              <div className="flex flex-col gap-1">
                <Label>Base URL</Label>
                <Input
                  value={provider.base_url}
                  spellCheck={false}
                  placeholder={KINDS.find((kind) => kind.id === provider.kind)?.hint}
                  onChange={(event) => setProvider(index, { base_url: event.target.value })}
                />
              </div>
              <div className="flex flex-col gap-1">
                <Label>API Key</Label>
                <Input
                  type="password"
                  value={provider.api_key}
                  autoComplete="off"
                  placeholder={
                    keepsKey(provider) ? "已保存，留空不变" : provider.has_key ? "地址已改，请重填" : "输入 API Key"
                  }
                  onChange={(event) => setProvider(index, { api_key: event.target.value })}
                />
              </div>
              <div className="flex justify-end">
                <Button
                  variant="ghost"
                  size="xs"
                  className="text-destructive hover:text-destructive"
                  onClick={() => change({ ...draft, providers: draft.providers.filter((_, i) => i !== index) })}
                >
                  <Trash2 className="h-3 w-3" />
                  删除
                </Button>
              </div>
            </CardContent>
          </Card>
        ))}
      </section>

      <Separator />

      <section className="flex flex-col gap-2.5" aria-labelledby="sa-models-tiers">
        <h3 id="sa-models-tiers" className="px-0.5 text-xs font-medium text-foreground">
          档位映射
        </h3>
        {TIERS.map(({ id, label, note }) => {
          const choice = draft[id];
          const result = results[id];
          return (
            <Card key={id}>
              <CardHeader className="pb-2">
                <div className="flex items-center justify-between gap-2">
                  <CardTitle>{label}</CardTitle>
                  <span className="text-[11px] text-muted-foreground">{note}</span>
                </div>
              </CardHeader>
              <CardContent className="flex flex-col gap-2">
                <div className="grid grid-cols-2 gap-2">
                  <select
                    className={selectClass}
                    aria-label={`${label} 服务`}
                    value={choice.provider}
                    onChange={(event) => setTier(id, { provider: event.target.value })}
                  >
                    {!draft.providers.some((p) => p.name.trim() === choice.provider) && <option value="">选择服务</option>}
                    {draft.providers
                      .filter((p) => p.name.trim() !== "")
                      .map((p) => (
                        <option key={p.name} value={p.name.trim()}>
                          {p.name.trim()}
                        </option>
                      ))}
                  </select>
                  <Input
                    aria-label={`${label} 模型`}
                    value={choice.model}
                    spellCheck={false}
                    placeholder="模型 ID"
                    onChange={(event) => setTier(id, { model: event.target.value })}
                  />
                </div>
                <div className="flex items-center justify-between gap-2">
                  <Button
                    variant="outline"
                    size="xs"
                    disabled={testing !== null || choice.model.trim() === ""}
                    onClick={() => void test(id)}
                  >
                    {testing === id ? "测试中…" : "连通测试"}
                  </Button>
                  {result && (
                    <Badge variant={result.ok ? "secondary" : "destructive"} className="max-w-[200px] truncate">
                      {result.ok ? `正常：${result.message}` : `失败：${result.message}`}
                    </Badge>
                  )}
                </div>
              </CardContent>
            </Card>
          );
        })}
      </section>

      {(error ?? problem) && (
        <div role="alert" className="rounded-md border border-destructive/30 bg-destructive/10 px-3 py-2 text-destructive">
          {error ?? problem}
        </div>
      )}

      <div className="flex items-center gap-2">
        <Button size="sm" disabled={busy || problem !== null} onClick={() => void save()}>
          {busy ? "保存中…" : "保存配置"}
        </Button>
        <Button variant="outline" size="sm" disabled={busy} onClick={load}>
          <RefreshCw className="h-3 w-3" />
          重置
        </Button>
        {saved && <span className="text-[11px] text-muted-foreground">已保存</span>}
      </div>
    </div>
  );
}
