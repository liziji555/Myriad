import { useEffect, useState, type FormEvent } from "react";
import { Check, Palette, Sparkles, X } from "lucide-react";
import { getCachedHarnesses, loadHarnesses } from "../api/harnessCache";
import type { Bot, CreateBotRequest, Harness, HarnessProbe, ModelTier } from "../api/types";
import { AvatarStudioModal, type AvatarDraft } from "./AvatarStudio";
import { BotMascot } from "./BotMascot";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";
import { cn } from "@/lib/utils";

const HARNESSES: readonly { id: Harness; label: string; short: string }[] = [
  { id: "builtin", label: "内置模型 API", short: "内置 API" },
  { id: "claude_code", label: "Claude Code CLI", short: "Claude Code" },
  { id: "codex", label: "Codex CLI", short: "Codex" },
  { id: "open_code", label: "OpenCode CLI", short: "OpenCode" },
  { id: "gemini", label: "Gemini CLI", short: "Gemini CLI" },
  { id: "kimi", label: "Kimi Code CLI", short: "Kimi Code" },
  { id: "acp", label: "ACP 通用 Agent", short: "ACP Agent" },
  { id: "command", label: "自定义命令", short: "自定义命令" },
];

const TIERS: readonly { id: ModelTier; label: string; hint: string }[] = [
  { id: "cheap", label: "便宜档", hint: "轻量快答" },
  { id: "mid", label: "中档", hint: "日常主力" },
  { id: "strong", label: "强档", hint: "复杂推理" },
];

const PRESETS: readonly {
  name: string;
  role: string;
  persona: string;
  tier: ModelTier;
  shape: string;
  color: string;
}[] = [
  {
    name: "前端专家",
    role: "界面与交互",
    persona: "负责界面设计、React/TypeScript 组件实现与交互细节打磨，注重视觉整洁与响应式体验。",
    tier: "strong",
    shape: "cloud",
    color: "blue",
  },
  {
    name: "后端工匠",
    role: "架构与服务",
    persona: "负责服务端架构、API 设计、并发安全与单元测试，修改后主动运行验证。",
    tier: "strong",
    shape: "hex",
    color: "blue",
  },
  {
    name: "代码审查",
    role: "质量把关",
    persona: "负责审查代码改动、边界条件、安全隐患与性能问题，给出直接可落地的改进建议。",
    tier: "mid",
    shape: "hex",
    color: "green",
  },
  {
    name: "资料调研",
    role: "情报检索",
    persona: "负责快速检索代码库与公开资料，提炼结构化结论与来源，不凭印象猜测。",
    tier: "mid",
    shape: "teardrop",
    color: "cyan",
  },
];

interface Props {
  onCreate(body: CreateBotRequest, openChat: boolean): Promise<Bot>;
  onClose(): void;
}

