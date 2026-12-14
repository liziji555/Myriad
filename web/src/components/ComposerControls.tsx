import { useEffect, useRef, useState, type ReactNode } from "react";
import { Bot as BotIcon, Check, ChevronDown, Loader2, Shield, Terminal } from "lucide-react";
import { api } from "../api/client";
import { getCachedHarnesses, loadHarnesses } from "../api/harnessCache";
import { contextMeter, MODELS_CHANGED, TIERS } from "../api/models";
import { harnessChoices } from "../api/harnessPick";
import type { Bot, ContextUsage, Harness, HarnessProbe, ModelSettings, ModelTier, PermissionMode, Room } from "../api/types";
import { cn } from "@/lib/utils";

export const PERMISSIONS: readonly { id: PermissionMode; label: string; note: string }[] = [
  { id: "ask", label: "每次都问", note: "改工作目录外的文件、执行命令前先问你" },
  { id: "plan", label: "规划模式", note: "只读调研代码并提交实施方案，你批准后再自动切入执行" },
  { id: "full", label: "完全权限", note: "不问直接做，做了什么记在审计里。连着 GitHub、Telegram 的房间照样问" },
];

const HARNESS_NAMES: Record<Exclude<Bot["harness"], "builtin">, string> = {
  claude_code: "Claude Code",
  codex: "Codex",
  open_code: "OpenCode",
  gemini: "Gemini CLI",
  kimi: "Kimi Code",
  acp: "ACP Agent",
  command: "自定义命令",
};

interface Props {
  room: Room;
  host: Bot | null;
  busy: boolean;
  onPermission(mode: PermissionMode): Promise<void>;
  onTier(tier: ModelTier): Promise<void>;
  onHarness(harness: Harness): Promise<void>;
  onDelegate(probe: HarnessProbe): Promise<void>;
  onManageModels(): void;
}

