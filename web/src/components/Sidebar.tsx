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
    <svg
      width={size}
      height={size}
      className="shrink-0 text-foreground"
      viewBox="0 0 24 24"
      fill="currentColor"
      aria-hidden="true"
    >
      <path
        transform="matrix(0.003510 0 0 -0.003510 -2.530 27.695)"
        d="M3530 6555 c-11 -2 -57 -10 -102 -19 -45 -9 -108 -20 -140 -26 -56 -10 -69 -12 -148 -30 -21 -5 -51 -11 -66 -14 -659 -141 -1015 -409 -1193 -896 -9 -24 -19 -58 -23 -76 -3 -18 -9 -43 -12 -56 -33 -143 -31 -146 56 -77 97 77 240 166 332 205 174 74 348 125 356 104 5 -11 2 -13 -126 -94 -65 -41 -134 -83 -286 -173 -275 -163 -537 -369 -690 -539 -19 -21 -41 -46 -50 -56 -70 -76 -126 -149 -220 -286 -68 -99 -159 -265 -206 -378 -11 -27 -30 -73 -42 -100 -80 -190 -147 -472 -171 -720 -6 -67 -8 -257 -3 -302 25 -222 68 -325 149 -352 31 -11 141 -9 193 2 145 33 217 55 329 102 68 29 227 107 269 132 12 7 45 26 72 42 63 37 205 132 258 171 130 98 280 221 366 301 23 21 52 47 64 58 12 11 26 25 32 30 5 6 27 25 48 44 21 19 39 35 40 36 1 1 19 17 40 36 21 19 46 41 56 50 241 220 519 425 756 557 52 29 166 86 194 98 13 6 43 19 66 29 206 92 488 164 724 187 65 6 312 8 357 3 21 -2 57 -6 80 -8 347 -38 721 -194 936 -391 25 -24 26 -32 4 -66 -52 -80 -108 -211 -133 -309 -14 -56 -17 -71 -28 -145 -33 -229 49 -538 205 -771 60 -89 162 -210 224 -267 20 -18 45 -40 55 -50 41 -38 86 -72 144 -111 100 -67 96 -70 96 74 0 58 2 117 4 131 2 15 6 41 8 59 7 51 27 144 40 192 13 46 22 74 71 206 30 82 44 124 53 163 10 43 19 47 94 35 22 -4 64 -8 94 -10 151 -11 162 -12 260 -24 126 -15 321 -67 426 -112 42 -18 51 -5 36 54 -82 338 -297 625 -600 801 -15 8 -39 22 -53 30 -158 91 -394 162 -601 180 -25 2 -60 5 -78 6 -44 4 -48 7 -72 61 -26 59 -83 176 -100 204 -7 12 -20 35 -29 50 -99 174 -170 275 -308 442 -179 215 -397 403 -662 568 -62 39 -241 131 -306 157 -23 10 -65 27 -93 39 -47 19 -71 27 -193 64 -130 39 -297 74 -427 88 -169 19 -427 19 -592 0 -72 -8 -100 -12 -160 -22 -142 -24 -159 -16 -66 31 78 39 167 132 215 222 24 47 19 49 -63 33 -126 -25 -144 -17 -60 27 137 72 274 203 331 317 29 59 24 70 -31 59z m222 -1715 c32 -32 -113 -179 -242 -245 -81 -41 -72 -59 24 -46 68 10 41 -40 -55 -104 -85 -56 -191 -78 -295 -63 -38 6 -61 10 -176 34 -120 25 -305 -65 -499 -245 -70 -65 -42 19 57 169 131 197 339 332 625 404 75 19 181 40 307 62 46 8 116 21 156 28 87 16 88 16 98 6z"
      />
    </svg>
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
