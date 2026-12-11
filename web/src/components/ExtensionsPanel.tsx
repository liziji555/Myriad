import { useCallback, useEffect, useRef, useState } from "react";
import { RefreshCw } from "lucide-react";
import { api } from "../api/client";
import { EXTENSIONS_CHANGED, mcpDot, mcpStatus, skillAudience } from "../api/extensions";
import type { Extensions } from "../api/types";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Separator } from "@/components/ui/separator";

interface Props {
  pendingReload?: boolean;
  onConsumeReload?(): void;
}

export function ExtensionsPanel({ pendingReload = false, onConsumeReload }: Props) {
  const [found, setFound] = useState<Extensions | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const loadedOnce = useRef(false);

  const load = useCallback(async () => {
    setBusy(true);
    try {
      setFound(await api.extensions());
      setError(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setBusy(false);
  }, []);

  const reload = useCallback(async () => {
    setBusy(true);
    setNotice(null);
    try {
      const next = await api.reloadExtensions();
      setFound(next);
      setError(null);
      const time = new Date().toLocaleTimeString("zh-CN", {
        hour: "2-digit",
        minute: "2-digit",
        hour12: false,
      });
      setNotice(`已热重载 · ${time}`);
      window.dispatchEvent(new Event(EXTENSIONS_CHANGED));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setBusy(false);
  }, []);

  useEffect(() => {
    if (pendingReload) {
      loadedOnce.current = true;
      onConsumeReload?.();
      void reload();
    } else if (!loadedOnce.current) {
      loadedOnce.current = true;
      void load();
    }
  }, [pendingReload, onConsumeReload, load, reload]);

  const connecting = found?.mcp.some((server) => server.state === "connecting") ?? false;
  useEffect(() => {
    if (!connecting) return;
    const timer = setTimeout(() => void load(), 2000);
    return () => clearTimeout(timer);
  }, [connecting, found, load]);

  if (!found) {
    return <div className="p-4 text-xs text-muted-foreground">{error ?? "加载中…"}</div>;
  }

  return (
    <div className="flex flex-col gap-4 p-3.5 text-xs">
      <div className="flex items-center justify-between gap-2 px-0.5">
        <span className="text-xs font-medium text-foreground">技能与 MCP</span>
        <div className="flex items-center gap-2">
          {notice && (
            <span className="text-[11px] text-muted-foreground" role="status">
              {notice}
            </span>
          )}
          <Button variant="outline" size="xs" disabled={busy} onClick={() => void reload()}>
            <RefreshCw className="h-3 w-3" />
            {busy ? "重载中…" : "热重载"}
          </Button>
        </div>
      </div>

      {error && (
        <div role="alert" className="rounded-md border border-destructive/30 bg-destructive/10 px-3 py-2 text-destructive">
          {error}
        </div>
      )}

      <section className="flex flex-col gap-2" aria-labelledby="sa-ext-skills">
        <div className="flex items-center justify-between px-0.5">
          <h3 id="sa-ext-skills" className="text-xs font-medium text-foreground">
            技能
          </h3>
          <span className="text-[11px] text-muted-foreground">{found.skills.length}</span>
        </div>
        {found.skills.length === 0 ? (
          <p className="px-0.5 text-muted-foreground">暂无技能。放入数据目录 skills/ 即可自动发现。</p>
        ) : (
          <ul className="flex flex-col divide-y divide-border rounded-lg border border-border bg-card" aria-label="技能">
            {found.skills.map((skill) => (
              <li key={skill.name} className="flex flex-col gap-1 p-3">
                <div className="flex items-center justify-between gap-2">
                  <span className="truncate font-medium text-foreground">{skill.name}</span>
                  <Badge variant="outline" className="shrink-0">
                    {skillAudience(skill)}
                  </Badge>
                </div>
                {skill.description && <p className="text-[11px] text-muted-foreground leading-relaxed">{skill.description}</p>}
              </li>
            ))}
          </ul>
        )}
        {found.skill_problems.map((problem) => (
          <p key={problem} className="text-[11px] text-destructive">
            未识别：{problem}
          </p>
        ))}
      </section>

      <Separator />

      <section className="flex flex-col gap-2" aria-labelledby="sa-ext-mcp">
        <div className="flex items-center justify-between px-0.5">
          <h3 id="sa-ext-mcp" className="text-xs font-medium text-foreground">
            MCP 服务
          </h3>
          <span className="text-[11px] text-muted-foreground">{found.mcp.length}</span>
        </div>
        {found.mcp.length === 0 ? (
          <p className="px-0.5 text-muted-foreground">暂无 MCP 服务。在 config.toml 配置 [mcp.*] 后点热重载。</p>
        ) : (
          <ul className="flex flex-col divide-y divide-border rounded-lg border border-border bg-card" aria-label="MCP 服务">
            {found.mcp.map((server) => (
              <li key={server.name} className="flex flex-col gap-1 p-3">
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-2 min-w-0">
                    <span className="sa-dot shrink-0" data-state={mcpDot(server)} aria-hidden="true" />
                    <span className="truncate font-medium text-foreground">{server.name}</span>
                  </div>
                  <Badge variant="secondary" className="shrink-0">
                    {mcpStatus(server)}
                  </Badge>
                </div>
                {server.error && <p className="text-[11px] text-destructive">{server.error}</p>}
                {server.tools.length > 0 && (
                  <p className="text-[11px] text-muted-foreground leading-relaxed">{server.tools.join(" · ")}</p>
                )}
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}
