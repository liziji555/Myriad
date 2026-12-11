import { useEffect, useRef, useState, type ReactNode } from "react";
import { Check, ChevronDown, Loader2 } from "lucide-react";
import { api } from "../api/client";
import { getCachedHarnesses, loadHarnesses } from "../api/harnessCache";
import { contextMeter, MODELS_CHANGED, TIERS } from "../api/models";
import { harnessChoices } from "../api/harnessPick";
import type { Bot, ContextUsage, Harness, HarnessProbe, ModelSettings, ModelTier, PermissionMode, Room } from "../api/types";
import { Icon } from "./Icon";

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
  /** 房间的入口 Bot：这里换的是它用的模型。 */
  host: Bot | null;
  /** 房间里有 Bot 正在回复：停下来之后重新看一次上下文用了多少。 */
  busy: boolean;
  onPermission(mode: PermissionMode): Promise<void>;
  onTier(tier: ModelTier): Promise<void>;
  /** 入口 Bot 不是主 Bot 时：直接换它用哪个 harness。 */
  onHarness(harness: Harness): Promise<void>;
  /** 入口是主 Bot 时：主 Bot 留在内置引擎派活，下一句交给跑这个 harness 的 Bot。 */
  onDelegate(probe: HarnessProbe): Promise<void>;
  onManageModels(): void;
}

/** 输入框下面那一行：这个房间的权限档位、执行引擎（Harness）和模型档位。 */
export function ComposerControls({ room, host, busy, onPermission, onTier, onHarness, onDelegate, onManageModels }: Props) {
  const [open, setOpen] = useState<"permission" | "model" | "engine" | null>(null);
  const [probes, setProbes] = useState<HarnessProbe[] | null>(() => getCachedHarnesses());
  const [pendingHarness, setPendingHarness] = useState<Harness | null>(null);
  const [pendingTier, setPendingTier] = useState<ModelTier | null>(null);
  const [pendingPermission, setPendingPermission] = useState<PermissionMode | null>(null);
  const [models, setModels] = useState<ModelSettings | null>(null);
  const [error, setError] = useState<string | null>(null);
  const root = useRef<HTMLDivElement>(null);

  // 挂载即静默预热本机 Harness 探测结果，点开引擎菜单时零等待、零高度跳动。
  useEffect(() => {
    let stale = false;
    loadHarnesses().then((list) => {
      if (!stale) setProbes(list);
    });
    return () => {
      stale = true;
    };
  }, []);

  // 一开始读一次；打开模型菜单、模型页保存之后再读：刚保存的马上看得到。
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
      className="sa-chip-option"
      onClick={onPick}
    >
      <span className="sa-chip-option-title flex items-center gap-1.5">
        {dot && (
          <span
            className={
              dot === "ok"
                ? "inline-block h-1.5 w-1.5 shrink-0 rounded-full bg-emerald-500"
                : "inline-block h-1.5 w-1.5 shrink-0 rounded-full bg-muted-foreground/40"
            }
            aria-hidden="true"
          />
        )}
        <span className="flex items-center gap-1.5 truncate">{title}</span>
        {selected && <Check className="ml-auto h-3.5 w-3.5 shrink-0 text-primary" aria-hidden="true" />}
      </span>
      <span className="sa-chip-option-note">{note}</span>
    </button>
  );

  return (
    <div className="sa-composer-controls" ref={root}>
      <div className="sa-chip-wrap">
        <button
          type="button"
          className="sa-chip"
          data-warn={effectivePermission === "full"}
          data-plan={effectivePermission === "plan"}
          data-switching={pendingPermission !== null}
          aria-haspopup="menu"
          aria-expanded={open === "permission"}
          title="这个房间里的 Bot 做事前问不问你"
          onClick={() => setOpen(open === "permission" ? null : "permission")}
        >
          {pendingPermission ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Icon name="shield" size={14} />}
          <span>{permission.label}</span>
          <ChevronDown
            className={`h-3 w-3 opacity-60 transition-transform duration-150 ${open === "permission" ? "rotate-180" : ""}`}
            aria-hidden="true"
          />
        </button>
        {open === "permission" && (
          <div className="sa-chip-menu" role="menu" aria-label="权限">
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
        <span className="sa-chip-error" role="alert">
          {error}
        </span>
      )}
      {meter && (
        <span className="sa-context" data-warn={meter.percent >= 80} title={meter.note} aria-label={meter.note}>
          上下文 {meter.percent}%
        </span>
      )}
      <div className="sa-chip-wrap sa-chip-wrap-end">
        <button
          type="button"
          className="sa-chip"
          disabled={!host}
          data-switching={pendingHarness !== null}
          aria-haspopup="menu"
          aria-expanded={open === "engine"}
          title={host ? (delegates ? "把下一句交给 Claude Code、Codex 这些外部 Agent" : `${host.name} 由谁来干活`) : undefined}
          onClick={() => setOpen(open === "engine" ? null : "engine")}
        >
          {pendingHarness ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Icon name="command" size={14} />}
          <span className="sa-chip-text">{delegates ? "派给…" : engineLabel}</span>
          {!delegates && engineVersion && <span className="sa-chip-tag">{engineVersion}</span>}
          <ChevronDown
            className={`h-3 w-3 opacity-60 transition-transform duration-150 ${open === "engine" ? "rotate-180" : ""}`}
            aria-hidden="true"
          />
        </button>
        {open === "engine" && host && (
          <div className="sa-chip-menu" role="menu" aria-label="harness">
            <p className="sa-menu-group">
              {delegates ? "下一句交给外部 Agent" : `${host.name} 由谁来干活`}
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
              <p className="sa-menu-empty">正在探测本机 CLI…</p>
            ) : choices.length === 0 ? (
              <p className="sa-menu-empty">没探测到 Claude Code、Codex 这些命令行。</p>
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
      <div className="sa-chip-wrap sa-chip-wrap-end">
        <button
          type="button"
          className="sa-chip"
          disabled={!host}
          data-switching={pendingTier !== null}
          aria-haspopup="menu"
          aria-expanded={open === "model"}
          title={host ? `${host.name} 用的模型` : undefined}
          onClick={() => setOpen(open === "model" ? null : "model")}
        >
          {pendingTier ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Icon name="bot" size={14} />}
          <span className="sa-chip-text">{modelLabel}</span>
          {builtin && tier && <span className="sa-chip-tag">{tier.label}</span>}
          <ChevronDown
            className={`h-3 w-3 opacity-60 transition-transform duration-150 ${open === "model" ? "rotate-180" : ""}`}
            aria-hidden="true"
          />
        </button>
        {open === "model" && host && (
          <div className="sa-chip-menu" role="menu" aria-label="模型">
            <p className="sa-menu-group">{host.name} 用的模型</p>
            {builtin ? (
              TIERS.map((item) =>
                option(
                  item.id,
                  item.id === effectiveTier,
                  <>
                    {models?.[item.id].model ?? "…"}
                    <span className="sa-chip-tag">{item.label}</span>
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
              <p className="sa-menu-empty">这个 Bot 交给 {modelLabel} 来干，模型在它自己那边设。</p>
            )}
            <button
              type="button"
              role="menuitem"
              className="sa-chip-option sa-chip-option-more"
              onClick={() => {
                setOpen(null);
                onManageModels();
              }}
            >
              接自己的模型、改三个档位…
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
