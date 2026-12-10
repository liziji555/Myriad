import { useEffect, useRef, useState, type ReactNode } from "react";
import { api } from "../api/client";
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

/** 输入框下面那一行：这个房间的权限档位，和入口 Bot 用的模型。 */
export function ComposerControls({ room, host, busy, onPermission, onTier, onHarness, onDelegate, onManageModels }: Props) {
  const [open, setOpen] = useState<"permission" | "model" | "engine" | null>(null);
  const [probes, setProbes] = useState<HarnessProbe[] | null>(null);
  // 探测要在本机跑一遍各家命令行：第一次打开菜单时才探。
  useEffect(() => {
    if (open !== "engine" || probes) return;
    let stale = false;
    api
      .listHarnesses()
      .then((list) => !stale && setProbes(list))
      .catch(() => !stale && setProbes([]));
    return () => {
      stale = true;
    };
  }, [open, probes]);
  const [models, setModels] = useState<ModelSettings | null>(null);
  const [error, setError] = useState<string | null>(null);
  const root = useRef<HTMLDivElement>(null);

  // 一开始读一次；打开模型菜单、模型页保存之后再读：刚保存的马上看得到。
  // 只开关权限菜单不用读；菜单关上也不用读。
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
  // 跟着设置的版本走，不跟着每次读回来的新对象走：同一份设置读几遍不用重新算。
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

  const pick = (action: Promise<void>) => {
    setError(null);
    setOpen(null);
    action.catch((cause: unknown) => setError(cause instanceof Error ? cause.message : String(cause)));
  };

  const permission = PERMISSIONS.find((item) => item.id === room.permission) ?? PERMISSIONS[0];
  const builtin = host?.harness === "builtin";
  const tier = TIERS.find((item) => item.id === host?.tier);
  const modelLabel = !host
    ? "没有 Bot"
    : !builtin
      ? HARNESS_NAMES[host.harness as keyof typeof HARNESS_NAMES]
      : (models?.[host.tier].model ?? `${tier?.label}档`);

  const choices = harnessChoices(probes ?? []);
  const delegates = host?.is_master ?? false;
  const engineLabel = !host ? null : builtin ? "内置" : HARNESS_NAMES[host.harness as keyof typeof HARNESS_NAMES];
  const engineVersion = probes?.find((p) => p.harness === host?.harness)?.version;

  const option = (
    key: string,
    selected: boolean,
    title: ReactNode,
    note: string,
    onPick: () => void,
    disabled = false,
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
      <span className="sa-chip-option-title">{title}</span>
      <span className="sa-chip-option-note">{note}</span>
    </button>
  );

  return (
    <div className="sa-composer-controls" ref={root}>
      <div className="sa-chip-wrap">
        <button
          type="button"
          className="sa-chip"
          data-warn={room.permission === "full"}
          data-plan={room.permission === "plan"}
          aria-haspopup="menu"
          aria-expanded={open === "permission"}
          title="这个房间里的 Bot 做事前问不问你"
          onClick={() => setOpen(open === "permission" ? null : "permission")}
        >
          <Icon name="shield" size={14} />
          {permission.label}
        </button>
        {open === "permission" && (
          <div className="sa-chip-menu" role="menu" aria-label="权限">
            {PERMISSIONS.map((item) =>
              option(item.id, item.id === room.permission, item.label, item.note, () => pick(onPermission(item.id))),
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
          aria-haspopup="menu"
          aria-expanded={open === "engine"}
          title={host ? (delegates ? "把下一句交给 Claude Code、Codex 这些外部 Agent" : `${host.name} 由谁来干活`) : undefined}
          onClick={() => setOpen(open === "engine" ? null : "engine")}
        >
          <Icon name="command" size={14} />
          <span className="sa-chip-text">{delegates ? "派给…" : engineLabel}</span>
          {!delegates && engineVersion && <span className="sa-chip-tag">{engineVersion}</span>}
        </button>
        {open === "engine" && host && (
          <div className="sa-chip-menu" role="menu" aria-label="harness">
            <p className="sa-menu-group">
              {delegates ? "下一句交给外部 Agent" : `${host.name} 由谁来干活`}
            </p>
            {!delegates &&
              option("builtin", builtin, "内置", "直接调你接的模型，能用团队和记忆工具", () =>
                builtin ? setOpen(null) : pick(onHarness("builtin")),
              )}
            {probes === null ? (
              <p className="sa-menu-empty">正在看本机装了哪些…</p>
            ) : choices.length === 0 ? (
              <p className="sa-menu-empty">没探测到 Claude Code、Codex 这些命令行。</p>
            ) : (
              choices.map((choice) =>
                option(
                  choice.harness,
                  !delegates && host.harness === choice.harness,
                  choice.label,
                  choice.note,
                  () => {
                    const probe = probes.find((p) => p.harness === choice.harness);
                    if (!probe) return;
                    // 选的就是现在用的：不动，免得把档案里配好的启动命令清掉。
                    if (!delegates && host.harness === choice.harness) setOpen(null);
                    else pick(delegates ? onDelegate(probe) : onHarness(choice.harness));
                  },
                  !choice.available,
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
          aria-haspopup="menu"
          aria-expanded={open === "model"}
          title={host ? `${host.name} 用的模型` : undefined}
          onClick={() => setOpen(open === "model" ? null : "model")}
        >
          <Icon name="bot" size={14} />
          <span className="sa-chip-text">{modelLabel}</span>
          {builtin && tier && <span className="sa-chip-tag">{tier.label}</span>}
        </button>
        {open === "model" && host && (
          <div className="sa-chip-menu" role="menu" aria-label="模型">
            <p className="sa-menu-group">{host.name} 用的模型</p>
            {builtin ? (
              TIERS.map((item) =>
                option(
                  item.id,
                  item.id === host.tier,
                  <>
                    {models?.[item.id].model ?? "…"}
                    <span className="sa-chip-tag">{item.label}</span>
                  </>,
                  item.note,
                  () => pick(onTier(item.id)),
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
