import { useEffect, useMemo, useState } from "react";
import type { RoomChat } from "../api/chat";
import { connectionLabel, type DesktopState } from "../api/desktop";
import type { GlobalBotSignal, Presence, PresenceState } from "../api/presence";
import type { Bot, BotId, Message, Room, RoomId } from "../api/types";
import { BotMascot, MasterStar, RoomMascotCollage } from "./BotMascot";
import type { PanelTab } from "./ContextPanel";
import { Icon, type IconName } from "./Icon";

/** 房间此刻的样子：有 Bot 在忙、有事等人，还是空着。 */
export type RoomState = "busy" | "warn" | "idle";

/** 左栏底部齿轮里能打开的面板页（2.0 核心项置顶）。 */
const NAV: readonly { tab: PanelTab; label: string; icon: IconName }[] = [
  { tab: "profile", label: "Bot 档案与形象", icon: "bot" },
  { tab: "org", label: "协作架构图", icon: "split" },
  { tab: "files", label: "文件与 Diff", icon: "file" },
  { tab: "plugins", label: "插件管理", icon: "plug" },
  { tab: "models", label: "模型与档位", icon: "bot" },
  { tab: "theme", label: "外观与主题", icon: "sun" },
  { tab: "extensions", label: "技能与 MCP", icon: "plug" },
  { tab: "members", label: "成员与工位", icon: "users" },
  { tab: "usage", label: "用量与预算", icon: "chart" },
  { tab: "audit", label: "审计日志", icon: "shield" },
  { tab: "rules", label: "规则命中", icon: "chart" },
  { tab: "memory", label: "记忆关联", icon: "link" },
  { tab: "tasks", label: "任务", icon: "tasks" },
  { tab: "routines", label: "定时任务", icon: "clock" },
  { tab: "links", label: "外部连接", icon: "link" },
];

const MASCOT_LABEL: Record<string, string> = {
  waiting: "等你处理",
  error: "出错了",
  working: "工作中",
  searching: "检索中",
  sending: "协作中",
  thinking: "思考中",
  done: "刚完成",
};

/** 旧数据里主 Bot 的默认职务，显示时换成「总管」。 */
const LEGACY_MASTER_ROLES = new Set(["主控中枢", "中枢主控", "主控"]);

export function displayRole(bot: Bot): string {
  const role = bot.role.trim();
  if (bot.is_master && LEGACY_MASTER_ROLES.has(role)) return "总管";
  return role;
}

interface Props {
  /** 主 Bot：置顶大卡。 */
  masterBot: Bot | null;
  /** Bot 的 1 对 1 对话房间。 */
  directRoomOf(botId: BotId): Room | undefined;
  /** 不是某个 Bot 1 对 1 对话的房间：群聊。 */
  groupRooms: readonly Room[];
  bots: readonly Bot[];
  selectedRoomId: RoomId | null;
  roomStates: Readonly<Record<RoomId, RoomState>>;
  presence: readonly Presence[];
  globalSignals: Readonly<Record<BotId, GlobalBotSignal>>;
  /** 拉到过的房间消息：用来显示最后一句话和排序。 */
  chatRooms: Readonly<Record<RoomId, RoomChat | undefined>>;
  connected: boolean;
  version: string;
  collapsed: boolean;
  docked: boolean;
  onToggleCollapsed(): void;
  activeTab: PanelTab | null;
  onShowPanel(tab: PanelTab): void;
  onOpenBotChat(bot: Bot): void;
  onOpenBotProfile(bot: Bot): void;
  onSelectRoom(id: RoomId): void;
  onNewBot(): void;
  onNewRoom(): void;
  onSearch(): void;
  desktop: DesktopState | null;
  onConnect(): void;
  updateAvailable: boolean;
  onUpdate(): void;
}

type Entry =
  | { key: string; kind: "bot"; bot: Bot; room: Room | undefined; last: Message | undefined; at: number }
  | { key: string; kind: "group"; room: Room; members: Bot[]; last: Message | undefined; at: number };

/** 房间里最后一条有字的消息。 */
function lastMessageOf(chat: RoomChat | undefined): Message | undefined {
  if (!chat) return undefined;
  for (let i = chat.messages.length - 1; i >= 0; i -= 1) {
    const message = chat.messages[i];
    if (message && message.content.trim() !== "") return message;
  }
  return undefined;
}

