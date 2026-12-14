import { ChevronDown, ListTodo, Moon, PanelRight, Search, Sun, SunMoon, Users } from "lucide-react";
import type { GlobalBotSignal, Presence } from "../api/presence";
import { presenceSummary } from "../api/presence";
import { THEME_LABEL, type Theme } from "../api/theme";
import type { Bot, BotId, Room } from "../api/types";
import { BotMascot, RoomMascotCollage } from "./BotMascot";
import { WindowControls } from "./WindowControls";
import { BrandMark } from "./Sidebar";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

interface Props {
  room: Room | undefined;
  members: readonly Bot[];
  presence: readonly Presence[];
  globalSignals: Readonly<Record<BotId, GlobalBotSignal>>;
  connected: boolean;
  pendingTasks: number;
  trajectoryShown: boolean;
  docked: boolean;
  roomsOpen: boolean;
  onToggleRooms(): void;
  onToggleTrajectory(): void;
  onOpenIdentity(): void;
  onShowTasks(): void;
  onOpenPalette(): void;
  theme: Theme;
  onCycleTheme(): void;
  onPick(row: Presence): void;
}

export function StageBar({
  room,
  members,
  presence,
  globalSignals,
  connected,
  pendingTasks,
  trajectoryShown,
  docked,
  roomsOpen,
  onToggleRooms,
  onToggleTrajectory,
  onOpenIdentity,
  onShowTasks,
  onOpenPalette,
  theme,
  onCycleTheme,
  onPick,
}: Props) {
  const mac = /Mac|iPhone|iPad/.test(navigator.platform);
  const singleBot = members.length === 1 ? members[0] : null;
  const singleSignal = singleBot ? globalSignals[singleBot.id] : undefined;
  const live = presence.filter((row) => row.state !== "idle" && row.state !== "off");
  const waiting = live.filter((row) => row.state === "approval" || row.state === "asking");
  const statusRow = waiting[0] ?? live[0];
  const statusText = !statusRow
    ? null
    : singleBot
      ? statusRow.text
      : live.length > 1
        ? `${statusRow.name}：${statusRow.text}（${live.length} 个在忙）`
        : `${statusRow.name}：${statusRow.text}`;

  const ThemeGlyph = theme === "paper" ? Sun : theme === "system" ? SunMoon : Moon;

  const statusButton =
    statusRow && statusText ? (
      <button
        type="button"
        disabled={!(statusRow.messageId || statusRow.taskId)}
        title={statusText}
        aria-label={`现场：${presenceSummary(presence)}`}
        onClick={() => onPick(statusRow)}
        className={cn(
          "max-w-[260px] truncate rounded-full px-2.5 py-1 text-[11.5px] font-medium transition-colors cursor-pointer disabled:cursor-default",
          waiting.length > 0
            ? "bg-amber-500/12 text-amber-600 dark:text-amber-400"
            : "bg-primary/10 text-primary hover:bg-primary/15",
        )}
      >
        {statusText}
      </button>
    ) : null;

  return (
    <header className="sa-stage flex h-12 shrink-0 items-center justify-between gap-3 border-b border-border bg-background/95 px-3.5 select-none">
      <div className="flex min-w-0 items-center gap-2">
        {!docked ? (
          <button
            type="button"
            aria-expanded={roomsOpen}
            title="展开侧栏"
            onClick={onToggleRooms}
            className="flex min-w-0 items-center gap-2 rounded-lg px-2 py-1 text-left transition-colors hover:bg-accent cursor-pointer"
          >
            <BrandMark />
            <span className="text-xs font-semibold tracking-tight text-foreground">Myriad</span>
            <span className="text-muted-foreground/50" aria-hidden="true">/</span>
            <h1 className="truncate text-[13px] font-medium text-foreground">{room?.name ?? "Myriad"}</h1>
            <ChevronDown className="h-3.5 w-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
          </button>
        ) : (
          <button
            type="button"
            title={singleBot ? `查看 ${singleBot.name} 档案` : `查看 ${members.length} 位成员`}
            onClick={onOpenIdentity}
            className={cn(
              "flex min-w-0 items-center gap-2 rounded-full border border-transparent px-2.5 py-1 transition-colors hover:bg-accent cursor-pointer",
              waiting.length > 0 && "border-amber-500/40 bg-amber-500/5",
            )}
          >
            {singleBot ? (
              <BotMascot
                id={singleBot.id}
                name={singleBot.name}
                isMaster={singleBot.is_master}
                shape={singleBot.avatar_shape}
                color={singleBot.avatar_color}
                image={singleBot.avatar_image}
                state={singleSignal?.mascotState ?? (singleBot.enabled ? "idle" : "sleeping")}
                activeTool={singleSignal?.activeTool}
                size={22}
              />
            ) : members.length >= 2 ? (
              <RoomMascotCollage members={members} size={22} />
            ) : null}
            <h1 className="truncate text-[13.5px] font-semibold tracking-tight text-foreground">
              {singleBot?.name ?? room?.name ?? "Myriad"}
            </h1>
            {members.length >= 2 && (
              <span className="inline-flex items-center gap-1 rounded-full bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground">
                <Users className="h-3 w-3" />
                {members.length}
              </span>
            )}
            {waiting.length > 0 && (
              <Badge variant="destructive" className="ml-0.5">
                {waiting.length} 待批
              </Badge>
            )}
          </button>
        )}
        {statusButton}
      </div>

      <div className="flex shrink-0 items-center gap-1.5">
        {!connected && (
          <Badge variant="destructive" role="status">
            重连中…
          </Badge>
        )}
        <Button
          variant="outline"
          size="xs"
          className="h-7.5 gap-2 rounded-full border-border/80 bg-muted/40 px-2.5 text-muted-foreground hover:text-foreground"
          onClick={onOpenPalette}
          title="命令面板"
        >
          <Search className="h-3.5 w-3.5" />
          <span className="hidden sm:inline">搜索</span>
          <kbd className="rounded bg-background/80 px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
            {mac ? "⌘K" : "Ctrl K"}
          </kbd>
        </Button>
        {room && (
          <Button
            variant={pendingTasks > 0 ? "default" : "ghost"}
            size="xs"
            className="h-7.5 rounded-full px-2.5"
            onClick={onShowTasks}
            title="房间任务"
          >
            <ListTodo className="h-3.5 w-3.5" />
            <span>任务</span>
            {pendingTasks > 0 && <span className="tabular-nums">({pendingTasks})</span>}
          </Button>
        )}
        <Button
          variant="ghost"
          size="icon"
          className="rounded-full"
          title={`主题：${THEME_LABEL[theme]}`}
          aria-label={`切换主题：${THEME_LABEL[theme]}`}
          onClick={onCycleTheme}
        >
          <ThemeGlyph className="h-3.5 w-3.5" />
        </Button>
        {room && (
          <Button
            variant="ghost"
            size="icon"
            className={cn("rounded-full", trajectoryShown && "bg-primary/12 text-primary")}
            aria-label={trajectoryShown ? "收起右侧面板" : "打开右侧面板"}
            aria-pressed={trajectoryShown}
            title={trajectoryShown ? "收起右侧面板" : "打开右侧面板"}
            onClick={onToggleTrajectory}
          >
            <PanelRight className="h-3.5 w-3.5" />
          </Button>
        )}
        <WindowControls />
      </div>
    </header>
  );
}
