import { lazy, Suspense, useEffect, useRef, useState } from "react";
import { ChevronDown, X } from "lucide-react";
import { clampPanelWidth, panelWidthAt, PANEL_MAX, PANEL_MIN, PANEL_STEP } from "../api/layout";
import type { BotStopTarget, GlobalBotSignal } from "../api/presence";
import type { TaskBoard } from "../api/tasks";
import type { CustomTheme, Theme } from "../api/theme";
import type { LinkActions, RoutineActions, TaskActions, Team } from "../api/useWorkspace";
import type {
  ApprovalDecision,
  ApprovalId,
  Bot,
  BotId,
  CheckpointInfo,
  Handoff,
  HandoffId,
  Link,
  RewindReport,
  Room,
  RoomId,
  Routine,
  TaskId,
} from "../api/types";
import type { ExecCard } from "../api/execution";
import type { PendingApproval } from "../api/orgchart";
import type { BotProfileFocusRequest } from "./BotProfilePanel";
import { Icon, type IconName } from "./Icon";

const AuditPanel = lazy(() => import("./AuditPanel").then((m) => ({ default: m.AuditPanel })));
const BotProfilePanel = lazy(() => import("./BotProfilePanel").then((m) => ({ default: m.BotProfilePanel })));
const EvolvePanel = lazy(() => import("./EvolvePanel").then((m) => ({ default: m.EvolvePanel })));
const ExecutionPanel = lazy(() => import("./ExecutionPanel").then((m) => ({ default: m.ExecutionPanel })));
const ExtensionsPanel = lazy(() => import("./ExtensionsPanel").then((m) => ({ default: m.ExtensionsPanel })));
const FilesPanel = lazy(() => import("./FilesPanel").then((m) => ({ default: m.FilesPanel })));
const ModelsPanel = lazy(() => import("./ModelsPanel").then((m) => ({ default: m.ModelsPanel })));
const PluginsPanel = lazy(() => import("./PluginsPanel").then((m) => ({ default: m.PluginsPanel })));
const LinksPanel = lazy(() => import("./LinksPanel").then((m) => ({ default: m.LinksPanel })));
const MembersPanel = lazy(() => import("./MembersPanel").then((m) => ({ default: m.MembersPanel })));
const OrgChartPanel = lazy(() => import("./OrgChartPanel").then((m) => ({ default: m.OrgChartPanel })));
const MemoryLinksPanel = lazy(() => import("./MemoryLinksPanel").then((m) => ({ default: m.MemoryLinksPanel })));
const RulesPanel = lazy(() => import("./RulesPanel").then((m) => ({ default: m.RulesPanel })));
const RoutinesPanel = lazy(() => import("./RoutinesPanel").then((m) => ({ default: m.RoutinesPanel })));
const TaskGraph = lazy(() => import("./TaskGraph").then((m) => ({ default: m.TaskGraph })));
const TasksPanel = lazy(() => import("./TasksPanel").then((m) => ({ default: m.TasksPanel })));
const ThemePanel = lazy(() => import("./ThemePanel").then((m) => ({ default: m.ThemePanel })));
const UsagePanel = lazy(() => import("./UsagePanel").then((m) => ({ default: m.UsagePanel })));

export type PanelTab =
  | "files"
  | "plugins"
  | "models"
  | "theme"
  | "extensions"
  | "members"
  | "profile"
  | "execution"
  | "tasks"
  | "routines"
  | "links"
  | "usage"
  | "audit"
  | "rules"
  | "evolve"
  | "memory"
  | "activity"
  | "org";

const CORE_TABS: readonly { id: PanelTab; label: string; icon: IconName }[] = [
  { id: "files", label: "文件与改动", icon: "file" },
  { id: "plugins", label: "插件管理", icon: "plug" },
  { id: "models", label: "模型与档位", icon: "bot" },
  { id: "theme", label: "外观与主题", icon: "sun" },
  { id: "extensions", label: "技能与 MCP", icon: "plug" },
  { id: "members", label: "成员与工位", icon: "users" },
];

