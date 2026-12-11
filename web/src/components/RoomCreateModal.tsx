import { useEffect, useState, type FormEvent } from "react";
import { Plus, X } from "lucide-react";
import type { Bot, BotId, CreateRoomRequest, Discussion, Room } from "../api/types";
import { BotAvatar } from "./BotAvatar";
import { DISCUSSIONS } from "./MembersPanel";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { cn } from "@/lib/utils";

const MIN_ROOM_MEMBERS = 2;
const MAX_ROOM_MEMBERS = 6;

interface Props {
  bots: readonly Bot[];
  defaultMasterId: BotId | null;
  onCreate(body: CreateRoomRequest): Promise<Room>;
  onOpenNewBot(): void;
  onClose(): void;
}

const selectClass =
  "flex h-9 w-full rounded-lg border border-input bg-background px-3 text-xs text-foreground transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/35";

export function RoomCreateModal({ bots, defaultMasterId, onCreate, onOpenNewBot, onClose }: Props) {
  const enabledBots = bots.filter((b) => b.enabled);
  const initialSelected = enabledBots.slice(0, Math.min(2, enabledBots.length)).map((b) => b.id);
  const pickBestHost = (ids: readonly BotId[], mode: Discussion, preferred?: BotId | null): BotId | null => {
    const isEligible = (id: BotId) => {
      if (!ids.includes(id)) return false;
      if (mode !== "lead") return true;
      const b = enabledBots.find((item) => item.id === id);
      return b?.harness === "builtin";
    };
    if (preferred && isEligible(preferred)) return preferred;
    if (defaultMasterId && isEligible(defaultMasterId)) return defaultMasterId;
    return ids.find(isEligible) ?? ids[0] ?? null;
  };
  const initialDiscussion: Discussion =
    initialSelected.length >= 2 &&
    initialSelected.some((id) => enabledBots.find((b) => b.id === id)?.harness === "builtin")
      ? "lead"
      : "normal";
  const [name, setName] = useState("");
  const [selectedIds, setSelectedIds] = useState<BotId[]>(initialSelected);
  const [hostId, setHostId] = useState<BotId | null>(() =>
    pickBestHost(initialSelected, initialDiscussion, defaultMasterId),
  );
  const [discussion, setDiscussion] = useState<Discussion>(initialDiscussion);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !busy) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

  const toggleMember = (id: BotId) => {
    setSelectedIds((prev) => {
      const next = prev.includes(id)
        ? prev.filter((item) => item !== id)
        : prev.length >= MAX_ROOM_MEMBERS
          ? prev
          : [...prev, id];
      if (next === prev) return prev;
      const hasBuiltin = next.some((mid) => enabledBots.find((b) => b.id === mid)?.harness === "builtin");
      let nextMode = discussion;
      if (next.length >= 2 && discussion === "normal" && hasBuiltin) {
        nextMode = "lead";
        setDiscussion("lead");
      }
      setHostId((cur) => pickBestHost(next, nextMode, cur));
      return next;
    });
  };

  const changeDiscussion = (nextMode: Discussion) => {
    setDiscussion(nextMode);
    setHostId((cur) => pickBestHost(selectedIds, nextMode, cur));
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (busy) return;
    if (!name.trim()) {
      setError("请填写群聊名称。");
      return;
    }
    if (selectedIds.length < MIN_ROOM_MEMBERS || selectedIds.length > MAX_ROOM_MEMBERS) {
      setError(`请选择 ${MIN_ROOM_MEMBERS}–${MAX_ROOM_MEMBERS} 位 Bot。`);
      return;
    }
    const effectiveHost = hostId ?? selectedIds[0];
    const hostBot = enabledBots.find((b) => b.id === effectiveHost);
    if (selectedIds.length >= 2 && discussion === "lead" && hostBot && hostBot.harness !== "builtin") {
      setError("「派活」模式需要内置 API Bot 接话，请更换主控或协作模式。");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await onCreate({
        name: name.trim(),
        member_bot_ids: selectedIds,
        host_bot_id: effectiveHost,
        discussion,
      });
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
      onMouseDown={(event) => event.target === event.currentTarget && !busy && onClose()}
    >
      <div
        className="sa-modal-animate flex max-h-[85vh] w-full max-w-[480px] flex-col overflow-hidden rounded-2xl border border-border/80 bg-popover text-popover-foreground"
        role="dialog"
        aria-modal="true"
        aria-label="新建群聊"
      >
        <header className="flex items-center justify-between px-6 pt-5 pb-3.5">
          <div>
            <h2 className="text-[15px] font-semibold tracking-tight text-foreground">新建群聊</h2>
            <p className="mt-0.5 text-[11.5px] text-muted-foreground">拉入 2–6 位 Bot 共同协作</p>
          </div>
          <Button variant="ghost" size="icon" className="rounded-full" disabled={busy} onClick={onClose} aria-label="关闭">
            <X className="h-4 w-4" />
          </Button>
        </header>

        <form className="flex flex-col gap-4 overflow-y-auto px-6 pb-5 text-xs" onSubmit={submit}>
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="sa-room-name">房间名称</Label>
            <Input
              id="sa-room-name"
              autoFocus
              maxLength={60}
              value={name}
              placeholder="例如：前端组、代码审查室"
              onChange={(e) => setName(e.target.value)}
            />
          </div>

          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between">
              <Label>
                选择成员（{selectedIds.length} / {MIN_ROOM_MEMBERS}–{MAX_ROOM_MEMBERS}）
              </Label>
              <Button
                type="button"
                variant="ghost"
                size="xs"
                className="rounded-full"
                onClick={() => {
                  onClose();
                  onOpenNewBot();
                }}
              >
                <Plus className="h-3 w-3" />
                新建 Bot
              </Button>
            </div>
            {enabledBots.length < MIN_ROOM_MEMBERS && (
              <p className="text-[11px] text-muted-foreground">
                群聊需至少 {MIN_ROOM_MEMBERS} 位可用 Bot（当前 {enabledBots.length} 位）。
              </p>
            )}
            {enabledBots.length > 0 && (
              <ul className="flex max-h-48 flex-col divide-y divide-border/70 overflow-y-auto rounded-xl border border-border bg-card">
                {enabledBots.map((bot) => {
                  const checked = selectedIds.includes(bot.id);
                  return (
                    <li key={bot.id}>
                      <label
                        className={cn(
                          "flex items-center gap-2.5 px-3.5 py-2.5 cursor-pointer transition-colors duration-150",
                          checked ? "bg-primary/8" : "hover:bg-accent",
                        )}
                      >
                        <input
                          type="checkbox"
                          checked={checked}
                          onChange={() => toggleMember(bot.id)}
                          className="h-3.5 w-3.5 rounded border-input accent-primary"
                        />
                        <BotAvatar id={bot.id} name={bot.name} size={24} />
                        <span className="flex min-w-0 flex-1 flex-col">
                          <strong className="truncate font-medium text-foreground">{bot.name}</strong>
                          <small className="truncate text-[11px] text-muted-foreground">
                            {bot.role || bot.persona.split("\n")[0]}
                          </small>
                        </span>
                        {bot.harness !== "builtin" && <Badge variant="outline">{bot.harness}</Badge>}
                      </label>
                    </li>
                  );
                })}
              </ul>
            )}
          </div>

          <div className="sa-collapse" data-open={selectedIds.length >= 2}>
            <div className="sa-collapse-inner">
              <div className="grid grid-cols-2 gap-3 pt-0.5">
                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="sa-room-host">入口主控</Label>
                  <select
                    id="sa-room-host"
                    className={selectClass}
                    value={hostId ?? selectedIds[0] ?? ""}
                    onChange={(e) => setHostId(e.target.value)}
                  >
                    {selectedIds.map((id) => {
                      const b = enabledBots.find((item) => item.id === id);
                      const disabled = discussion === "lead" && b?.harness !== "builtin";
                      return (
                        <option key={id} value={id} disabled={disabled}>
                          {b?.name ?? id}
                          {disabled ? "（不支持派活）" : ""}
                        </option>
                      );
                    })}
                  </select>
                </div>

                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="sa-room-mode">协作模式</Label>
                  <select
                    id="sa-room-mode"
                    className={selectClass}
                    value={discussion}
                    onChange={(e) => changeDiscussion(e.target.value as Discussion)}
                  >
                    {DISCUSSIONS.map((item) => (
                      <option key={item.id} value={item.id}>
                        {item.label}
                      </option>
                    ))}
                  </select>
                </div>
              </div>
            </div>
          </div>

          {error && (
            <div role="alert" className="rounded-lg border border-destructive/30 bg-destructive/10 px-3 py-2 text-destructive">
              {error}
            </div>
          )}

          <div className="flex items-center justify-end gap-2 pt-2">
            <Button type="button" variant="ghost" size="sm" disabled={busy} onClick={onClose}>
              取消
            </Button>
            <Button type="submit" size="sm" className="px-4" disabled={busy || selectedIds.length < MIN_ROOM_MEMBERS}>
              {busy ? "创建中…" : "创建群聊"}
            </Button>
          </div>
        </form>
      </div>
    </div>
  );
}