export function BotCreateModal({ onCreate, onClose }: Props) {
  const [previewId] = useState(() => `draft-${Math.random().toString(36).slice(2, 8)}`);
  const [name, setName] = useState("");
  const [role, setRole] = useState("");
  const [persona, setPersona] = useState("");
  const [tier, setTier] = useState<ModelTier>("mid");
  const [harness, setHarness] = useState<Harness>("builtin");
  const [command, setCommand] = useState("");
  const [avatar, setAvatar] = useState<AvatarDraft>({
    avatar_shape: "",
    avatar_color: "",
    avatar_image: "",
  });
  const [studioOpen, setStudioOpen] = useState(false);
  const [openChat, setOpenChat] = useState(true);
  const [probes, setProbes] = useState<readonly HarnessProbe[]>(() => getCachedHarnesses() ?? []);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    loadHarnesses().then((found) => {
      if (alive) setProbes(found);
    });
    return () => {
      alive = false;
    };
  }, []);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !busy && !studioOpen) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, studioOpen, onClose]);

  const activeProbe = probes.find((p) => p.harness === harness);
  const needsCommand = harness === "acp" || harness === "command";

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (busy) return;
    if (!name.trim()) {
      setError("请填写 Bot 名称。");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await onCreate(
        {
          name: name.trim(),
          role: role.trim() || undefined,
          persona: persona.trim(),
          tier,
          harness,
          harness_command: needsCommand ? command.trim() || undefined : undefined,
          avatar_shape: avatar.avatar_shape || undefined,
          avatar_color: avatar.avatar_color || undefined,
          avatar_image: avatar.avatar_image || undefined,
        },
        openChat,
      );
      onClose();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="sa-backdrop-animate fixed inset-0 z-50 flex items-center justify-center bg-black/40 p-4"
      onMouseDown={(event) => event.target === event.currentTarget && !busy && !studioOpen && onClose()}
    >
      <div
        className="sa-modal-animate flex max-h-[88vh] w-full max-w-[496px] flex-col overflow-hidden rounded-2xl border border-border/80 bg-popover text-popover-foreground"
        role="dialog"
        aria-modal="true"
        aria-label="新建 Bot"
      >
        <header className="flex items-center justify-between px-6 pt-5 pb-3.5">
          <div>
            <h2 className="text-[15px] font-semibold tracking-tight text-foreground">新建 Bot</h2>
            <p className="mt-0.5 text-[11.5px] text-muted-foreground">选择形象、执行引擎与职责分工</p>
          </div>
          <Button variant="ghost" size="icon" className="rounded-full" disabled={busy} onClick={onClose} aria-label="关闭">
            <X className="h-4 w-4" />
          </Button>
        </header>

        {studioOpen && (
          <AvatarStudioModal
            botId={previewId}
            botName={name.trim() || "新 Bot"}
            initial={avatar}
            onSave={(draft) => setAvatar(draft)}
            onClose={() => setStudioOpen(false)}
          />
        )}

        <form className="flex flex-col gap-4 overflow-y-auto px-6 pb-5 text-xs" onSubmit={submit}>
          {/* 形象预览 + 快速模板 */}
          <div className="flex items-center gap-3.5 rounded-xl bg-muted/65 p-3.5">
            <BotMascot
              id={previewId}
              name={name.trim() || "新 Bot"}
              shape={avatar.avatar_shape}
              color={avatar.avatar_color}
              image={avatar.avatar_image}
              state="idle"
              size={52}
              gaze
              interactive
            />
            <div className="flex min-w-0 flex-1 flex-col gap-1.5">
              <div className="flex items-center justify-between gap-2">
                <strong className="truncate text-[13px] font-medium text-foreground">
                  {name.trim() || "专属形象"}
                </strong>
                <Button
                  type="button"
                  variant="outline"
                  size="xs"
                  className="shrink-0 rounded-full"
                  onClick={() => setStudioOpen(true)}
                >
                  <Palette className="h-3 w-3" />
                  自定义形象
                </Button>
              </div>
              <div className="flex flex-wrap items-center gap-1.5" aria-label="快速角色模板">
                <span className="inline-flex items-center gap-1 text-[11px] text-muted-foreground">
                  <Sparkles className="h-3 w-3" />
                  模板
                </span>
                {PRESETS.map((preset) => (
                  <button
                    key={preset.name}
                    type="button"
                    className={cn(
                      "rounded-full px-2.5 py-0.5 text-[11px] font-medium transition-colors cursor-pointer",
                      name === preset.name
                        ? "bg-primary text-primary-foreground"
                        : "bg-background/80 text-muted-foreground hover:bg-background hover:text-foreground",
                    )}
                    onClick={() => {
                      setName(preset.name);
                      setRole(preset.role);
                      setPersona(preset.persona);
                      setTier(preset.tier);
                      setAvatar({
                        avatar_shape: preset.shape,
                        avatar_color: preset.color,
                        avatar_image: "",
                      });
                    }}
                  >
                    {preset.name}
                  </button>
                ))}
              </div>
            </div>
          </div>

          {/* 名称与职责 */}
          <div className="grid grid-cols-2 gap-3">
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="sa-bot-name">名称</Label>
              <Input
                id="sa-bot-name"
                autoFocus
                maxLength={24}
                value={name}
                placeholder="例如：前端专家"
                onChange={(e) => setName(e.target.value)}
              />
            </div>
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="sa-bot-role">职责（可选）</Label>
              <Input
                id="sa-bot-role"
                maxLength={24}
                value={role}
                placeholder="例如：界面与交互"
                onChange={(e) => setRole(e.target.value)}
              />
            </div>
          </div>

          {/* 执行引擎（可视化分段卡片，取代原生 select 跳动） */}
          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between">
              <Label>执行引擎（Harness）</Label>
              <span className="text-[11px] text-muted-foreground">绿点表示本机已安装</span>
            </div>
            <div className="grid grid-cols-2 gap-1.5 sm:grid-cols-4" role="radiogroup" aria-label="执行引擎">
              {HARNESSES.map((item) => {
                const probe = probes.find((x) => x.harness === item.id);
                const selected = harness === item.id;
                const available = item.id === "builtin" || Boolean(probe?.available);
                return (
                  <button
                    key={item.id}
                    type="button"
                    role="radio"
                    aria-checked={selected}
                    onClick={() => setHarness(item.id)}
                    className={cn(
                      "group relative flex items-center gap-1.5 rounded-lg border px-2.5 py-2 text-left text-[11.5px] font-medium transition-all duration-150 cursor-pointer",
                      selected
                        ? "border-primary/70 bg-primary/10 text-primary shadow-xs"
                        : "border-border/80 bg-background/60 text-foreground/85 hover:border-border hover:bg-accent",
                    )}
                  >
                    <span
                      className={cn(
                        "h-1.5 w-1.5 shrink-0 rounded-full transition-colors",
                        available ? "bg-emerald-500" : "bg-muted-foreground/35",
                      )}
                      aria-hidden="true"
                    />
                    <span className="truncate">{item.short}</span>
                    {selected && <Check className="ml-auto h-3 w-3 shrink-0 text-primary" aria-hidden="true" />}
                  </button>
                );
              })}
            </div>
          </div>

          {/* 平滑折叠：内置引擎 -> 模型档位 */}
          <div className="sa-collapse" data-open={harness === "builtin"}>
            <div className="sa-collapse-inner">
              <div className="flex flex-col gap-1.5 pb-0.5">
                <Label>模型档位</Label>
                <div className="grid grid-cols-3 gap-1.5 rounded-xl bg-muted/65 p-1" role="radiogroup" aria-label="模型档位">
                  {TIERS.map((t) => {
                    const selected = tier === t.id;
                    return (
                      <button
                        key={t.id}
                        type="button"
                        role="radio"
                        aria-checked={selected}
                        onClick={() => setTier(t.id)}
                        className={cn(
                          "flex flex-col items-center justify-center rounded-lg py-1.5 transition-all duration-150 cursor-pointer",
                          selected
                            ? "bg-background text-foreground shadow-xs"
                            : "text-muted-foreground hover:text-foreground",
                        )}
                      >
                        <span className="text-[12px] font-medium">{t.label}</span>
                        <span className="text-[10.5px] opacity-70">{t.hint}</span>
                      </button>
                    );
                  })}
                </div>
              </div>
            </div>
          </div>

          {/* 平滑折叠：外部 CLI 探测状态 */}
          <div className="sa-collapse" data-open={Boolean(activeProbe && harness !== "builtin")}>
            <div className="sa-collapse-inner">
              {activeProbe && (
                <p className="rounded-lg bg-muted/65 px-3 py-2 text-[11.5px] text-muted-foreground">
                  {activeProbe.available
                    ? `已探测：${activeProbe.path ?? activeProbe.program}${activeProbe.version ? `（${activeProbe.version}）` : ""}`
                    : `未在 PATH 中检测到 ${activeProbe.program}，可稍后安装或在下方填写启动命令。`}
                </p>
              )}
            </div>
          </div>

          {/* 平滑折叠：ACP / 自定义启动命令 */}
          <div className="sa-collapse" data-open={needsCommand}>
            <div className="sa-collapse-inner">
              <div className="flex flex-col gap-1.5 pt-0.5">
                <Label htmlFor="sa-bot-cmd">启动命令</Label>
                <Input
                  id="sa-bot-cmd"
                  value={command}
                  placeholder={harness === "acp" ? "gemini --experimental-acp" : "my-agent --json"}
                  onChange={(e) => setCommand(e.target.value)}
                />
              </div>
            </div>
          </div>

          {/* 人设与分工 */}
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="sa-bot-persona">人设与分工（可选）</Label>
            <Textarea
              id="sa-bot-persona"
              rows={3}
              value={persona}
              placeholder="简述它擅长什么、如何协作…"
              onChange={(e) => setPersona(e.target.value)}
            />
          </div>

          <label className="flex items-center gap-2 text-xs text-muted-foreground cursor-pointer select-none">
            <input
              type="checkbox"
              checked={openChat}
              onChange={(e) => setOpenChat(e.target.checked)}
              className="h-3.5 w-3.5 rounded border-input accent-primary"
            />
            <span>创建后直接进入 1 对 1 对话</span>
          </label>

          {error && (
            <div role="alert" className="rounded-lg border border-destructive/30 bg-destructive/10 px-3 py-2 text-destructive">
              {error}
            </div>
          )}

          <div className="flex items-center justify-end gap-2 pt-2">
            <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={onClose}>
              取消
            </Button>
            <Button type="submit" size="sm" className="px-4" disabled={busy}>
              {busy ? "创建中…" : "创建 Bot"}
            </Button>
          </div>
        </form>
      </div>
    </div>
  );
}