const EXTRA_TABS: readonly { id: PanelTab; label: string; icon: IconName }[] = [
  { id: "usage", label: "用量与预算", icon: "chart" },
  { id: "audit", label: "审计日志", icon: "shield" },
  { id: "rules", label: "规则命中", icon: "chart" },
  { id: "evolve", label: "进化", icon: "bot" },
  { id: "memory", label: "记忆关联", icon: "link" },
  { id: "profile", label: "Bot 档案", icon: "bot" },
  { id: "execution", label: "执行态势", icon: "graph" },
  { id: "tasks", label: "房间任务", icon: "tasks" },
  { id: "activity", label: "任务流线图", icon: "graph" },
  { id: "org", label: "协作架构图", icon: "split" },
  { id: "routines", label: "定时任务", icon: "clock" },
  { id: "links", label: "外部连接", icon: "link" },
];

const TABS = [...CORE_TABS, ...EXTRA_TABS];

interface Props {
  tab: PanelTab;
  onTab(tab: PanelTab): void;
  onClose(): void;
  /** 右栏现在多宽（像素）。 */
  width: number;
  onResize(width: number): void;
  room: Room;
  /** 当前房间是否可删除（非 1v1 默认私聊房间均可删除）。 */
  canDeleteRoom?: boolean;
  members: readonly Bot[];
  bots: readonly Bot[];
  team: Team;
  board: TaskBoard;
  taskActions: TaskActions;
  /** 任务页里展开的是哪个任务。 */
  focusTask: TaskId | null;
  onFocusTask(taskId: TaskId | null): void;
  /** 这个房间的定时任务。 */
  routines: readonly Routine[];
  routineActions: RoutineActions;
  /** 这个房间和外面的连接。 */
  links: readonly Link[];
  linkActions: LinkActions;
  /** 「协作架构图」页：所有房间、跨房间派出去的活。 */
  rooms: readonly Room[];
  handoffs: readonly Handoff[];
  onOpenRoom(roomId: RoomId): void;
  onCancelHandoff(id: HandoffId): Promise<unknown>;
  handoffApprovals: readonly PendingApproval[];
  onDecideApproval(id: ApprovalId, decision: ApprovalDecision): Promise<void>;
  /** 变了就让「用量」页重新拉一次。 */
  usageKey: number;
  /** 「执行」页：每个 Bot 一张卡片。 */
  execution: readonly ExecCard[];
  globalSignals: Readonly<Record<BotId, GlobalBotSignal>>;
  focusBotRequest: BotProfileFocusRequest | null;
  onOpenBotChat(bot: Bot): void;
  onJump(card: ExecCard): void;
  /** 停掉当前房间的某个 Bot（供执行页使用）。 */
  onStopBot(botId: BotId): void;
  /** 停掉任意房间或后台任务的指定目标（供 Bot 档案页使用）。 */
  onStopTarget(botId: BotId, target: BotStopTarget): void;
  /** 房间内内置 Bot 的轮次级文件检查点。 */
  checkpoints?: readonly CheckpointInfo[];
  onRewindCheckpoint?(checkpointId: string, force: boolean): Promise<RewindReport>;
  onJumpMessage?(messageId: string): Promise<boolean> | boolean | void;
  /** 命令面板挂起的扩展热重载请求（消费一次即清零）。 */
  extensionsReloadPending?: boolean;
  onConsumeExtensionsReload?(): void;
  /** 2.0 主题引擎状态与操作。 */
  theme: Theme;
  customTheme: CustomTheme;
  onSelectTheme(theme: Theme): void;
  onChangeCustomTheme(custom: CustomTheme): void;
}

