import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Loader2, Plus } from "lucide-react";
import { CHECKPOINTS_CHANGED, checkpointsByMessage } from "./api/checkpoints";
import { api } from "./api/client";
import {
  DESKTOP_CHANGED,
  DESKTOP_OPEN,
  desktopInvoke,
  type DesktopState,
  type DesktopUpdateInfo,
} from "./api/desktop";
import { executionOf } from "./api/execution";
import { EXTENSIONS_CHANGED } from "./api/extensions";
import { MAX_ROOM_MEMBERS, delegateTarget, type Prefill } from "./api/harnessPick";
import { loadLastRoom, loadLayout, saveLastRoom, saveLayout, type Layout } from "./api/layout";
import { isOpen, pendingApprovals, rootRoomOf } from "./api/orgchart";
import { globalBotSignalsOf, presenceOf, speakersOf, type Presence } from "./api/presence";
import { skillPrompt, type SlashCommand } from "./api/slash";
import {
  applyCustomTheme,
  applyTheme,
  loadCustomTheme,
  loadTheme,
  nextTheme,
  type CustomTheme,
  type Theme,
} from "./api/theme";
import type { Bot, BotId, CheckpointInfo, RoomId, SkillInfo, TaskId, UpdateStatus } from "./api/types";
import { useWorkspace } from "./api/useWorkspace";
import { noticesFor } from "./api/workspace";
import { BotCreateModal } from "./components/BotCreateModal";
import { BotDirectoryProvider } from "./components/BotDirectoryContext";
import { CommandPalette, type PaletteEntry } from "./components/CommandPalette";
import { Composer } from "./components/Composer";
import { ComposerControls } from "./components/ComposerControls";
import { ConnectPanel } from "./components/ConnectPanel";
import { ContextPanel, type PanelTab } from "./components/ContextPanel";
import { HandoffApprovals } from "./components/HandoffApprovals";
import { Notices } from "./components/Notices";
import { RoomCreateModal } from "./components/RoomCreateModal";
import { Sidebar, type RoomState } from "./components/Sidebar";
import { StageBar } from "./components/StageBar";
import { Timeline } from "./components/Timeline";
import { UpdatePanel } from "./components/UpdatePanel";
import { WindowControls } from "./components/WindowControls";
import { Button } from "@/components/ui/button";

const DOCKED_QUERY = "(min-width: 1024px)";

function useMedia(query: string): boolean {
  const [matches, setMatches] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const media = window.matchMedia(query);
    const onChange = () => setMatches(media.matches);
    onChange();
    media.addEventListener("change", onChange);
    return () => media.removeEventListener("change", onChange);
  }, [query]);
  return matches;
}