/** 一行预览：去掉 Markdown 记号，代码块写成「[代码]」。 */
export function previewText(content: string): string {
  return content
    .replace(/```[\s\S]*?(```|$)/g, " [代码] ")
    .replace(/!\[[^\]]*\]\([^)]*\)/g, "[图片]")
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/[#>*_`~|]/g, "")
    .replace(/\s+/g, " ")
    .trim();
}

/** 列表右边的时间：今天写时分，昨天写「昨天」，更早写月/日。 */
export function shortTime(ms: number, now = Date.now()): string {
  if (!ms) return "";
  const date = new Date(ms);
  const today = new Date(now);
  const startOfToday = new Date(today.getFullYear(), today.getMonth(), today.getDate()).getTime();
  if (ms >= startOfToday) {
    return `${String(date.getHours()).padStart(2, "0")}:${String(date.getMinutes()).padStart(2, "0")}`;
  }
  if (ms >= startOfToday - 86_400_000) return "昨天";
  if (date.getFullYear() === today.getFullYear()) return `${date.getMonth() + 1}/${date.getDate()}`;
  return `${date.getFullYear()}/${date.getMonth() + 1}/${date.getDate()}`;
}

/**
 * 左栏：主 Bot 置顶大卡，下面一个列表放所有 Bot 和群聊，按最近活跃排，
 * 每行头像、名字和最后一句话。底栏是连接状态和齿轮菜单。
 */
