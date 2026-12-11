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
        className="sa-island-status"
        data-state={statusRow.state}
        disabled={!(statusRow.messageId || statusRow.taskId)}
        title={statusText}
        aria-label={`现场：${presenceSummary(presence)}`}
        onClick={() => onPick(statusRow)}
      >
        {statusText}
      </button>
    ) : null;

  return (
    <header className="sa-stage">
      {!docked ? (
        <button
          type="button"
          className="sa-stage-room"
          aria-expanded={roomsOpen}
          title="展开侧栏"
          onClick={onToggleRooms}
        >
          <BrandMark />
          <span className="sa-brand">Myriad</span>
          <span className="sa-stage-sep" aria-hidden="true">
            /
          </span>
          <h1 className="sa-room-title">{room?.name ?? "Myriad"}</h1>
          <ChevronDown className="h-3.5 w-3.5 text-muted-foreground" aria-hidden="true" />
        </button>
      ) : null}

      {!docked ? (
        statusButton
      ) : (
        <div className="sa-island">
          <button
            type="button"
            className="sa-island-pill"
            data-alert={waiting.length > 0 || undefined}
            title={singleBot ? `查看 ${singleBot.name} 档案` : `查看 ${members.length} 位成员`}
            onClick={onOpenIdentity}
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
            <h1 className="sa-room-title">{singleBot?.name ?? room?.name ?? "Myriad"}</h1>
            {members.length >= 2 && (
              <span className="inline-flex items-center gap-1 text-[11px] text-muted-foreground" aria-label={`${members.length} 个成员`}>
                <Users className="h-3 w-3" />
                {members.length}
              </span>
            )}
            {waiting.length > 0 && (
              <Badge variant="destructive" className="ml-1">
                {waiting.length} 待批
              </Badge>
            )}
          </button>
          {statusButton}
        </div>
      )}

      <div className="sa-stage-actions">
        {!connected && (
          <Badge variant="destructive" role="status">
            重连中…
          </Badge>
        )}
        <Button variant="outline" size="xs" className="gap-2 text-muted-foreground" onClick={onOpenPalette} title="命令面板">
          <Search className="h-3.5 w-3.5" />
          <span className="hidden sm:inline">搜索</span>
          <kbd className="rounded border border-border bg-muted px-1 font-mono text-[10px]">
            {mac ? "⌘K" : "Ctrl K"}
          </kbd>
        </Button>
        {room && (
          <Button
            variant={pendingTasks > 0 ? "default" : "ghost"}
            size="xs"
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
            className={cn(trajectoryShown && "bg-accent text-foreground")}
            aria-label={trajectoryShown ? "收起轨迹" : "显示轨迹"}
            aria-pressed={trajectoryShown}
            title={trajectoryShown ? "收起右侧轨迹" : "显示右侧轨迹"}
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