/** 输入框底部控制栏：权限档位、执行引擎（Harness）、模型档位，预热缓存 + 乐观切换，零卡顿零跳动。 */
export function ComposerControls({ room, host, busy, onPermission, onTier, onHarness, onDelegate, onManageModels }: Props) {
  const [open, setOpen] = useState<"permission" | "model" | "engine" | null>(null);
  const [probes, setProbes] = useState<HarnessProbe[] | null>(() => getCachedHarnesses());
  const [pendingHarness, setPendingHarness] = useState<Harness | null>(null);
  const [pendingTier, setPendingTier] = useState<ModelTier | null>(null);
  const [pendingPermission, setPendingPermission] = useState<PermissionMode | null>(null);
  const [models, setModels] = useState<ModelSettings | null>(null);
  const [error, setError] = useState<string | null>(null);
  const root = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let stale = false;
    loadHarnesses().then((list) => {
      if (!stale) setProbes(list);
    });
    return () => {
      stale = true;
    };
  }, []);

  const [modelsAsked, setModelsAsked] = useState(0);
  useEffect(() => {
    const again = () => setModelsAsked((n) => n + 1);
    window.addEventListener(MODELS_CHANGED, again);
    return () => window.removeEventListener(MODELS_CHANGED, again);
  }, []);
  useEffect(() => {
    if (open === "model") setModelsAsked((n) => n + 1);
  }, [open]);
  useEffect(() => {
    let stale = false;
    api
      .models()
      .then((settings) => !stale && setModels(settings))
      .catch(() => !stale && setModels(null));
    return () => {
      stale = true;
    };
  }, [modelsAsked]);

  const [context, setContext] = useState<ContextUsage | null>(null);
  const revision = models?.revision;
  useEffect(() => {
    let stale = false;
    api
      .roomContext(room.id)
      .then((usage) => !stale && setContext(usage))
      .catch(() => !stale && setContext(null));
    return () => {
      stale = true;
    };
  }, [room.id, host?.id, host?.tier, host?.harness, host?.enabled, busy, revision]);
  const meter = context && contextMeter(context);

  useEffect(() => {
    if (!open) return;
    const close = (event: Event) => {
      if (event instanceof KeyboardEvent ? event.key === "Escape" : !root.current?.contains(event.target as Node)) {
        setOpen(null);
      }
    };
    document.addEventListener("mousedown", close);
    document.addEventListener("keydown", close);
    return () => {
      document.removeEventListener("mousedown", close);
      document.removeEventListener("keydown", close);
    };
  }, [open]);

  const pick = (action: Promise<void>, onFinally?: () => void) => {
    setError(null);
    setOpen(null);
    action
      .catch((cause: unknown) => setError(cause instanceof Error ? cause.message : String(cause)))
      .finally(() => onFinally?.());
  };

  const effectivePermission = pendingPermission ?? room.permission;
  const effectiveHarness = pendingHarness ?? host?.harness;
  const effectiveTier = pendingTier ?? host?.tier;

  const permission = PERMISSIONS.find((item) => item.id === effectivePermission) ?? PERMISSIONS[0];
  const builtin = effectiveHarness === "builtin";
  const tier = TIERS.find((item) => item.id === effectiveTier);
  const modelLabel = !host
    ? "没有 Bot"
    : !builtin
      ? HARNESS_NAMES[effectiveHarness as keyof typeof HARNESS_NAMES]
      : (models?.[effectiveTier ?? host.tier].model ?? `${tier?.label}档`);

  const choices = harnessChoices(probes ?? []);
  const delegates = host?.is_master ?? false;
  const engineLabel = !host
    ? null
    : builtin
      ? "内置引擎"
      : HARNESS_NAMES[effectiveHarness as keyof typeof HARNESS_NAMES];
  const engineVersion = probes?.find((p) => p.harness === effectiveHarness)?.version;

  const chipClass = (active: boolean, warn = false, switching = false) =>
    cn(
      "inline-flex h-7.5 max-w-[180px] items-center gap-1.5 rounded-full px-2.5 text-xs font-medium transition-all duration-150 active:scale-[0.97] cursor-pointer disabled:pointer-events-none disabled:opacity-45",
      active
        ? "bg-primary/12 text-primary"
        : warn
          ? "text-amber-600 hover:bg-amber-500/10 dark:text-amber-400"
          : "text-muted-foreground hover:bg-accent hover:text-foreground",
      switching && "opacity-75",
    );

  const option = (
    key: string,
    selected: boolean,
    title: ReactNode,
    note: string,
    onPick: () => void,
    disabled = false,
    dot?: "ok" | "off",
  ) => (
    <button
      key={key}
      type="button"
      role="menuitemradio"
      aria-checked={selected}
      disabled={disabled}
      onClick={onPick}
      className={cn(
        "flex w-full flex-col gap-0.5 rounded-lg px-2.5 py-2 text-left transition-colors duration-100 cursor-pointer disabled:pointer-events-none disabled:opacity-45",
        selected ? "bg-primary/12 text-foreground" : "hover:bg-accent",
      )}
    >
      <span className="flex w-full items-center gap-1.5 text-xs font-medium text-foreground">
        {dot && (
          <span
            className={cn("h-1.5 w-1.5 shrink-0 rounded-full", dot === "ok" ? "bg-emerald-500" : "bg-muted-foreground/40")}
            aria-hidden="true"
          />
        )}
        <span className="flex items-center gap-1.5 truncate">{title}</span>
        {selected && <Check className="ml-auto h-3.5 w-3.5 shrink-0 text-primary" aria-hidden="true" />}
      </span>
      <span className="text-[11px] leading-snug text-muted-foreground">{note}</span>
    </button>
  );

  return (
    <div className="flex min-w-0 flex-1 items-center gap-1" ref={root}>
      {/* 权限 */}
      <div className="relative">
        <button
          type="button"
          className={chipClass(open === "permission", effectivePermission === "full", pendingPermission !== null)}
          aria-haspopup="menu"
          aria-expanded={open === "permission"}
          title="这个房间里的 Bot 做事前问不问你"
          onClick={() => setOpen(open === "permission" ? null : "permission")}
        >
          {pendingPermission ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Shield className="h-3.5 w-3.5 shrink-0" />}
          <span className="truncate">{permission.label}</span>
          <ChevronDown
            className={cn("h-3 w-3 shrink-0 opacity-60 transition-transform duration-150", open === "permission" && "rotate-180")}
          />
        </button>
        {open === "permission" && (
          <div
            className="sa-menu-up absolute bottom-[calc(100%+8px)] left-0 z-30 w-64 rounded-xl border border-border p-1.5"
            role="menu"
            aria-label="权限"
          >
            {PERMISSIONS.map((item) =>
              option(item.id, item.id === effectivePermission, item.label, item.note, () => {
                if (item.id === room.permission) {
                  setOpen(null);
                  return;
                }
                setPendingPermission(item.id);
                pick(onPermission(item.id), () => setPendingPermission(null));
              }),
            )}
          </div>
        )}
      </div>

      {error && (
        <span className="truncate text-[11px] text-destructive" role="alert">
          {error}
        </span>
      )}

      <div className="ml-auto flex min-w-0 items-center gap-1">
        {meter && (
          <span
            className={cn(
              "hidden px-1.5 text-[11px] tabular-nums sm:inline",
              meter.percent >= 80 ? "text-amber-600 dark:text-amber-400" : "text-muted-foreground",
            )}
            title={meter.note}
            aria-label={meter.note}
          >
            上下文 {meter.percent}%
          </span>
        )}

        {/* Harness 执行引擎 */}
        <div className="relative">
          <button
            type="button"
            disabled={!host}
            className={chipClass(open === "engine", false, pendingHarness !== null)}
            aria-haspopup="menu"
            aria-expanded={open === "engine"}
            title={host ? (delegates ? "把下一句交给外部 CLI Agent" : `${host.name} 由谁来干活`) : undefined}
            onClick={() => setOpen(open === "engine" ? null : "engine")}
          >
            {pendingHarness ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Terminal className="h-3.5 w-3.5 shrink-0" />}
            <span className="truncate">{delegates ? "派给…" : engineLabel}</span>
            {!delegates && engineVersion && (
              <span className="hidden rounded bg-muted px-1 text-[10px] text-muted-foreground md:inline">
                {engineVersion}
              </span>
            )}
            <ChevronDown
              className={cn("h-3 w-3 shrink-0 opacity-60 transition-transform duration-150", open === "engine" && "rotate-180")}
            />
          </button>
          {open === "engine" && host && (
            <div
              className="sa-menu-up absolute right-0 bottom-[calc(100%+8px)] z-30 max-h-[60vh] w-72 overflow-y-auto rounded-xl border border-border p-1.5"
              role="menu"
              aria-label="harness"
            >
              <p className="px-2.5 py-1 text-[11px] font-medium text-muted-foreground">
                {delegates ? "下一句交给外部 Agent" : `${host.name} 执行引擎`}
              </p>
              {!delegates &&
                option(
                  "builtin",
                  builtin,
                  "内置引擎",
                  "直接调你接的模型，能用团队和记忆工具",
                  () => {
                    if (host.harness === "builtin") {
                      setOpen(null);
                      return;
                    }
                    setPendingHarness("builtin");
                    pick(onHarness("builtin"), () => setPendingHarness(null));
                  },
                  false,
                  "ok",
                )}
              {probes === null ? (
                <p className="px-2.5 py-2 text-[11px] text-muted-foreground">正在探测本机 CLI…</p>
              ) : choices.length === 0 ? (
                <p className="px-2.5 py-2 text-[11px] text-muted-foreground">未探测到 Claude Code、Codex 等外部 CLI。</p>
              ) : (
                choices.map((choice) =>
                  option(
                    choice.harness,
                    !delegates && effectiveHarness === choice.harness,
                    choice.label,
                    choice.note,
                    () => {
                      const probe = probes.find((p) => p.harness === choice.harness);
                      if (!probe) return;
                      if (!delegates && host.harness === choice.harness) {
                        setOpen(null);
                        return;
                      }
                      if (!delegates) setPendingHarness(choice.harness);
                      pick(delegates ? onDelegate(probe) : onHarness(choice.harness), () => setPendingHarness(null));
                    },
                    !choice.available,
                    choice.available ? "ok" : "off",
                  ),
                )
              )}
            </div>
          )}
        </div>

        {/* 模型档位 */}
        <div className="relative">
          <button
            type="button"
            disabled={!host}
            className={chipClass(open === "model", false, pendingTier !== null)}
            aria-haspopup="menu"
            aria-expanded={open === "model"}
            title={host ? `${host.name} 用的模型` : undefined}
            onClick={() => setOpen(open === "model" ? null : "model")}
          >
            {pendingTier ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <BotIcon className="h-3.5 w-3.5 shrink-0" />}
            <span className="truncate">{modelLabel}</span>
            {builtin && tier && (
              <span className="rounded bg-muted px-1 text-[10px] text-muted-foreground">{tier.label}</span>
            )}
            <ChevronDown
              className={cn("h-3 w-3 shrink-0 opacity-60 transition-transform duration-150", open === "model" && "rotate-180")}
            />
          </button>
          {open === "model" && host && (
            <div
              className="sa-menu-up absolute right-0 bottom-[calc(100%+8px)] z-30 w-68 rounded-xl border border-border p-1.5"
              role="menu"
              aria-label="模型"
            >
              <p className="px-2.5 py-1 text-[11px] font-medium text-muted-foreground">{host.name} 模型档位</p>
              {builtin ? (
                TIERS.map((item) =>
                  option(
                    item.id,
                    item.id === effectiveTier,
                    <>
                      <span className="truncate">{models?.[item.id].model ?? "…"}</span>
                      <span className="rounded bg-muted px-1 text-[10px] text-muted-foreground">{item.label}</span>
                    </>,
                    item.note,
                    () => {
                      if (item.id === host.tier) {
                        setOpen(null);
                        return;
                      }
                      setPendingTier(item.id);
                      pick(onTier(item.id), () => setPendingTier(null));
                    },
                  ),
                )
              ) : (
                <p className="px-2.5 py-2 text-[11px] text-muted-foreground">
                  由 {modelLabel} 接管执行，模型在其自身配置中设定。
                </p>
              )}
              <button
                type="button"
                role="menuitem"
                onClick={() => {
                  setOpen(null);
                  onManageModels();
                }}
                className="mt-1 flex w-full items-center justify-center rounded-lg border-t border-border/70 px-2.5 py-2 text-xs font-medium text-primary transition-colors hover:bg-accent cursor-pointer"
              >
                配置模型与 API Key…
              </button>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
