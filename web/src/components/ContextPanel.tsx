import { lazy, Suspense, useEffect, useRef, useState } from "react";
import { ChevronDown, Loader2, X } from "lucide-react";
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
import { FilesPanel } from "./FilesPanel";
import { MembersPanel } from "./MembersPanel";
import { Icon, type IconName } from "./Icon";
import { cn } from "@/lib/utils";

const AuditPanel = lazy(() => import("./AuditPanel").then((m) => ({ default: m.AuditPanel })));
const BotProfilePanel = lazy(() => import("./BotProfilePanel").then((m) => ({ default: m.BotProfilePanel })));
const EvolvePanel = lazy(() => import("./EvolvePanel").then((m) => ({ default: m.EvolvePanel })));
const ExecutionPanel = lazy(() => import("./ExecutionPanel").then((m) => ({ default: m.ExecutionPanel })));
const ExtensionsPanel = lazy(() => import("./ExtensionsPanel").then((m) => ({ default: m.ExtensionsPanel })));
const ModelsPanel = lazy(() => import("./ModelsPanel").then((m) => ({ default: m.ModelsPanel })));
const PluginsPanel = lazy(() => import("./PluginsPanel").then((m) => ({ default: m.PluginsPanel })));
const LinksPanel = lazy(() => import("./LinksPanel").then((m) => ({ default: m.LinksPanel })));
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
  width: number;
  onResize(width: number): void;
  room: Room;
  canDeleteRoom?: boolean;
  members: readonly Bot[];
  bots: readonly Bot[];
  team: Team;
  board: TaskBoard;
  taskActions: TaskActions;
  focusTask: TaskId | null;
  onFocusTask(taskId: TaskId | null): void;
  routines: readonly Routine[];
  routineActions: RoutineActions;
  links: readonly Link[];
  linkActions: LinkActions;
  rooms: readonly Room[];
  handoffs: readonly Handoff[];
  onOpenRoom(roomId: RoomId): void;
  onCancelHandoff(id: HandoffId): Promise<unknown>;
  handoffApprovals: readonly PendingApproval[];
  onDecideApproval(id: ApprovalId, decision: ApprovalDecision): Promise<void>;
  usageKey: number;
  execution: readonly ExecCard[];
  globalSignals: Readonly<Record<BotId, GlobalBotSignal>>;
  focusBotRequest: BotProfileFocusRequest | null;
  onOpenBotChat(bot: Bot): void;
  onJump(card: ExecCard): void;
  onStopBot(botId: BotId): void;
  onStopTarget(botId: BotId, target: BotStopTarget): void;
  checkpoints?: readonly CheckpointInfo[];
  onRewindCheckpoint?(checkpointId: string, force: boolean): Promise<RewindReport>;
  onJumpMessage?(messageId: string): Promise<boolean> | boolean | void;
  extensionsReloadPending?: boolean;
  onConsumeExtensionsReload?(): void;
  theme: Theme;
  customTheme: CustomTheme;
  onSelectTheme(theme: Theme): void;
  onChangeCustomTheme(custom: CustomTheme): void;
}

