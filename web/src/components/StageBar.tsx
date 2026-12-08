import type { GlobalBotSignal, Presence } from "../api/presence";
import { presenceSummary } from "../api/presence";
import { THEME_LABEL, type Theme } from "../api/theme";
import type { Bot, BotId, Room } from "../api/types";
import { BotMascot, RoomMascotCollage } from "./BotMascot";
import { Icon } from "./Icon";
import { WindowControls } from "./WindowControls";
import { BrandMark } from "./Sidebar";

const THEME_ICON = {
  system: "auto",
  obsidian: "moon",
  paper: "sun",
  slate: "moon",
} as const;

interface Props {
  room: Room | undefined;
  members: readonly Bot[];
  presence: readonly Presence[];
  globalSignals: Readonly<Record<BotId, GlobalBotSignal>>;
  connected: boolean;
  /** 等人处理的任务有几个。 */
  pendingTasks: number;
  /** 工作树轨迹当前是否可见。 */
  trajectoryShown: boolean;
  /** 宽窗口：左栏常驻，这里只写房间名；窄窗口：点房间名开关抽屉。 */
  docked: boolean;
  roomsOpen: boolean;
  onToggleRooms(): void;
  onToggleTrajectory(): void;
  onOpenIdentity(): void;
  onShowTasks(): void;
  onOpenPalette(): void;
  theme: Theme;
  /** 换一种明暗：跟随系统 → 浅色 → 深色。 */
  onCycleTheme(): void;
  /** 点了一个 Bot 的牌子：跳到它正在做的那件事。 */
  onPick(row: Presence): void;
}

/**
 * 顶栏：居中一个胶囊（头像、名字，群聊再加成员数），旁边一行现场状态，右边是快捷操作。
 */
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
  const live = presence.filter(
    (row) => row.state !== "idle" && row.state !== "off",
  );
  const waiting = live.filter(
    (row) => row.state === "approval" || row.state === "asking",
  );
  // 顶栏只放一个胶囊和一行状态：成员再多也不往外排，点胶囊看成员。
  const statusRow = waiting[0] ?? live[0];
  const statusText = !statusRow
    ? null
    : singleBot
      ? statusRow.text
      : live.length > 1
        ? `${statusRow.name}：${statusRow.text}，共 ${live.length} 个在忙`
        : `${statusRow.name}：${statusRow.text}`;

  const statusButton =
    statusRow && statusText ? (
      <button
        type="button"
        className="sa-island-status"
        data-state={statusRow.state}
        disabled={!(statusRow.messageId || statusRow.taskId)}
        title={
          statusRow.messageId || statusRow.taskId
            ? `${statusText}（点一下去看）`
            : statusText
        }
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
          <span className="sa-stage-caret" aria-hidden="true" />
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
            title={
              singleBot
                ? `「${singleBot.name}」的档案和形象`
                : `查看 ${members.length} 个成员`
            }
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
                state={
                  singleSignal?.mascotState ??
                  (singleBot.enabled ? "idle" : "sleeping")
                }
                activeTool={singleSignal?.activeTool}
                size={24}
              />
            ) : members.length >= 2 ? (
              <RoomMascotCollage members={members} size={24} />
            ) : null}
            <h1 className="sa-room-title">
              {singleBot?.name ?? room?.name ?? "Myriad"}
            </h1>
            {members.length >= 2 && (
              <span
                className="sa-island-count"
                aria-label={`${members.length} 个成员`}
              >
                <Icon name="users" size={12} />
                {members.length}
              </span>
            )}
            {waiting.length > 0 && (
              <span className="sa-island-alert">{waiting.length} 待处理</span>
            )}
          </button>
          {statusButton}
        </div>
      )}

      <div className="sa-stage-actions">
        {!connected && (
          <span className="sa-stage-offline" role="status">
            连接中断，正在重连…
          </span>
        )}
        <button
          type="button"
          className="sa-stage-search"
          onClick={onOpenPalette}
          title="搜索、跳转"
        >
          <Icon name="search" />
          <span className="sa-stage-search-text">搜索、跳转</span>
          <kbd className="sa-kbd">{mac ? "⌘ K" : "Ctrl K"}</kbd>
        </button>
        {room && (
          <button
            type="button"
            className="sa-stage-button"
            data-alert={pendingTasks > 0}
            title="这个房间的任务"
            onClick={onShowTasks}
          >
            <Icon name="tasks" />
            <span>任务</span>
            {pendingTasks > 0 && (
              <span className="sa-count">{pendingTasks} 待处理</span>
            )}
          </button>
        )}
        <button
          type="button"
          className="sa-icon-button"
          title={`${THEME_LABEL[theme]}（点一下换）`}
          aria-label={`明暗：${THEME_LABEL[theme]}，点一下换`}
          onClick={onCycleTheme}
        >
          <Icon name={THEME_ICON[theme]} />
        </button>
        {room && (
          <button
            type="button"
            className="sa-icon-button"
            aria-label={
              trajectoryShown ? "收起右侧工作树轨迹" : "显示右侧工作树轨迹"
            }
            aria-pressed={trajectoryShown}
            title={
              trajectoryShown ? "收起右侧工作树轨迹" : "显示右侧工作树轨迹"
            }
            onClick={onToggleTrajectory}
          >
            <Icon name="split" />
          </button>
        )}
        <WindowControls />
      </div>
    </header>
  );
}