export function ContextPanel({
  tab,
  onTab,
  onClose,
  width,
  onResize,
  room,
  canDeleteRoom,
  members,
  bots,
  team,
  board,
  taskActions,
  focusTask,
  onFocusTask,
  routines,
  routineActions,
  links,
  linkActions,
  rooms,
  handoffs,
  onOpenRoom,
  onCancelHandoff,
  handoffApprovals,
  onDecideApproval,
  usageKey,
  execution,
  globalSignals,
  focusBotRequest,
  onOpenBotChat,
  onJump,
  onStopBot,
  onStopTarget,
  checkpoints,
  onRewindCheckpoint,
  onJumpMessage,
  extensionsReloadPending,
  onConsumeExtensionsReload,
  theme,
  customTheme,
  onSelectTheme,
  onChangeCustomTheme,
}: Props) {
  const [menuOpen, setMenuOpen] = useState(false);
  const pickerRef = useRef<HTMLDivElement>(null);
  const current = TABS.find((item) => item.id === tab) ?? TABS[0]!;

  useEffect(() => {
    if (!menuOpen) return;
    const onDown = (event: MouseEvent) => {
      if (!pickerRef.current?.contains(event.target as Node)) setMenuOpen(false);
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") setMenuOpen(false);
    };
    window.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey);
    };
  }, [menuOpen]);

  return (
    <aside className="sa-panel" aria-label="上下文面板">
      <div
        className="sa-panel-resizer"
        role="separator"
        aria-orientation="vertical"
        aria-label="调整面板宽度，可以拖，也可以用左右方向键"
        aria-valuemin={PANEL_MIN}
        aria-valuemax={PANEL_MAX}
        aria-valuenow={width}
        tabIndex={0}
        onPointerDown={(event) => {
          event.preventDefault();
          event.currentTarget.setPointerCapture(event.pointerId);
        }}
        onPointerMove={(event) => {
          if (!event.currentTarget.hasPointerCapture(event.pointerId)) return;
          onResize(panelWidthAt(event.clientX, window.innerWidth));
        }}
        onPointerUp={(event) => event.currentTarget.releasePointerCapture(event.pointerId)}
        onKeyDown={(event) => {
          const next =
            event.key === "ArrowLeft"
              ? width + PANEL_STEP
              : event.key === "ArrowRight"
                ? width - PANEL_STEP
                : event.key === "Home"
                  ? PANEL_MAX
                  : event.key === "End"
                    ? PANEL_MIN
                    : null;
          if (next === null) return;
          event.preventDefault();
          onResize(clampPanelWidth(next));
        }}
      />

      {/* 单行清爽面板头：取代原先挤成两行的 11 个页签按钮 */}
      <header className="sa-panel-head">
        <div ref={pickerRef} className="sa-panel-picker">
          <button
            type="button"
            className="sa-panel-trigger"
            aria-haspopup="listbox"
            aria-expanded={menuOpen}
            onClick={() => setMenuOpen((open) => !open)}
            title="切换面板"
          >
            <Icon name={current.icon} size={14} />
            <span className="sa-panel-title">{current.label}</span>
            <ChevronDown className="h-3.5 w-3.5 text-muted-foreground" aria-hidden="true" />
          </button>

          {menuOpen && (
            <ul className="sa-panel-menu" role="listbox" aria-label="切换面板">
              {CORE_TABS.map((item) => (
                <li key={item.id}>
                  <button
                    type="button"
                    role="option"
                    aria-selected={item.id === tab}
                    className="sa-panel-menu-item"
                    onClick={() => {
                      onTab(item.id);
                      setMenuOpen(false);
                    }}
                  >
                    <Icon name={item.icon} size={14} />
                    <span>{item.label}</span>
                  </button>
                </li>
              ))}
              <li className="sa-panel-menu-sep" aria-hidden="true">更多（扩展 / 兼容）</li>
              {EXTRA_TABS.map((item) => (
                <li key={item.id}>
                  <button
                    type="button"
                    role="option"
                    aria-selected={item.id === tab}
                    className="sa-panel-menu-item"
                    onClick={() => {
                      onTab(item.id);
                      setMenuOpen(false);
                    }}
                  >
                    <Icon name={item.icon} size={14} />
                    <span>{item.label}</span>
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>

        {(tab === "tasks" || tab === "activity") && (
          <div className="sa-panel-subswitch" role="tablist" aria-label="任务视图">
            <button
              type="button"
              role="tab"
              aria-selected={tab === "tasks"}
              onClick={() => onTab("tasks")}
            >
              列表
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={tab === "activity"}
              onClick={() => onTab("activity")}
            >
              流线图
            </button>
          </div>
        )}

        <button type="button" className="sa-icon-button sa-panel-close" aria-label="收起侧栏" onClick={onClose}>
          <X className="h-4 w-4" />
        </button>
      </header>

      <div className="sa-panel-body" role="region" aria-label={current.label}>
        <Suspense fallback={<div className="sa-panel-loading">加载中…</div>}>
        {tab === "theme" && (
          <ThemePanel
            theme={theme}
            custom={customTheme}
            onSelectTheme={onSelectTheme}
            onChangeCustom={onChangeCustomTheme}
          />
        )}
        {tab === "profile" && (
          <BotProfilePanel
            roomId={room.id}
            candidates={members.length > 0 ? members : bots}
            allBots={bots}
            focusRequest={focusBotRequest}
            signals={globalSignals}
            team={team}
            onOpenBotChat={onOpenBotChat}
            onOpenMembers={() => onTab("members")}
            onStopTarget={onStopTarget}
          />
        )}
        {tab === "execution" && (
          <ExecutionPanel
            cards={execution}
            onJump={onJump}
            onStop={(card) => onStopBot(card.botId)}
            onShowTask={(taskId) => {
              onFocusTask(taskId);
              onTab("tasks");
            }}
          />
        )}
        {tab === "tasks" && (
          <TasksPanel
            key={room.id}
            room={room}
            board={board}
            members={members.filter((bot) => bot.enabled)}
            bots={bots}
            actions={taskActions}
            focus={focusTask}
            onFocus={onFocusTask}
          />
        )}
        {tab === "routines" && (
          <RoutinesPanel
            key={room.id}
            room={room}
            members={members.filter((bot) => bot.enabled)}
            bots={bots}
            routines={routines}
            actions={routineActions}
          />
        )}
        {tab === "links" && <LinksPanel key={room.id} room={room} links={links} actions={linkActions} />}
        {tab === "models" && <ModelsPanel />}
        {tab === "plugins" && <PluginsPanel />}
        {tab === "extensions" && (
          <ExtensionsPanel
            pendingReload={extensionsReloadPending}
            onConsumeReload={onConsumeExtensionsReload}
          />
        )}
        {tab === "usage" && <UsagePanel refreshKey={usageKey} />}
        {tab === "rules" && <RulesPanel />}
        {tab === "evolve" && <EvolvePanel />}
        {tab === "memory" && <MemoryLinksPanel />}
        {tab === "audit" && (
          <AuditPanel
            key={room.id}
            room={room}
            task={(board.rooms[room.id] ?? []).find((task) => task.id === focusTask) ?? null}
          />
        )}
        {tab === "files" && (
          <FilesPanel
            key={room.id}
            room={room}
            members={members}
            checkpoints={checkpoints}
            onRewindCheckpoint={onRewindCheckpoint}
            onJumpMessage={onJumpMessage}
          />
        )}
        {tab === "org" && (
          <OrgChartPanel
            key={room.id}
            room={room}
            rooms={rooms}
            bots={bots}
            handoffs={handoffs}
            onOpenRoom={onOpenRoom}
            onCancel={onCancelHandoff}
            approvals={handoffApprovals}
            onDecide={onDecideApproval}
          />
        )}
        {tab === "members" && (
          <MembersPanel
            key={room.id}
            room={room}
            canDeleteRoom={canDeleteRoom}
            members={members}
            bots={bots}
            team={team}
          />
        )}
        {tab === "activity" && (
          <TaskGraph
            key={room.id}
            tasks={board.rooms[room.id] ?? []}
            runs={board.runs}
            focus={focusTask}
            onShowTask={(taskId) => {
              onFocusTask(taskId);
              onTab("tasks");
            }}
            loadRuns={taskActions.loadRuns}
          />
        )}
        </Suspense>
      </div>
    </aside>
  );
}