export function ContextPanel(props: Props) {
  const { tab, onTab, onClose, width, onResize, room } = props;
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
    <aside
      aria-label="上下文面板"
      style={{ width }}
      className="sa-panel-slide relative flex h-full shrink-0 flex-col border-l border-border bg-background"
    >
      {/* 左侧拖拽调宽把手 */}
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="调整面板宽度"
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
        className="absolute top-0 bottom-0 -left-1 z-20 w-2 cursor-col-resize transition-colors hover:bg-primary/25"
      />

      <header className="flex h-12 shrink-0 items-center justify-between border-b border-border px-3">
        <div ref={pickerRef} className="relative">
          <button
            type="button"
            aria-haspopup="listbox"
            aria-expanded={menuOpen}
            onClick={() => setMenuOpen((o) => !o)}
            className="inline-flex items-center gap-1.5 rounded-lg px-2 py-1.5 text-xs font-semibold text-foreground transition-colors hover:bg-accent cursor-pointer"
          >
            <Icon name={current.icon} size={14} />
            <span>{current.label}</span>
            <ChevronDown
              className={cn("h-3.5 w-3.5 text-muted-foreground transition-transform duration-150", menuOpen && "rotate-180")}
            />
          </button>

          {menuOpen && (
            <ul
              role="listbox"
              aria-label="切换面板"
              className="sa-menu-down absolute top-[calc(100%+6px)] left-0 z-30 max-h-[70vh] w-52 overflow-y-auto rounded-xl border border-border p-1.5"
            >
              {CORE_TABS.map((item) => (
                <li key={item.id}>
                  <button
                    type="button"
                    role="option"
                    aria-selected={item.id === tab}
                    onClick={() => {
                      onTab(item.id);
                      setMenuOpen(false);
                    }}
                    className={cn(
                      "flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-xs transition-colors cursor-pointer",
                      item.id === tab
                        ? "bg-primary/12 font-medium text-primary"
                        : "text-foreground/90 hover:bg-accent",
                    )}
                  >
                    <Icon name={item.icon} size={14} />
                    <span>{item.label}</span>
                  </button>
                </li>
              ))}
              <li className="px-2.5 pt-2 pb-1 text-[10.5px] font-medium text-muted-foreground" aria-hidden="true">
                更多工具
              </li>
              {EXTRA_TABS.map((item) => (
                <li key={item.id}>
                  <button
                    type="button"
                    role="option"
                    aria-selected={item.id === tab}
                    onClick={() => {
                      onTab(item.id);
                      setMenuOpen(false);
                    }}
                    className={cn(
                      "flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-xs transition-colors cursor-pointer",
                      item.id === tab
                        ? "bg-primary/12 font-medium text-primary"
                        : "text-foreground/90 hover:bg-accent",
                    )}
                  >
                    <Icon name={item.icon} size={14} />
                    <span>{item.label}</span>
                  </button>
                </li>
              ))}
            </ul>
          )}
        </div>

        <button
          type="button"
          aria-label="收起侧栏"
          onClick={onClose}
          className="inline-flex h-7 w-7 items-center justify-center rounded-full text-muted-foreground transition-colors hover:bg-accent hover:text-foreground cursor-pointer"
        >
          <X className="h-4 w-4" />
        </button>
      </header>

      <div className="min-h-0 flex-1 overflow-y-auto" role="region" aria-label={current.label}>
        <Suspense
          fallback={
            <div className="flex items-center justify-center gap-2 py-12 text-xs text-muted-foreground">
              <Loader2 className="h-3.5 w-3.5 animate-spin" />
              加载面板…
            </div>
          }
        >
          {tab === "theme" && (
            <ThemePanel
              theme={props.theme}
              custom={props.customTheme}
              onSelectTheme={props.onSelectTheme}
              onChangeCustom={props.onChangeCustomTheme}
            />
          )}
          {tab === "profile" && (
            <BotProfilePanel
              roomId={room.id}
              candidates={props.members.length > 0 ? props.members : props.bots}
              allBots={props.bots}
              focusRequest={props.focusBotRequest}
              signals={props.globalSignals}
              team={props.team}
              onOpenBotChat={props.onOpenBotChat}
              onOpenMembers={() => onTab("members")}
              onStopTarget={props.onStopTarget}
            />
          )}
          {tab === "execution" && (
            <ExecutionPanel
              cards={props.execution}
              onJump={props.onJump}
              onStop={(card) => props.onStopBot(card.botId)}
              onShowTask={(taskId) => {
                props.onFocusTask(taskId);
                onTab("tasks");
              }}
            />
          )}
          {tab === "tasks" && (
            <TasksPanel
              key={room.id}
              room={room}
              board={props.board}
              members={props.members.filter((bot) => bot.enabled)}
              bots={props.bots}
              actions={props.taskActions}
              focus={props.focusTask}
              onFocus={props.onFocusTask}
            />
          )}
          {tab === "routines" && (
            <RoutinesPanel
              key={room.id}
              room={room}
              members={props.members.filter((bot) => bot.enabled)}
              bots={props.bots}
              routines={props.routines}
              actions={props.routineActions}
            />
          )}
          {tab === "links" && (
            <LinksPanel key={room.id} room={room} links={props.links} actions={props.linkActions} />
          )}
          {tab === "models" && <ModelsPanel />}
          {tab === "plugins" && <PluginsPanel />}
          {tab === "extensions" && (
            <ExtensionsPanel
              pendingReload={props.extensionsReloadPending}
              onConsumeReload={props.onConsumeExtensionsReload}
            />
          )}
          {tab === "usage" && <UsagePanel refreshKey={props.usageKey} />}
          {tab === "rules" && <RulesPanel />}
          {tab === "evolve" && <EvolvePanel />}
          {tab === "memory" && <MemoryLinksPanel />}
          {tab === "audit" && (
            <AuditPanel
              key={room.id}
              room={room}
              task={(props.board.rooms[room.id] ?? []).find((t) => t.id === props.focusTask) ?? null}
            />
          )}
          {tab === "files" && (
            <FilesPanel
              key={room.id}
              room={room}
              members={props.members}
              checkpoints={props.checkpoints}
              onRewindCheckpoint={props.onRewindCheckpoint}
              onJumpMessage={props.onJumpMessage}
            />
          )}
          {tab === "org" && (
            <OrgChartPanel
              key={room.id}
              room={room}
              rooms={props.rooms}
              bots={props.bots}
              handoffs={props.handoffs}
              onOpenRoom={props.onOpenRoom}
              onCancel={props.onCancelHandoff}
              approvals={props.handoffApprovals}
              onDecide={props.onDecideApproval}
            />
          )}
          {tab === "members" && (
            <MembersPanel
              key={room.id}
              room={room}
              canDeleteRoom={props.canDeleteRoom}
              members={props.members}
              bots={props.bots}
              team={props.team}
            />
          )}
          {tab === "activity" && (
            <TaskGraph
              key={room.id}
              tasks={props.board.rooms[room.id] ?? []}
              runs={props.board.runs}
              focus={props.focusTask}
              onShowTask={(taskId) => {
                props.onFocusTask(taskId);
                onTab("tasks");
              }}
              loadRuns={props.taskActions.loadRuns}
            />
          )}
        </Suspense>
      </div>
    </aside>
  );
}
