import type {
  Bot,
  BotRef,
  Event,
  Handoff,
  Link,
  LinkRef,
  Notice,
  Room,
  RoomId,
  Routine,
  RoutineRef,
} from "./types";

export interface Workspace {
  readonly rooms: readonly Room[];
  readonly bots: readonly Bot[];
  /** 还没收起来的提醒，新的在前。 */
  readonly notices: readonly Notice[];
  /** 所有房间的定时任务，按建的先后。 */
  readonly routines: readonly Routine[];
  /** 所有房间和外面的连接（GitHub 仓库、Telegram 聊天），按建的先后。 */
  readonly links: readonly Link[];
  /** 跨房间派出去的活，先派的在前。 */
  readonly handoffs: readonly Handoff[];
}

export const emptyWorkspace: Workspace = {
  rooms: [],
  bots: [],
  notices: [],
  routines: [],
  links: [],
  handoffs: [],
};

/** 在这个房间里要显示的提醒：关于这个房间的，和不专属于哪个房间的。 */
export function noticesFor(notices: readonly Notice[], roomId: RoomId | null): Notice[] {
  return notices.filter((notice) => notice.room_id === null || notice.room_id === roomId);
}

/** 把一条事件应用到本地状态。同一条事件应用多次，结果不变。 */
export function applyEvent(state: Workspace, event: Event): Workspace {
  switch (event.kind) {
    case "room.created": {
      const room = event.payload as Room;
      return { ...state, rooms: [room, ...state.rooms.filter((r) => r.id !== room.id)] };
    }
    case "room.updated": {
      const room = event.payload as Room;
      // 位置不变：改名、换成员不该让房间在列表里跳来跳去。
      const known = state.rooms.some((r) => r.id === room.id);
      return {
        ...state,
        rooms: known ? state.rooms.map((r) => (r.id === room.id ? room : r)) : [room, ...state.rooms],
      };
    }
    case "room.deleted": {
      const gone = event.payload as { id: RoomId };
      return {
        ...state,
        rooms: state.rooms.filter((r) => r.id !== gone.id),
        notices: state.notices.filter((n) => n.room_id !== gone.id),
        routines: state.routines.filter((r) => r.room_id !== gone.id),
        links: state.links.filter((l) => l.room_id !== gone.id),
        handoffs: state.handoffs.filter(
          (h) => h.origin_room_id !== gone.id && h.target_room_id !== gone.id,
        ),
      };
    }
    case "bot.created":
    case "bot.updated": {
      const bot = event.payload as Bot;
      const known = state.bots.some((b) => b.id === bot.id);
      return {
        ...state,
        bots: known ? state.bots.map((b) => (b.id === bot.id ? bot : b)) : [...state.bots, bot],
      };
    }
    case "bot.deleted": {
      const gone = event.payload as BotRef;
      // 它负责的定时任务跟着一起没了。
      return {
        ...state,
        bots: state.bots.filter((b) => b.id !== gone.id),
        routines: state.routines.filter((r) => r.bot_id !== gone.id),
      };
    }
    case "routine.created":
    case "routine.updated": {
      const routine = event.payload as Routine;
      const known = state.routines.some((r) => r.id === routine.id);
      return {
        ...state,
        routines: known
          ? state.routines.map((r) => (r.id === routine.id ? routine : r))
          : [...state.routines, routine],
      };
    }
    case "routine.deleted": {
      const gone = event.payload as RoutineRef;
      return { ...state, routines: state.routines.filter((r) => r.id !== gone.id) };
    }
    case "link.created": {
      const link = event.payload as Link;
      // 一个仓库、一个聊天只连一个房间：改连到别的房间时，原来那条换掉。
      if (state.links.some((l) => l.id === link.id)) {
        return { ...state, links: state.links.map((l) => (l.id === link.id ? link : l)) };
      }
      const others = state.links.filter(
        (l) => !(l.source === link.source && l.external === link.external),
      );
      return { ...state, links: [...others, link] };
    }
    case "link.deleted": {
      const gone = event.payload as LinkRef;
      return { ...state, links: state.links.filter((l) => l.id !== gone.id) };
    }
    case "handoff.created":
    case "handoff.updated": {
      const handoff = event.payload as Handoff;
      const known = state.handoffs.some((h) => h.id === handoff.id);
      return {
        ...state,
        handoffs: known
          ? state.handoffs.map((h) => (h.id === handoff.id ? handoff : h))
          : [...state.handoffs, handoff],
      };
    }
    case "notice.created":
    case "notice.updated": {
      const notice = event.payload as Notice;
      const others = state.notices.filter((n) => n.id !== notice.id);
      if (notice.dismissed_at !== null) return { ...state, notices: others };
      const notices = [notice, ...others].sort(
        (a, b) => b.created_at - a.created_at || b.id.localeCompare(a.id),
      );
      return { ...state, notices };
    }
    default:
      // 消息类事件归 chat.ts 管。
      return state;
  }
}
