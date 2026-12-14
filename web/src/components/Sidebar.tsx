import {
  ArrowUpCircle,
  Bot as BotIcon,
  FolderOpen,
  MessageSquarePlus,
  PanelLeftClose,
  PanelLeftOpen,
  Plug,
  Plus,
  Search,
  Server,
  SlidersHorizontal,
  Sparkles,
  Users,
} from "lucide-react";
import type { DesktopState } from "../api/desktop";
import type { GlobalBotSignal, PresenceState } from "../api/presence";
import type { Bot, BotId, Room, RoomId } from "../api/types";
import { BotMascot, RoomMascotCollage } from "./BotMascot";
import type { PanelTab } from "./ContextPanel";
import { cn } from "@/lib/utils";

export interface RoomState {
  state: PresenceState;
  label: string;
  preview?: string;
  lastAt?: number;
}

/** 预览去掉 Markdown 记号，代码块写成 [代码]。 */
export function previewText(raw: string): string {
  return raw
    .replace(/```[\s\S]*?```/g, " [代码] ")
    .replace(/`([^`]+)`/g, "$1")
    .replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
    .replace(/[*_~#>]+/g, "")
    .replace(/\s+/g, " ")
    .trim();
}

/** 时间：今天写时分，昨天写昨天，更早写月/日。 */
export function shortTime(ts: number, now = Date.now()): string {
  const d = new Date(ts);
  const n = new Date(now);
  const startOfToday = new Date(n.getFullYear(), n.getMonth(), n.getDate()).getTime();
  const startOfYesterday = startOfToday - 86_400_000;
  if (ts >= startOfToday) {
    return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  }
  if (ts >= startOfYesterday) return "昨天";
  if (d.getFullYear() === n.getFullYear()) return `${d.getMonth() + 1}/${d.getDate()}`;
  return `${d.getFullYear()}/${d.getMonth() + 1}/${d.getDate()}`;
}

/** 主 Bot 的旧默认职务显示成总管，别的原样。 */
export function displayRole(bot: Bot): string {
  if (bot.is_master && bot.role === "主控中枢") return "总管";
  return bot.role;
}

export function BrandMark({ size = 20 }: { size?: number }) {
  return (
    <span
      className="inline-flex shrink-0 items-center justify-center rounded-lg bg-primary text-primary-foreground shadow-xs"
      style={{ width: size, height: size }}
      aria-hidden="true"
    >
      <Sparkles className="h-3 w-3" />
    </span>
  );
}

interface Props {
  bots: readonly Bot[];
  rooms: readonly Room[];
  directRoomByBot: Readonly<Record<BotId, RoomId>>;
  selected: RoomId | null;
  roomStates: Readonly<Record<RoomId, RoomState>>;
  globalSignals: Readonly<Record<BotId, GlobalBotSignal>>;
  unreadMarks: Readonly<Record<BotId, "done" | "error">>;
  collapsed: boolean;
  docked: boolean;
  version: string;
  activeTab: PanelTab;
  panelOpen: boolean;
  desktop: DesktopState | null;
  updateAvailable: boolean;
  onSelectRoom(id: RoomId): void;
  onOpenBotChat(bot: Bot): void;
  onOpenBotProfile(bot: Bot): void;
  onToggleCollapse(): void;
  onOpenPanel(tab: PanelTab): void;
  onNewBot(): void;
  onNewRoom(): void;
  onSearch(): void;
  onConnect(): void;
  onUpdate(): void;
}

const TOOL_LINKS: readonly { tab: PanelTab; label: string; icon: typeof FolderOpen }[] = [
  { tab: "files", label: "文件", icon: FolderOpen },
  { tab: "models", label: "模型", icon: SlidersHorizontal },
  { tab: "plugins", label: "插件", icon: Plug },
  { tab: "evolve", label: "进化", icon: Sparkles },
];

export function Sidebar({
  bots,
  rooms,
  directRoomByBot,
  selected,
  roomStates,
  globalSignals,
  unreadMarks,
  collapsed,
  docked,
  version,
  activeTab,
  panelOpen,
  desktop,
  updateAvailable,
  onSelectRoom,
  onOpenBotChat,
  onToggleCollapse,
  onOpenPanel,
  onNewBot,
  onNewRoom,
  onSearch,
  onConnect,
  onUpdate,
}: Props) {
  const directIds = new Set(Object.values(directRoomByBot));
  const groupRooms = rooms.filter((r) => !directIds.has(r.id));
  const sortedBots = [...bots].sort((a, b) => Number(b.is_master) - Number(a.is_master));
  const isSlim = docked && collapsed;

  return (
    <aside
      aria-label="工作区导航"
      className={cn(
        "flex h-full shrink-0 flex-col border-r border-border bg-secondary text-secondary-foreground transition-[width] duration-200 ease-out select-none",
        isSlim ? "w-[60px]" : "w-[252px]",
      )}
    >
      {/* 顶部品牌栏（保留 .sa-sidebar-head 给桌面版拖拽） */}
      <div className={cn("sa-sidebar-head flex h-12 shrink-0 items-center px-3", isSlim ? "justify-center" : "justify-between")}>
        {!isSlim && (
          <div className="flex items-center gap-2 min-w-0">
            <BrandMark size={22} />
            <span className="truncate text-[14px] font-semibold tracking-tight text-foreground">Myriad</span>
          </div>
        )}
        {docked && (
          <button
            type="button"
            onClick={onToggleCollapse}
            title={isSlim ? "展开侧边栏" : "收起侧边栏"}
            aria-label={isSlim ? "展开侧边栏" : "收起侧边栏"}
            className="inline-flex h-7 w-7 items-center justify-center rounded-lg text-muted-foreground transition-colors hover:bg-accent hover:text-foreground cursor-pointer"
          >
            {isSlim ? <PanelLeftOpen className="h-4 w-4" /> : <PanelLeftClose className="h-4 w-4" />}
          </button>
        )}
      </div>

      {/* 快捷操作区 */}
      <div className={cn("flex shrink-0 flex-col gap-1.5 px-2.5 pb-2", isSlim && "items-center px-2")}>
        {isSlim ? (
          <>
            <button
              type="button"
              onClick={onNewBot}
              title="新建 Bot"
              className="inline-flex h-9 w-9 items-center justify-center rounded-xl bg-primary/12 text-primary transition-colors hover:bg-primary/20 cursor-pointer"
            >
              <Plus className="h-4 w-4" />
            </button>
            <button
              type="button"
              onClick={onSearch}
              title="搜索 (Ctrl+K)"
              className="inline-flex h-9 w-9 items-center justify-center rounded-xl text-muted-foreground transition-colors hover:bg-accent hover:text-foreground cursor-pointer"
            >
              <Search className="h-4 w-4" />
            </button>
          </>
        ) : (
          <div className="grid grid-cols-2 gap-1.5">
            <button
              type="button"
              onClick={onNewBot}
              className="inline-flex h-8.5 items-center justify-center gap-1.5 rounded-xl bg-primary/12 px-2.5 text-xs font-medium text-primary transition-colors hover:bg-primary/18 cursor-pointer"
            >
              <Plus className="h-3.5 w-3.5" />
              新建 Bot
            </button>
            <button
              type="button"
              onClick={onNewRoom}
              className="inline-flex h-8.5 items-center justify-center gap-1.5 rounded-xl border border-border/80 bg-background/70 px-2.5 text-xs font-medium text-foreground transition-colors hover:bg-background cursor-pointer"
            >
              <MessageSquarePlus className="h-3.5 w-3.5" />
              新建群聊
            </button>
          </div>
        )}
      </div>

      {/* 主列表区：Bot 列表 + 群聊列表 */}
      <div className="flex-1 overflow-y-auto px-2 py-1 space-y-4">
        <section>
          {!isSlim && (
            <div className="flex items-center justify-between px-2 pb-1.5 text-[11px] font-medium text-muted-foreground">
              <span className="inline-flex items-center gap-1">
                <BotIcon className="h-3 w-3" />
                助手 ({sortedBots.length})
              </span>
            </div>
          )}
          <ul className="space-y-0.5">
            {sortedBots.map((bot) => {
              const directId = directRoomByBot[bot.id];
              const isSelected = Boolean(directId && selected === directId);
              const sig = globalSignals[bot.id];
              const st = directId ? roomStates[directId] : undefined;
              const unread = unreadMarks[bot.id];
              const busy = sig && sig.mascotState !== "idle" && sig.mascotState !== "sleeping";
              const roleLabel = displayRole(bot);
              return (
                <li key={bot.id}>
                  <button
                    type="button"
                    aria-current={isSelected ? "page" : undefined}
                    title={isSlim ? `${bot.name}${roleLabel ? ` · ${roleLabel}` : ""}` : undefined}
                    onClick={() => onOpenBotChat(bot)}
                    className={cn(
                      "group flex w-full items-center gap-2.5 rounded-xl px-2 py-2 text-left transition-colors duration-150 cursor-pointer",
                      isSlim && "justify-center px-0",
                      isSelected
                        ? "bg-primary/12 text-foreground"
                        : "text-foreground/85 hover:bg-accent",
                    )}
                  >
                    <div className="relative shrink-0">
                      <BotMascot
                        id={bot.id}
                        name={bot.name}
                        isMaster={bot.is_master}
                        shape={bot.avatar_shape}
                        color={bot.avatar_color}
                        image={bot.avatar_image}
                        state={sig?.mascotState ?? (bot.enabled ? "idle" : "sleeping")}
                        activeTool={sig?.activeTool}
                        size={28}
                      />
                      {busy && (
                        <span className="absolute -right-0.5 -bottom-0.5 h-2.5 w-2.5 rounded-full border-2 border-secondary bg-primary" />
                      )}
                      {!busy && unread && (
                        <span
                          className={cn(
                            "absolute -right-0.5 -bottom-0.5 h-2.5 w-2.5 rounded-full border-2 border-secondary",
                            unread === "error" ? "bg-destructive" : "bg-emerald-500",
                          )}
                        />
                      )}
                    </div>
                    {!isSlim && (
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center justify-between gap-1">
                          <span className="truncate text-[13px] font-medium text-foreground">{bot.name}</span>
                          {st?.lastAt ? (
                            <span className="shrink-0 text-[10.5px] text-muted-foreground/80">
                              {shortTime(st.lastAt)}
                            </span>
                          ) : roleLabel ? (
                            <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
                              {roleLabel}
                            </span>
                          ) : null}
                        </div>
                        <p className="truncate text-[11.5px] text-muted-foreground">
                          {busy
                            ? st?.label || "处理中…"
                            : st?.preview
                              ? previewText(st.preview)
                              : bot.harness === "builtin"
                                ? roleLabel || "内置模型 API"
                                : `${bot.harness} CLI`}
                        </p>
                      </div>
                    )}
                  </button>
                </li>
              );
            })}
          </ul>
        </section>

        {groupRooms.length > 0 && (
          <section>
            {!isSlim && (
              <div className="flex items-center justify-between px-2 pb-1.5 text-[11px] font-medium text-muted-foreground">
                <span className="inline-flex items-center gap-1">
                  <Users className="h-3 w-3" />
                  群聊 ({groupRooms.length})
                </span>
              </div>
            )}
            <ul className="space-y-0.5">
              {groupRooms.map((room) => {
                const isSelected = selected === room.id;
                const st = roomStates[room.id];
                const roomMembers = room.member_bot_ids
                  .map((id) => bots.find((b) => b.id === id))
                  .filter((b): b is Bot => Boolean(b));
                return (
                  <li key={room.id}>
                    <button
                      type="button"
                      aria-current={isSelected ? "page" : undefined}
                      title={isSlim ? room.name : undefined}
                      onClick={() => onSelectRoom(room.id)}
                      className={cn(
                        "flex w-full items-center gap-2.5 rounded-xl px-2 py-2 text-left transition-colors duration-150 cursor-pointer",
                        isSlim && "justify-center px-0",
                        isSelected
                          ? "bg-primary/12 text-foreground"
                          : "text-foreground/85 hover:bg-accent",
                      )}
                    >
                      <RoomMascotCollage members={roomMembers} size={26} />
                      {!isSlim && (
                        <div className="min-w-0 flex-1">
                          <div className="flex items-center justify-between gap-1">
                            <span className="truncate text-[13px] font-medium text-foreground">{room.name}</span>
                            {st?.lastAt && (
                              <span className="shrink-0 text-[10.5px] text-muted-foreground/80">
                                {shortTime(st.lastAt)}
                              </span>
                            )}
                          </div>
                          <p className="truncate text-[11.5px] text-muted-foreground">
                            {st?.preview ? previewText(st.preview) : `${roomMembers.length} 位成员`}
                          </p>
                        </div>
                      )}
                    </button>
                  </li>
                );
              })}
            </ul>
          </section>
        )}
      </div>

      {/* 底部工作台工具快捷栏与版本状态 */}
      <div className="shrink-0 border-t border-border p-2 space-y-1.5">
        {!isSlim && (
          <div className="grid grid-cols-4 gap-1">
            {TOOL_LINKS.map(({ tab, label, icon: IconComp }) => {
              const active = panelOpen && activeTab === tab;
              return (
                <button
                  key={tab}
                  type="button"
                  onClick={() => onOpenPanel(tab)}
                  className={cn(
                    "flex flex-col items-center justify-center gap-0.5 rounded-lg py-1.5 text-[10.5px] font-medium transition-colors cursor-pointer",
                    active
                      ? "bg-primary/12 text-primary"
                      : "text-muted-foreground hover:bg-accent hover:text-foreground",
                  )}
                >
                  <IconComp className="h-3.5 w-3.5" />
                  <span>{label}</span>
                </button>
              );
            })}
          </div>
        )}
        <div className={cn("flex items-center gap-1 px-1", isSlim ? "flex-col" : "justify-between")}>
          {desktop && (
            <button
              type="button"
              onClick={onConnect}
              title="服务器连接设置"
              className="inline-flex min-w-0 items-center gap-1.5 rounded-lg px-2 py-1 text-[11px] text-muted-foreground transition-colors hover:bg-accent hover:text-foreground cursor-pointer"
            >
              <Server className="h-3 w-3 shrink-0 text-emerald-500" />
              {!isSlim && <span className="truncate">{desktop.current.mode === "server" ? "远程" : "本机"}</span>}
            </button>
          )}
          <button
            type="button"
            onClick={onUpdate}
            title="版本与更新"
            className={cn(
              "inline-flex items-center gap-1 rounded-lg px-2 py-1 text-[11px] transition-colors cursor-pointer",
              updateAvailable
                ? "bg-primary/12 font-medium text-primary hover:bg-primary/20"
                : "text-muted-foreground hover:bg-accent hover:text-foreground",
            )}
          >
            {updateAvailable && <ArrowUpCircle className="h-3 w-3 shrink-0" />}
            {!isSlim && <span>{version ? `v${version}` : "检查更新"}</span>}
          </button>
        </div>
      </div>
    </aside>
  );
}