export function App() {
  const workspace = useWorkspace();
  const [selected, setSelected] = useState<RoomId | null>(loadLastRoom);
  const [tab, setTab] = useState<PanelTab>("files");
  const [roomsOpen, setRoomsOpen] = useState(false);
  const docked = useMedia(DOCKED_QUERY);
  const [invokeDesktop] = useState(() => desktopInvoke());
  const [desktop, setDesktop] = useState<DesktopState | null>(null);

  // 全部核心弹窗均为同步静态导入：点击任何按钮都在 1 帧内响应，彻底杜绝白屏！
  const [connectOpen, setConnectOpen] = useState(false);
  const [updateOpen, setUpdateOpen] = useState(false);
  const [botModalOpen, setBotModalOpen] = useState(false);
  const [roomModalOpen, setRoomModalOpen] = useState(false);
  const [paletteOpen, setPaletteOpen] = useState(false);

  const [serverUpdate, setServerUpdate] = useState<UpdateStatus | null>(null);
  const [desktopUpdate, setDesktopUpdate] = useState<DesktopUpdateInfo | null>(null);
  const [skills, setSkills] = useState<SkillInfo[]>([]);
  const [prefill, setPrefill] = useState<Prefill | null>(null);
  const [layout, setLayout] = useState<Layout>(loadLayout);
  const [focusTask, setFocusTask] = useState<TaskId | null>(null);
  const [focusBotRequest, setFocusBotRequest] = useState<{ botId: BotId; seq: number } | null>(null);
  const [unreadMarks, setUnreadMarks] = useState<Record<BotId, "done" | "error">>({});
  const seenStreamingRef = useRef<Record<string, { botId: BotId; roomId: RoomId }>>({});
  const [version, setVersion] = useState("");
  const [loadError, setLoadError] = useState<string | null>(null);
  const [retry, setRetry] = useState(0);
  const [theme, setTheme] = useState<Theme>(loadTheme);
  const [customTheme, setCustomTheme] = useState<CustomTheme>(loadCustomTheme);
  const [checkpoints, setCheckpoints] = useState<CheckpointInfo[]>([]);
  const [checkpointRefresh, setCheckpointRefresh] = useState(0);
  const [extensionsReloadPending, setExtensionsReloadPending] = useState(false);

  const panelOpen = layout.panelOpen;
  const collapsed = layout.sidebarCollapsed;
  const changeLayout = useCallback(
    (patch: Partial<Layout>) =>
      setLayout((current) => {
        const next = { ...current, ...patch };
        saveLayout(next);
        return next;
      }),
    [],
  );

  const setPanelOpen = useCallback(
    (open: boolean) => changeLayout({ panelOpen: open }),
    [changeLayout],
  );

  const showPanel = useCallback(
    (nextTab: PanelTab) => {
      setTab(nextTab);
      setPanelOpen(true);
    },
    [setPanelOpen],
  );

  const selectTheme = useCallback((next: Theme) => {
    applyTheme(next);
    setTheme(next);
  }, []);

  const updateCustomTheme = useCallback((next: CustomTheme) => {
    applyCustomTheme(next);
    setCustomTheme(next);
  }, []);

  const firstRoom = workspace.rooms[0]?.id;
  const selectedExists = workspace.rooms.some((r) => r.id === selected);
  const restored = useRef(selected);
  useEffect(() => {
    const stale = selected === null || (selected === restored.current && !selectedExists);
    if (stale && firstRoom) setSelected(firstRoom);
    if (firstRoom) restored.current = null;
  }, [selected, selectedExists, firstRoom]);

  useEffect(() => {
    if (selected && selectedExists) saveLastRoom(selected);
  }, [selected, selectedExists]);

  const ready = workspace.phase === "ready";
  useEffect(() => {
    if (!ready) return;
    let stale = false;
    let asked = 0;
    const load = () => {
      const mine = ++asked;
      void api.extensions().then(
        (found) => !stale && mine === asked && setSkills(found.skills),
        () => {},
      );
    };
    load();
    window.addEventListener("focus", load);
    window.addEventListener(EXTENSIONS_CHANGED, load);
    return () => {
      stale = true;
      window.removeEventListener("focus", load);
      window.removeEventListener(EXTENSIONS_CHANGED, load);
    };
  }, [ready]);

  useEffect(() => {
    if (!ready) return;
    let stale = false;
    void api.checkUpdate().then(
      (found) => !stale && setServerUpdate(found),
      () => {},
    );
    if (invokeDesktop) {
      void (invokeDesktop("check_desktop_update") as Promise<DesktopUpdateInfo>).then(
        (found) => !stale && setDesktopUpdate(found),
        () => {},
      );
    }
    return () => {
      stale = true;
    };
  }, [ready, invokeDesktop]);

  useEffect(() => {
    if (!invokeDesktop) return;
    const refresh = () =>
      void invokeDesktop("desktop_state").then(
        (state) => setDesktop(state as DesktopState),
        () => setDesktop(null),
      );
    const open = () => setConnectOpen(true);
    refresh();
    window.addEventListener(DESKTOP_CHANGED, refresh);
    window.addEventListener(DESKTOP_OPEN, open);
    return () => {
      window.removeEventListener(DESKTOP_CHANGED, refresh);
      window.removeEventListener(DESKTOP_OPEN, open);
    };
  }, [invokeDesktop]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if ((event.ctrlKey || event.metaKey) && !event.altKey && event.key.toLowerCase() === "k") {
        event.preventDefault();
        setPaletteOpen((open) => !open);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  useEffect(() => {
    api.health().then(
      (health) => setVersion(health.version),
      () => {},
    );
  }, []);

  const room = useMemo(
    () => workspace.rooms.find((r) => r.id === selected) ?? workspace.rooms[0],
    [workspace.rooms, selected],
  );
  const roomId = room?.id ?? null;

  const { openRoom, epoch } = workspace;
  useEffect(() => {
    if (!roomId) return;
    let stale = false;
    setLoadError(null);
    openRoom(roomId).catch((cause: unknown) => {
      if (!stale) setLoadError(cause instanceof Error ? cause.message : String(cause));
    });
    return () => {
      stale = true;
    };
  }, [roomId, epoch, retry, openRoom]);

  useEffect(() => {
    if (!roomId || !ready) return;
    let stale = false;
    const load = () => {
      void api.listCheckpoints(roomId).then(
        (list) => !stale && setCheckpoints(list),
        () => !stale && setCheckpoints([]),
      );
    };
    load();
    window.addEventListener(CHECKPOINTS_CHANGED, load);
    return () => {
      stale = true;
      window.removeEventListener(CHECKPOINTS_CHANGED, load);
    };
  }, [roomId, ready, checkpointRefresh]);

  useEffect(() => {
    const prev = seenStreamingRef.current;
    const next: Record<string, { botId: BotId; roomId: RoomId }> = {};
    const updates: Record<BotId, "done" | "error"> = {};
    for (const [rId, chat] of Object.entries(workspace.chat.rooms)) {
      if (!chat) continue;
      for (const msg of chat.messages) {
        if (msg.sender.kind !== "bot") continue;
        if (msg.state === "streaming") {
          next[msg.id] = { botId: msg.sender.bot_id, roomId: rId };
        } else if (prev[msg.id] && rId !== roomId) {
          updates[msg.sender.bot_id] = msg.state === "failed" ? "error" : "done";
        }
      }
    }
    seenStreamingRef.current = next;
    if (Object.keys(updates).length > 0) {
      setUnreadMarks((current) => ({ ...current, ...updates }));
    }
  }, [workspace.chat.rooms, roomId]);

  useEffect(() => {
    if (!room) return;
    setUnreadMarks((current) => {
      let changed = false;
      const copy = { ...current };
      for (const botId of room.member_bot_ids) {
        if (copy[botId]) {
          delete copy[botId];
          changed = true;
        }
      }
      return changed ? copy : current;
    });
  }, [room]);

  const openTargets = useMemo(
    () =>
      [...new Set(workspace.handoffs.filter((h) => isOpen(h.state)).map((h) => h.target_room_id))]
        .sort()
        .join(","),
    [workspace.handoffs],
  );
  useEffect(() => {
    if (!openTargets) return;
    workspace.watchRooms(openTargets.split(","));
  }, [openTargets, workspace.watchRooms]);

  const members = useMemo(
    () =>
      (room?.member_bot_ids ?? [])
        .map((id) => workspace.bots.find((b) => b.id === id))
        .filter((b): b is Bot => Boolean(b)),
    [room, workspace.bots],
  );

  const directRoomByBot = useMemo(() => {
    const map: Record<BotId, RoomId> = {};
    for (const r of workspace.rooms) {
      if (r.member_bot_ids.length === 1) {
        const botId = r.member_bot_ids[0]!;
        if (!map[botId]) map[botId] = r.id;
      }
    }
    return map;
  }, [workspace.rooms]);

  const directRoomIds = useMemo(() => new Set(Object.values(directRoomByBot)), [directRoomByBot]);

  const roomChat = roomId ? workspace.chat.rooms[roomId] : undefined;
  const roomTasks = roomId ? (workspace.board.rooms[roomId] ?? []) : [];
  const presence = useMemo(
    () => presenceOf(members, roomChat, roomTasks),
    [members, roomChat, roomTasks],
  );
  const globalSignals = useMemo(
    () => globalBotSignalsOf(workspace.bots, workspace.chat.rooms, workspace.board.rooms, unreadMarks),
    [workspace.bots, workspace.chat.rooms, workspace.board.rooms, unreadMarks],
  );
  const speakingIds = useMemo(() => speakersOf(roomChat?.activity), [roomChat?.activity]);
  const speaking = useMemo(
    () => speakingIds.map((id) => members.find((b) => b.id === id)?.name ?? id),
    [speakingIds, members],
  );
  const queued = useMemo(
    () => (roomChat?.activity?.queued ?? []).map((id) => members.find((b) => b.id === id)?.name ?? id),
    [roomChat?.activity?.queued, members],
  );
  const replying = speaking.length > 0 || Boolean(roomChat?.activity?.routing);
  const execution = useMemo(
    () => executionOf(presence, members, roomChat, roomTasks),
    [presence, members, roomChat, roomTasks],
  );
  const handoffApprovals = useMemo(
    () => pendingApprovals(workspace.handoffs, workspace.chat.rooms),
    [workspace.handoffs, workspace.chat.rooms],
  );
  const checkpointMap = useMemo(() => checkpointsByMessage(checkpoints), [checkpoints]);
  const pendingTasks = roomTasks.filter((t) => t.state !== "done" && t.state !== "cancelled").length;

  const roomStates = useMemo(() => {
    const states: Record<RoomId, RoomState> = {};
    for (const r of workspace.rooms) {
      const chat = workspace.chat.rooms[r.id];
      const last = chat?.messages[chat.messages.length - 1];
      const rMembers = r.member_bot_ids
        .map((id) => workspace.bots.find((b) => b.id === id))
        .filter((b): b is Bot => Boolean(b));
      const p = presenceOf(rMembers, chat, workspace.board.rooms[r.id] ?? []);
      const live = p.find((row) => row.state !== "idle" && row.state !== "off");
      states[r.id] = {
        state: live?.state ?? "idle",
        label: live?.text ?? "",
        preview: last?.content,
        lastAt: last?.created_at,
      };
    }
    return states;
  }, [workspace.rooms, workspace.chat.rooms, workspace.bots, workspace.board]);

  const openBotChat = useCallback(
    async (bot: Bot) => {
      const existing = directRoomByBot[bot.id];
      if (existing) {
        setSelected(existing);
        setRoomsOpen(false);
        return;
      }
      const created = await workspace.createRoom({
        name: bot.name,
        member_bot_ids: [bot.id],
        host_bot_id: bot.id,
        discussion: "normal",
      });
      setSelected(created.id);
      setRoomsOpen(false);
    },
    [directRoomByBot, workspace],
  );

  const openMessage = useCallback(
    async (messageId: string) => {
      if (!roomId) return false;
      const found = await workspace.findMessage(roomId, messageId);
      if (found) {
        requestAnimationFrame(() => {
          document
            .querySelector(`[data-message-id="${messageId}"]`)
            ?.scrollIntoView({ behavior: "smooth", block: "center" });
        });
      }
      return found;
    },
    [roomId, workspace],
  );

  const handleRewindCheckpoint = useCallback(
    async (checkpointId: string, force: boolean) => {
      if (!roomId) throw new Error("未选择房间");
      const report = await api.rewindCheckpoint(roomId, checkpointId, { force });
      setCheckpointRefresh((n) => n + 1);
      return report;
    },
    [roomId],
  );

  const skillCommands: SlashCommand[] = useMemo(
    () =>
      skills.map((s) => ({
        id: `skill:${s.name}`,
        group: "技能",
        title: `/${s.name}`,
        hint: s.description || undefined,
        insert: `${skillPrompt(s.name)} `,
        run: () => {},
      })),
    [skills],
  );

  const slashCommands: SlashCommand[] = useMemo(
    () => [
      { id: "cmd:files", group: "面板", title: "/files", hint: "打开文件与改动", run: () => showPanel("files") },
      { id: "cmd:models", group: "面板", title: "/models", hint: "模型与 API Key", run: () => showPanel("models") },
      { id: "cmd:plugins", group: "面板", title: "/plugins", hint: "插件管理", run: () => showPanel("plugins") },
      { id: "cmd:evolve", group: "面板", title: "/evolve", hint: "自进化控制", run: () => showPanel("evolve") },
      { id: "cmd:tasks", group: "面板", title: "/tasks", hint: "房间任务", run: () => showPanel("tasks") },
      { id: "cmd:theme", group: "面板", title: "/theme", hint: "切换主题与配色", run: () => showPanel("theme") },
      { id: "cmd:new-bot", group: "操作", title: "/new-bot", hint: "新建 Bot", run: () => setBotModalOpen(true) },
      { id: "cmd:new-room", group: "操作", title: "/new-room", hint: "新建群聊", run: () => setRoomModalOpen(true) },
    ],
    [showPanel],
  );

  const paletteEntries: PaletteEntry[] = useMemo(() => {
    const items: PaletteEntry[] = [];
    for (const bot of workspace.bots) {
      items.push({
        id: `bot:${bot.id}`,
        group: "bot",
        title: bot.name,
        hint: bot.role || bot.harness,
        run: () => void openBotChat(bot),
      });
    }
    for (const r of workspace.rooms) {
      if (directRoomIds.has(r.id)) continue;
      items.push({
        id: `room:${r.id}`,
        group: "room",
        title: r.name,
        hint: `${r.member_bot_ids.length} 位成员`,
        run: () => setSelected(r.id),
      });
    }
    items.push(
      { id: "act:new-bot", group: "action", title: "新建 Bot", run: () => setBotModalOpen(true) },
      { id: "act:new-room", group: "action", title: "新建群聊", run: () => setRoomModalOpen(true) },
      { id: "act:models", group: "action", title: "模型与档位设置", run: () => showPanel("models") },
      { id: "act:plugins", group: "action", title: "插件管理", run: () => showPanel("plugins") },
      { id: "act:evolve", group: "action", title: "自进化面板", run: () => showPanel("evolve") },
      { id: "act:theme", group: "action", title: "外观与主题", run: () => showPanel("theme") },
      { id: "act:files", group: "action", title: "文件与改动", run: () => showPanel("files") },
      {
        id: "act:reload-ext",
        group: "action",
        title: "热重载技能与 MCP 扩展",
        run: () => {
          setExtensionsReloadPending(true);
          showPanel("extensions");
        },
      },
    );
    return items;
  }, [workspace.bots, workspace.rooms, directRoomIds, openBotChat, showPanel]);

  const defaultMasterId = workspace.bots.find((b) => b.is_master)?.id ?? workspace.bots[0]?.id ?? null;

  // 连接加载态 / 未登录态
  if (workspace.phase === "loading") {
    return (
      <div className="sa-gate flex h-full w-full flex-col items-center justify-center bg-background text-foreground">
        <div className="fixed top-2 right-2">
          <WindowControls />
        </div>
        <Loader2 className="h-6 w-6 animate-spin text-primary" />
        <p className="mt-3 text-xs text-muted-foreground">正在连接 Myriad 工作区…</p>
      </div>
    );
  }

  if (workspace.phase === "unauthorized") {
    return (
      <div className="sa-gate flex h-full w-full flex-col items-center justify-center bg-background p-6 text-foreground">
        <div className="fixed top-2 right-2">
          <WindowControls />
        </div>
        <div className="w-full max-w-sm rounded-2xl border border-border bg-card p-6 text-center shadow-lg">
          <h1 className="text-base font-semibold">需要访问凭证</h1>
          <p className="mt-2 text-xs leading-relaxed text-muted-foreground">
            当前服务端启用了访问鉴权，请通过桌面端连接设置或带 Token 的访问地址重新进入。
          </p>
          <div className="mt-4 flex justify-center gap-2">
            {desktop && invokeDesktop && (
              <Button size="sm" onClick={() => setConnectOpen(true)}>
                连接设置
              </Button>
            )}
            <Button variant="outline" size="sm" onClick={() => window.location.reload()}>
              重新加载
            </Button>
          </div>
        </div>
        {connectOpen && desktop && invokeDesktop && (
          <ConnectPanel state={desktop} invoke={invokeDesktop} onClose={() => setConnectOpen(false)} />
        )}
      </div>
    );
  }

  const sidebarNode = (
    <Sidebar
      bots={workspace.bots}
      rooms={workspace.rooms}
      directRoomByBot={directRoomByBot}
      selected={roomId}
      roomStates={roomStates}
      globalSignals={globalSignals}
      unreadMarks={unreadMarks}
      collapsed={collapsed}
      docked={docked}
      version={version}
      activeTab={tab}
      panelOpen={panelOpen}
      desktop={desktop}
      updateAvailable={Boolean(serverUpdate?.available || desktopUpdate?.available)}
      onSelectRoom={(id) => {
        setSelected(id);
        setRoomsOpen(false);
      }}
      onOpenBotChat={(bot) => void openBotChat(bot)}
      onOpenBotProfile={(bot) => {
        setFocusBotRequest({ botId: bot.id, seq: Date.now() });
        showPanel("profile");
      }}
      onToggleCollapse={() => changeLayout({ sidebarCollapsed: !collapsed })}
      onOpenPanel={(nextTab) => {
        if (panelOpen && tab === nextTab) setPanelOpen(false);
        else showPanel(nextTab);
      }}
      onNewBot={() => setBotModalOpen(true)}
      onNewRoom={() => setRoomModalOpen(true)}
      onSearch={() => setPaletteOpen(true)}
      onConnect={() => setConnectOpen(true)}
      onUpdate={() => setUpdateOpen(true)}
    />
  );

  return (
    <BotDirectoryProvider value={workspace.bots}>
      <div className="flex h-full w-full overflow-hidden bg-background text-foreground">
        {/* 左侧常驻侧边栏（宽屏） */}
        {docked && sidebarNode}

        {/* 窄屏滑出侧边栏抽屉 */}
        {!docked && roomsOpen && (
          <div
            className="sa-backdrop-animate fixed inset-0 z-40 flex bg-black/35"
            onMouseDown={(e) => e.target === e.currentTarget && setRoomsOpen(false)}
          >
            <div className="h-full shadow-2xl">{sidebarNode}</div>
          </div>
        )}

        {/* 中央主舞台 + 右侧工具抽屉 */}
        <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
          <StageBar
            room={room}
            members={members}
            presence={presence}
            globalSignals={globalSignals}
            connected={workspace.connected}
            pendingTasks={pendingTasks}
            trajectoryShown={panelOpen}
            docked={docked}
            roomsOpen={roomsOpen}
            onToggleRooms={() => setRoomsOpen((o) => !o)}
            onToggleTrajectory={() => setPanelOpen(!panelOpen)}
            onOpenIdentity={() => {
              if (members.length === 1 && members[0]) {
                setFocusBotRequest({ botId: members[0].id, seq: Date.now() });
                showPanel("profile");
              } else {
                showPanel("members");
              }
            }}
            onShowTasks={() => showPanel("tasks")}
            onOpenPalette={() => setPaletteOpen(true)}
            theme={theme}
            onCycleTheme={() => selectTheme(nextTheme(theme))}
            onPick={(row: Presence) => {
              if (row.messageId) void openMessage(row.messageId);
              else if (row.taskId) {
                setFocusTask(row.taskId);
                showPanel("tasks");
              }
            }}
          />

          <div className="flex min-h-0 flex-1 overflow-hidden">
            <main className="flex min-w-0 flex-1 flex-col overflow-hidden bg-background">
              {room ? (
                <>
                  <Notices
                    notices={noticesFor(workspace.notices, room.id)}
                    onDismiss={workspace.dismissNotice}
                    onShowTask={(taskId) => {
                      setFocusTask(taskId);
                      showPanel("tasks");
                    }}
                    onShowUsage={() => showPanel("usage")}
                  />

                  <Timeline
                    key={room.id}
                    chat={roomChat}
                    bots={workspace.bots}
                    tasks={roomTasks}
                    runs={workspace.board.runs}
                    taskActions={workspace.tasks}
                    members={members.filter((bot) => bot.enabled)}
                    onShowTask={(taskId) => {
                      setFocusTask(taskId);
                      showPanel("tasks");
                    }}
                    loadError={loadError}
                    onRetry={() => setRetry((n) => n + 1)}
                    onLoadOlder={() => workspace.loadOlder(room.id)}
                    onDecide={workspace.decideApproval}
                    checkpoints={checkpointMap}
                    onRewindCheckpoint={handleRewindCheckpoint}
                    onExample={setPrefill}
                  />

                  {(roomChat?.activity?.routing || queued.length > 0) && (
                    <div className="mx-auto w-full max-w-[780px] px-4 pb-1 text-xs text-muted-foreground" role="status">
                      {roomChat?.activity?.routing ? "正在挑选由谁来回答…" : `接下来：${queued.join("、")}`}
                    </div>
                  )}

                  <HandoffApprovals
                    approvals={handoffApprovals.filter(
                      (item) =>
                        item.handoff.target_room_id !== room.id &&
                        rootRoomOf(item.handoff, workspace.handoffs) === room.id,
                    )}
                    bots={workspace.bots}
                    rooms={workspace.rooms}
                    onDecide={workspace.decideApproval}
                    onOpenRoom={setSelected}
                  />

                  <Composer
                    key={`composer-${room.id}`}
                    roomId={room.id}
                    prefill={prefill}
                    onPrefilled={() => setPrefill(null)}
                    commands={[...skillCommands, ...slashCommands]}
                    controls={
                      <ComposerControls
                        room={room}
                        host={members.find((bot) => bot.id === room.host_bot_id) ?? null}
                        busy={replying}
                        onPermission={(permission) => workspace.team.updateRoom(room.id, { permission })}
                        onTier={(tier) =>
                          room.host_bot_id ? workspace.team.updateBot(room.host_bot_id, { tier }) : Promise.resolve()
                        }
                        onHarness={(harness) =>
                          room.host_bot_id
                            ? workspace.team.updateBot(room.host_bot_id, { harness, harness_command: "" })
                            : Promise.resolve()
                        }
                        onDelegate={async (probe) => {
                          const target = delegateTarget(probe.harness, probe.label, members, workspace.bots);
                          if (target.kind !== "member" && room.member_bot_ids.length >= MAX_ROOM_MEMBERS) {
                            throw new Error(`一个房间最多 ${MAX_ROOM_MEMBERS} 个 Bot，先请出一个再派`);
                          }
                          let name: string;
                          if (target.kind === "create") {
                            const bot = await workspace.team.createBot({ name: target.name, harness: probe.harness });
                            await workspace.team.addMember(room.id, bot.id);
                            name = bot.name;
                          } else {
                            if (target.kind === "invite") await workspace.team.addMember(room.id, target.bot.id);
                            name = target.bot.name;
                          }
                          const external = workspace.bots.filter((bot) => bot.harness !== "builtin").map((bot) => bot.name);
                          setPrefill({ mention: name, replace: [...external, name] });
                        }}
                        onManageModels={() => showPanel("models")}
                      />
                    }
                    disabledReason={room.host_bot_id ? null : "这个房间里还没有 Bot，先添加一位吧"}
                    replying={replying}
                    steerTo={speaking.length > 0 ? speaking.join("、") : null}
                    members={members.filter((bot) => bot.enabled)}
                    queue={roomChat?.queue ?? []}
                    onSend={(content) => workspace.sendMessage(room.id, content)}
                    onQueue={(content) => workspace.queueMessage(room.id, content)}
                    onEditQueued={workspace.editQueued}
                    onCancelQueued={workspace.cancelQueued}
                    onStop={() => workspace.stopReply(room.id)}
                  />
                </>
              ) : (
                <div className="flex flex-1 flex-col items-center justify-center p-6 text-center">
                  <h2 className="text-base font-semibold text-foreground">先创建一个 Bot 开始对话</h2>
                  <p className="mt-1.5 text-xs text-muted-foreground">点击下方按钮或左侧「新建 Bot」即可开始。</p>
                  <Button size="sm" className="mt-4" onClick={() => setBotModalOpen(true)}>
                    <Plus className="h-3.5 w-3.5" />
                    新建 Bot
                  </Button>
                </div>
              )}
            </main>

            {room && panelOpen && (
              <ContextPanel
                tab={tab}
                onTab={setTab}
                onClose={() => setPanelOpen(false)}
                width={layout.panelWidth}
                onResize={(panelWidth) => changeLayout({ panelWidth })}
                room={room}
                canDeleteRoom={!directRoomIds.has(room.id)}
                members={members}
                bots={workspace.bots}
                team={workspace.team}
                board={workspace.board}
                taskActions={workspace.tasks}
                focusTask={focusTask}
                onFocusTask={setFocusTask}
                routines={workspace.routines.filter((routine) => routine.room_id === room.id)}
                routineActions={workspace.routineActions}
                links={workspace.links.filter((link) => link.room_id === room.id)}
                linkActions={workspace.linkActions}
                rooms={workspace.rooms}
                handoffs={workspace.handoffs}
                onOpenRoom={setSelected}
                onCancelHandoff={(id) => api.cancelHandoff(id)}
                handoffApprovals={handoffApprovals}
                onDecideApproval={workspace.decideApproval}
                usageKey={workspace.notices.length}
                execution={execution}
                globalSignals={globalSignals}
                focusBotRequest={focusBotRequest}
                onOpenBotChat={(bot) => void openBotChat(bot)}
                onJump={(card) => {
                  if (card.messageId) void openMessage(card.messageId);
                }}
                onStopBot={(botId) => void workspace.stopBot(room.id, botId)}
                onStopTarget={(botId, target) => {
                  if (target.kind === "task") {
                    void workspace.tasks.stop(target.taskId);
                  } else {
                    void workspace.stopBot(target.roomId, botId);
                  }
                }}
                checkpoints={checkpoints}
                onRewindCheckpoint={handleRewindCheckpoint}
                onJumpMessage={openMessage}
                extensionsReloadPending={extensionsReloadPending}
                onConsumeExtensionsReload={() => setExtensionsReloadPending(false)}
                theme={theme}
                customTheme={customTheme}
                onSelectTheme={selectTheme}
                onChangeCustomTheme={updateCustomTheme}
              />
            )}
          </div>
        </div>
      </div>

      {/* 所有弹窗均同步加载，零白屏、零闪屏 */}
      {paletteOpen && <CommandPalette entries={paletteEntries} onClose={() => setPaletteOpen(false)} />}
      {botModalOpen && (
        <BotCreateModal
          onCreate={async (body, openChat) => {
            const created = await workspace.team.createBot(body);
            if (openChat) await openBotChat(created);
            return created;
          }}
          onClose={() => setBotModalOpen(false)}
        />
      )}
      {roomModalOpen && (
        <RoomCreateModal
          bots={workspace.bots}
          defaultMasterId={defaultMasterId}
          onCreate={async (body) => {
            const created = await workspace.createRoom(body);
            setSelected(created.id);
            return created;
          }}
          onOpenNewBot={() => setBotModalOpen(true)}
          onClose={() => setRoomModalOpen(false)}
        />
      )}
      {connectOpen && desktop && invokeDesktop && (
        <ConnectPanel state={desktop} invoke={invokeDesktop} onClose={() => setConnectOpen(false)} />
      )}
      {updateOpen && (
        <UpdatePanel
          serverVersion={version || null}
          desktop={desktop}
          invokeDesktop={invokeDesktop}
          initialServerUpdate={serverUpdate}
          initialDesktopUpdate={desktopUpdate}
          onChecked={(s, d) => {
            setServerUpdate(s);
            setDesktopUpdate(d);
          }}
          onClose={() => setUpdateOpen(false)}
        />
      )}
    </BotDirectoryProvider>
  );
}
