import { useEffect, useState, type FormEvent } from "react";
import { Palette, X } from "lucide-react";
import { api } from "../api/client";
import type { Bot, CreateBotRequest, Harness, HarnessProbe, ModelTier } from "../api/types";
import { AvatarStudioModal, type AvatarDraft } from "./AvatarStudio";
import { BotMascot } from "./BotMascot";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";

const HARNESSES: readonly { id: Harness; label: string }[] = [
  { id: "builtin", label: "直接调模型 API" },
  { id: "claude_code", label: "Claude Code CLI" },
  { id: "codex", label: "Codex CLI" },
  { id: "open_code", label: "OpenCode CLI" },
  { id: "gemini", label: "Gemini CLI" },
  { id: "kimi", label: "Kimi Code CLI" },
  { id: "acp", label: "ACP 通用 Agent" },
  { id: "command", label: "自定义命令" },
];

const TIERS: readonly { id: ModelTier; label: string }[] = [
  { id: "cheap", label: "便宜档" },
  { id: "mid", label: "中档" },
  { id: "strong", label: "强档" },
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

const selectClass =
  "flex h-8 w-full rounded-md border border-input bg-background px-2.5 text-xs text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40";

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
  const [probes, setProbes] = useState<readonly HarnessProbe[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    api.listHarnesses().then(
      (found) => alive && setProbes(found),
      () => {},
    );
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
          harness_command:
            harness === "acp" || harness === "command" ? command.trim() || undefined : undefined,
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
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-4"
      onMouseDown={(event) => event.target === event.currentTarget && !busy && !studioOpen && onClose()}
    >
      <div
        className="flex max-h-[88vh] w-full max-w-md flex-col overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground shadow-2xl"
        role="dialog"
        aria-modal="true"
        aria-label="新建 Bot"
      >
        <header className="flex items-center justify-between border-b border-border px-4 py-3">
          <h2 className="text-sm font-semibold text-foreground">新建 Bot</h2>
          <Button variant="ghost" size="icon" disabled={busy} onClick={onClose} aria-label="关闭">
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

        <form className="flex flex-col gap-3.5 overflow-y-auto p-4 text-xs" onSubmit={submit}>
          <div className="flex items-center gap-3 rounded-lg border border-border bg-card p-3">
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
            <div className="flex min-w-0 flex-1 flex-col gap-1">
              <strong className="truncate font-medium text-foreground">{name.trim() || "专属形象"}</strong>
              <Button variant="outline" size="xs" className="w-fit" onClick={() => setStudioOpen(true)}>
                <Palette className="h-3 w-3" />
                自定义形象
              </Button>
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-1.5" aria-label="快速角色模板">
            <span className="text-[11px] text-muted-foreground">模板：</span>
            {PRESETS.map((preset) => (
              <Button
                key={preset.name}
                variant="secondary"
                size="xs"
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
              </Button>
            ))}
          </div>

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

          <div className="grid grid-cols-2 gap-3">
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="sa-bot-harness">执行引擎</Label>
              <select
                id="sa-bot-harness"
                className={selectClass}
                value={harness}
                onChange={(e) => setHarness(e.target.value as Harness)}
              >
                {HARNESSES.map((item) => {
                  const p = probes.find((x) => x.harness === item.id);
                  const suffix = p ? (p.available ? " · 已安装" : " · 未检测到") : "";
                  return (
                    <option key={item.id} value={item.id}>
                      {item.label}
                      {suffix}
                    </option>
                  );
                })}
              </select>
            </div>

            {harness === "builtin" && (
              <div className="flex flex-col gap-1.5">
                <Label htmlFor="sa-bot-tier">模型档位</Label>
                <select
                  id="sa-bot-tier"
                  className={selectClass}
                  value={tier}
                  onChange={(e) => setTier(e.target.value as ModelTier)}
                >
                  {TIERS.map((t) => (
                    <option key={t.id} value={t.id}>
                      {t.label}
                    </option>
                  ))}
                </select>
              </div>
            )}
          </div>

          {activeProbe && harness !== "builtin" && (
            <p className="text-[11px] text-muted-foreground">
              {activeProbe.available
                ? `已探测：${activeProbe.path ?? activeProbe.program}${activeProbe.version ? `（${activeProbe.version}）` : ""}`
                : `未在 PATH 中检测到 ${activeProbe.program}，可填写自定义命令。`}
            </p>
          )}

          {(harness === "acp" || harness === "command") && (
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="sa-bot-cmd">启动命令</Label>
              <Input
                id="sa-bot-cmd"
                value={command}
                placeholder={harness === "acp" ? "gemini --experimental-acp" : "my-agent --json"}
                onChange={(e) => setCommand(e.target.value)}
              />
            </div>
          )}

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

          <label className="flex items-center gap-2 text-xs text-muted-foreground cursor-pointer">
            <input
              type="checkbox"
              checked={openChat}
              onChange={(e) => setOpenChat(e.target.checked)}
              className="h-3.5 w-3.5 rounded border-input"
            />
            <span>创建后直接进入 1 对 1 对话</span>
          </label>

          {error && (
            <div role="alert" className="rounded-md border border-destructive/30 bg-destructive/10 px-3 py-2 text-destructive">
              {error}
            </div>
          )}

          <div className="flex items-center justify-end gap-2 border-t border-border pt-3">
            <Button variant="outline" size="sm" disabled={busy} onClick={onClose}>
              取消
            </Button>
            <Button type="submit" size="sm" disabled={busy}>
              {busy ? "创建中…" : "创建 Bot"}
            </Button>
          </div>
        </form>
      </div>
    </div>
  );
}