export function Sidebar({
  masterBot,
  directRoomOf,
  groupRooms,
  bots,
  selectedRoomId,
  roomStates,
  globalSignals,
  chatRooms,
  connected,
  version,
  collapsed,
  docked,
  onToggleCollapsed,
  activeTab,
  onShowPanel,
  onOpenBotChat,
  onOpenBotProfile,
  onSelectRoom,
  onNewBot,
  onNewRoom,
  onSearch,
  desktop,
  onConnect,
  updateAvailable,
  onUpdate,
}: Props) {
  const narrow = docked && collapsed;
  const [openMenu, setOpenMenu] = useState<"settings" | "add" | null>(null);
  const menuOpen = openMenu === "settings";
  const addOpen = openMenu === "add";

  useEffect(() => {
    if (!openMenu) return;
    const onDown = (event: PointerEvent) => {
      // 底栏里别的按钮（版本号、连接）也算外面：点了它们菜单要收起。
      const target = event.target instanceof Element ? event.target : null;
      if (!target?.closest(".sa-settings-menu, .sa-settings-button, .sa-add-menu, .sa-add-button")) {
        setOpenMenu(null);
      }
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setOpenMenu(null);
    };
    document.addEventListener("pointerdown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("pointerdown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [openMenu]);

  const botName = useMemo(() => new Map(bots.map((bot) => [bot.id, bot.name])), [bots]);

  const entries = useMemo(() => {
    const list: Entry[] = [];
    for (const bot of bots) {
      if (masterBot && bot.id === masterBot.id) continue;
      const room = directRoomOf(bot.id);
      const last = room ? lastMessageOf(chatRooms[room.id]) : undefined;
      list.push({
        key: `bot:${bot.id}`,
        kind: "bot",
        bot,
        room,
        last,
        at: Math.max(last?.created_at ?? 0, room?.updated_at ?? 0, bot.created_at),
      });
    }
    for (const room of groupRooms) {
      const members = room.member_bot_ids.flatMap((id) => bots.filter((b) => b.id === id));
      const last = lastMessageOf(chatRooms[room.id]);
      list.push({
        key: `room:${room.id}`,
        kind: "group",
        room,
        members,
        last,
        at: Math.max(last?.created_at ?? 0, room.updated_at, room.created_at),
      });
    }
    return list.sort((a, b) => b.at - a.at || a.key.localeCompare(b.key));
  }, [bots, masterBot, groupRooms, chatRooms, directRoomOf]);

  const masterDirect = masterBot ? directRoomOf(masterBot.id) : undefined;
  const masterSelected = Boolean(masterDirect && masterDirect.id === selectedRoomId);
  const masterSignal = masterBot ? globalSignals[masterBot.id] : undefined;
  const masterMascotState =
    masterSignal?.mascotState ?? (masterBot?.enabled ? "idle" : "sleeping");
  const masterPresenceState: PresenceState =
    masterSignal?.presence ?? (masterBot?.enabled ? "idle" : "off");
  const masterRole = masterBot ? displayRole(masterBot) : "";

  const senderPrefix = (message: Message) =>
    message.sender.kind === "user" ? "你：" : `${botName.get(message.sender.bot_id) ?? "Bot"}：`;

  const renderEntry = (entry: Entry) => {
    if (entry.kind === "bot") {
      const { bot, room, last } = entry;
      const active = Boolean(room && room.id === selectedRoomId);
      const sig = globalSignals[bot.id];
      const busy = room && roomStates[room.id] === "busy";
      const mascotState =
        sig && sig.mascotState !== "idle"
          ? sig.mascotState
          : busy
            ? "working"
            : bot.enabled
              ? "idle"
              : "sleeping";
      const live = Boolean(sig && sig.mascotState !== "idle" && MASCOT_LABEL[sig.mascotState]);
      const subtitle = live
        ? sig?.text || MASCOT_LABEL[mascotState]
        : last
          ? `${last.sender.kind === "user" ? "你：" : ""}${previewText(last.content)}`
          : !bot.enabled
            ? "已停用"
            : displayRole(bot) || previewText(bot.persona.split("\n")[0] ?? "");
      return (
        <li key={entry.key} className="sa-chat-item">
          <button
            type="button"
            className="sa-row sa-chat-row"
            aria-current={active ? "page" : undefined}
            data-state={sig?.presence ?? (bot.enabled ? "idle" : "off")}
            title={displayRole(bot) ? `${bot.name}（${displayRole(bot)}）` : bot.name}
            onClick={() => onOpenBotChat(bot)}
          >
            <BotMascot
              id={bot.id}
              name={bot.name}
              isMaster={bot.is_master}
              shape={bot.avatar_shape}
              color={bot.avatar_color}
              image={bot.avatar_image}
              state={mascotState}
              activeTool={sig?.activeTool}
              size={narrow ? 34 : 36}
              interactive={!narrow}
            />
            <span className="sa-chat-copy sa-nav-label">
              <span className="sa-chat-top">
                <span className="sa-row-label">{bot.name}</span>
                {last && !live && <time className="sa-chat-time">{shortTime(last.created_at)}</time>}
              </span>
              {subtitle && (
                <small className="sa-chat-sub" data-live={live || undefined}>
                  {subtitle}
                </small>
              )}
            </span>
          </button>
          {!narrow && (
            <button
              type="button"
              className="sa-row-profile-btn"
              title={`「${bot.name}」的档案和形象`}
              aria-label={`${bot.name} 的档案和形象`}
              onClick={(event) => {
                event.stopPropagation();
                onOpenBotProfile(bot);
              }}
            >
              ⋯
            </button>
          )}
        </li>
      );
    }
    const { room, members, last } = entry;
    const state = roomStates[room.id] ?? "idle";
    const subtitle = last
      ? `${senderPrefix(last)}${previewText(last.content)}`
      : members.map((bot) => bot.name).join("、");
    return (
      <li key={entry.key} className="sa-chat-item">
        <button
          type="button"
          className="sa-row sa-chat-row"
          aria-current={room.id === selectedRoomId ? "page" : undefined}
          data-room-state={state}
          title={`${room.name}（${members.length} 个 Bot）`}
          onClick={() => onSelectRoom(room.id)}
        >
          <span className="sa-room-collage-wrap">
            {members.length >= 2 ? (
              <RoomMascotCollage members={members} size={narrow ? 34 : 36} />
            ) : (
              <span className="sa-room-mark" aria-hidden="true">
                {[...room.name.trim()][0] ?? "·"}
              </span>
            )}
            {state !== "idle" && <span className="sa-dot" data-state={state} />}
          </span>
          <span className="sa-chat-copy sa-nav-label">
            <span className="sa-chat-top">
              <span className="sa-row-label">{room.name}</span>
              {last && <time className="sa-chat-time">{shortTime(last.created_at)}</time>}
            </span>
            {subtitle && <small className="sa-chat-sub">{subtitle}</small>}
          </span>
        </button>
      </li>
    );
  };

  return (
    <nav className="sa-sidebar" aria-label="左栏" data-collapsed={narrow}>
      <header className="sa-sidebar-head">
        <BrandMark />
        <span className="sa-brand">Myriad</span>
        <span className="sa-side-head-actions">
          <button
            type="button"
            className="sa-icon-button"
            aria-label="搜索"
            title="搜索 Bot、群聊和命令"
            onClick={onSearch}
          >
            <Icon name="search" />
          </button>
          <button
            type="button"
            className="sa-icon-button sa-add-button"
            aria-haspopup="menu"
            aria-expanded={addOpen}
            aria-label="新建"
            title="新建 Bot 或群聊"
            onClick={() => setOpenMenu((open) => (open === "add" ? null : "add"))}
          >
            <Icon name="plus" />
          </button>
          {addOpen && (
            <ul className="sa-add-menu" role="menu" aria-label="新建">
              <li role="none">
                <button
                  type="button"
                  role="menuitem"
                  className="sa-row sa-nav-row"
                  onClick={() => {
                    setOpenMenu(null);
                    onNewBot();
                  }}
                >
                  <Icon name="bot" />
                  <span className="sa-row-label">新建 Bot</span>
                </button>
              </li>
              <li role="none">
                <button
                  type="button"
                  role="menuitem"
                  className="sa-row sa-nav-row"
                  onClick={() => {
                    setOpenMenu(null);
                    onNewRoom();
                  }}
                >
                  <Icon name="users" />
                  <span className="sa-row-label">新建群聊</span>
                </button>
              </li>
            </ul>
          )}
        </span>
        {docked && (
          <button
            type="button"
            className="sa-icon-button sa-sidebar-toggle"
            aria-label={collapsed ? "展开左栏" : "收起左栏"}
            title={collapsed ? "展开左栏" : "收起左栏"}
            onClick={onToggleCollapsed}
          >
            <Icon name="sidebar" />
          </button>
        )}
      </header>

      <div className="sa-sidebar-body">
        {masterBot && (
          <div className="sa-master-wrap">
            <div
              className="sa-master-hero"
              data-selected={masterSelected ? "true" : undefined}
              data-state={masterPresenceState}
            >
              <button
                type="button"
                className="sa-master-card"
                aria-current={masterSelected ? "page" : undefined}
                title={masterRole ? `${masterBot.name}（${masterRole}）` : masterBot.name}
                onClick={() => onOpenBotChat(masterBot)}
              >
                <span className="sa-master-avatar-wrap">
                  <BotMascot
                    id={masterBot.id}
                    name={masterBot.name}
                    isMaster={masterBot.is_master}
                    shape={masterBot.avatar_shape}
                    color={masterBot.avatar_color}
                    image={masterBot.avatar_image}
                    state={masterMascotState}
                    activeTool={masterSignal?.activeTool}
                    size={narrow ? 34 : 60}
                    gaze={!narrow}
                    interactive={!narrow}
                  />
                  <MasterStar />
                </span>
                <strong className="sa-master-name sa-nav-label">{masterBot.name}</strong>
                {masterRole && <span className="sa-master-role sa-nav-label">{masterRole}</span>}
              </button>
              {!narrow && (
                <button
                  type="button"
                  className="sa-master-edit-btn"
                  title={`「${masterBot.name}」的档案和形象`}
                  aria-label={`${masterBot.name} 的档案和形象`}
                  onClick={() => onOpenBotProfile(masterBot)}
                >
                  ⋯
                </button>
              )}
            </div>
          </div>
        )}

        {entries.length === 0 ? (
          <p className="sa-section-empty sa-nav-label">点右上角「+」新建 Bot 或群聊。</p>
        ) : (
          <ul className="sa-list sa-chat-list" aria-label="Bot 和群聊">
            {entries.map(renderEntry)}
          </ul>
        )}
      </div>

      <footer className="sa-sidebar-foot">
        {menuOpen && (
          <ul className="sa-settings-menu" role="menu" aria-label="设置">
            {NAV.map((item) => (
              <li key={item.tab} role="none">
                <button
                  type="button"
                  role="menuitem"
                  className="sa-row sa-nav-row"
                  aria-current={activeTab === item.tab ? "page" : undefined}
                  onClick={() => {
                    setOpenMenu(null);
                    onShowPanel(item.tab);
                  }}
                >
                  <Icon name={item.icon} />
                  <span className="sa-row-label">{item.label}</span>
                </button>
              </li>
            ))}
          </ul>
        )}
        <span className="sa-conn-group">
          <span className="sa-conn" data-connected={connected} title={connected ? "已连接" : "正在重连"}>
            <span className="sa-conn-dot" aria-hidden="true" />
            <span className="sa-nav-label">{connected ? "已连接" : "重连中"}</span>
          </span>
          {version && (
            <button
              type="button"
              className="sa-version"
              data-update={updateAvailable || undefined}
              title={updateAvailable ? `当前 v${version}，有新版本可以更新` : `当前 v${version}，点一下检查更新`}
              onClick={onUpdate}
            >
              <span className="sa-nav-label">v{version}</span>
              {updateAvailable && <span className="sa-update-dot" aria-hidden="true" />}
            </button>
          )}
        </span>
        {desktop && desktop.pinned !== "workdir" && (
          <button
            type="button"
            className="sa-conn-button"
            title={`现在连的是${connectionLabel(desktop)}，点一下切换`}
            onClick={onConnect}
          >
            <Icon name="plug" size={14} />
            <span className="sa-nav-label">{connectionLabel(desktop)}</span>
          </button>
        )}
        <button
          type="button"
          className="sa-icon-button sa-settings-button"
          aria-haspopup="menu"
          aria-expanded={menuOpen}
          aria-label="设置"
          title="设置：任务、成员、文件、连接、模型、插件、技能、用量、审计"
          onClick={() => setOpenMenu((open) => (open === "settings" ? null : "settings"))}
        >
          <Icon name="gear" />
        </button>
      </footer>
    </nav>
  );
}

/** 左上角的记号：和桌面图标同一只跃鲲。 */
export function BrandMark() {
  return (
    <svg className="sa-brand-mark" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
      <path transform="matrix(0.003510 0 0 -0.003510 -2.530 27.695)" d="M3530 6555 c-11 -2 -57 -10 -102 -19 -45 -9 -108 -20 -140 -26 -56 -10 -69 -12 -148 -30 -21 -5 -51 -11 -66 -14 -659 -141 -1015 -409 -1193 -896 -9 -24 -19 -58 -23 -76 -3 -18 -9 -43 -12 -56 -33 -143 -31 -146 56 -77 97 77 240 166 332 205 174 74 348 125 356 104 5 -11 2 -13 -126 -94 -65 -41 -134 -83 -286 -173 -275 -163 -537 -369 -690 -539 -19 -21 -41 -46 -50 -56 -70 -76 -126 -149 -220 -286 -68 -99 -159 -265 -206 -378 -11 -27 -30 -73 -42 -100 -80 -190 -147 -472 -171 -720 -6 -67 -8 -257 -3 -302 25 -222 68 -325 149 -352 31 -11 141 -9 193 2 145 33 217 55 329 102 68 29 227 107 269 132 12 7 45 26 72 42 63 37 205 132 258 171 130 98 280 221 366 301 23 21 52 47 64 58 12 11 26 25 32 30 5 6 27 25 48 44 21 19 39 35 40 36 1 1 19 17 40 36 21 19 46 41 56 50 241 220 519 425 756 557 52 29 166 86 194 98 13 6 43 19 66 29 206 92 488 164 724 187 65 6 312 8 357 3 21 -2 57 -6 80 -8 347 -38 721 -194 936 -391 25 -24 26 -32 4 -66 -52 -80 -108 -211 -133 -309 -14 -56 -17 -71 -28 -145 -33 -229 49 -538 205 -771 60 -89 162 -210 224 -267 20 -18 45 -40 55 -50 41 -38 86 -72 144 -111 100 -67 96 -70 96 74 0 58 2 117 4 131 2 15 6 41 8 59 7 51 27 144 40 192 13 46 22 74 71 206 30 82 44 124 53 163 10 43 19 47 94 35 22 -4 64 -8 94 -10 151 -11 162 -12 260 -24 126 -15 321 -67 426 -112 42 -18 51 -5 36 54 -82 338 -297 625 -600 801 -15 8 -39 22 -53 30 -158 91 -394 162 -601 180 -25 2 -60 5 -78 6 -44 4 -48 7 -72 61 -26 59 -83 176 -100 204 -7 12 -20 35 -29 50 -99 174 -170 275 -308 442 -179 215 -397 403 -662 568 -62 39 -241 131 -306 157 -23 10 -65 27 -93 39 -47 19 -71 27 -193 64 -130 39 -297 74 -427 88 -169 19 -427 19 -592 0 -72 -8 -100 -12 -160 -22 -142 -24 -159 -16 -66 31 78 39 167 132 215 222 24 47 19 49 -63 33 -126 -25 -144 -17 -60 27 137 72 274 203 331 317 29 59 24 70 -31 59z m222 -1715 c32 -32 -113 -179 -242 -245 -81 -41 -72 -59 24 -46 68 10 41 -40 -55 -104 -85 -56 -191 -78 -295 -63 -38 6 -61 10 -176 34 -120 25 -305 -65 -499 -245 -70 -65 -42 19 57 169 131 197 339 332 625 404 75 19 181 40 307 62 46 8 116 21 156 28 87 16 88 16 98 6z" />
    </svg>
  );
}
