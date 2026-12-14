import { useEffect, useMemo, useRef, useState } from "react";
import { Search } from "lucide-react";
import {
  GROUP_LABEL,
  PALETTE_TABS,
  loadRecents,
  pushRecent,
  saveRecents,
  searchPalette,
  type PaletteItem,
  type PaletteTab,
} from "../api/palette";
import { Badge } from "@/components/ui/badge";
import { cn } from "@/lib/utils";

export interface PaletteEntry extends PaletteItem {
  run(): void;
}

interface Props {
  entries: readonly PaletteEntry[];
  onClose(): void;
}

/** 命令面板（Ctrl/Cmd+K）。 */
export function CommandPalette({ entries, onClose }: Props) {
  const [query, setQuery] = useState("");
  const [tab, setTab] = useState<PaletteTab>("all");
  const [cursor, setCursor] = useState(0);
  const [recents] = useState(loadRecents);
  const list = useRef<HTMLUListElement>(null);

  const found = useMemo(() => searchPalette(entries, query, tab, recents), [entries, query, tab, recents]);
  const active = Math.min(cursor, Math.max(found.length - 1, 0));
  const showRecents = query.trim() === "";

  useEffect(() => {
    list.current?.querySelector('[aria-selected="true"]')?.scrollIntoView({ block: "nearest" });
  }, [active, found]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !event.isComposing) {
        event.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const choose = (item: PaletteItem | undefined) => {
    const entry = entries.find((candidate) => candidate.id === item?.id);
    if (!entry) return;
    saveRecents(pushRecent(recents, entry.id));
    onClose();
    entry.run();
  };

  const moveTab = (step: number) => {
    const at = PALETTE_TABS.findIndex(({ id }) => id === tab);
    const next = PALETTE_TABS[(at + step + PALETTE_TABS.length) % PALETTE_TABS.length];
    if (next) setTab(next.id);
    setCursor(0);
  };

  return (
    <div
      className="sa-backdrop-animate fixed inset-0 z-50 flex items-start justify-center bg-black/40 pt-[12vh] px-4"
      onMouseDown={(event) => event.target === event.currentTarget && onClose()}
    >
      <div
        className="sa-modal-animate w-full max-w-lg overflow-hidden rounded-2xl border border-border/80 bg-popover text-popover-foreground"
        role="dialog"
        aria-modal="true"
        aria-label="命令面板"
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing) return;
          if (event.key === "Escape") onClose();
          else if (event.key === "ArrowDown") setCursor(found.length === 0 ? 0 : (active + 1) % found.length);
          else if (event.key === "ArrowUp")
            setCursor(found.length === 0 ? 0 : (active - 1 + found.length) % found.length);
          else if (event.key === "Enter") choose(found[active]);
          else if (event.key === "Tab") moveTab(event.shiftKey ? -1 : 1);
          else return;
          event.preventDefault();
        }}
      >
        <div className="flex items-center gap-2.5 border-b border-border/80 px-4">
          <Search className="h-4 w-4 shrink-0 text-muted-foreground" />
          <input
            className="h-12 w-full bg-transparent text-sm text-foreground outline-none placeholder:text-muted-foreground"
            autoFocus
            value={query}
            placeholder="搜索房间、Bot、任务或命令…"
            aria-label="搜索"
            role="combobox"
            aria-expanded="true"
            aria-controls="sa-palette-list"
            aria-activedescendant={found[active] ? `sa-palette-${active}` : undefined}
            onChange={(event) => {
              setQuery(event.target.value);
              setCursor(0);
            }}
          />
        </div>

        <div className="flex items-center gap-1 border-b border-border/80 px-3 py-2" role="tablist" aria-label="分类">
          {PALETTE_TABS.map(({ id, label }) => (
            <button
              key={id}
              type="button"
              role="tab"
              tabIndex={-1}
              aria-selected={tab === id}
              className={cn(
                "rounded-full px-2.5 py-1 text-xs font-medium transition-colors cursor-pointer",
                tab === id
                  ? "bg-primary/12 text-primary"
                  : "text-muted-foreground hover:bg-accent hover:text-foreground",
              )}
              onClick={() => {
                setTab(id);
                setCursor(0);
              }}
            >
              {label}
            </button>
          ))}
        </div>

        {found.length === 0 ? (
          <p className="py-10 text-center text-xs text-muted-foreground">没有匹配项。</p>
        ) : (
          <ul
            className="max-h-80 overflow-y-auto p-2"
            id="sa-palette-list"
            role="listbox"
            ref={list}
          >
            {found.map((item, index) => (
              <li
                key={item.id}
                id={`sa-palette-${index}`}
                role="option"
                aria-selected={index === active}
                className={cn(
                  "flex items-center gap-2.5 rounded-lg px-3 py-2.5 text-xs cursor-pointer transition-colors duration-100",
                  index === active ? "bg-accent text-foreground" : "text-foreground/90",
                )}
                onMouseMove={() => setCursor(index)}
                onClick={() => choose(item)}
              >
                <Badge variant="outline" className="shrink-0 font-normal">
                  {showRecents && recents.includes(item.id) ? "最近" : GROUP_LABEL[item.group]}
                </Badge>
                <span className="truncate font-medium">{item.title}</span>
                {item.hint && <span className="ml-auto truncate text-[11px] text-muted-foreground">{item.hint}</span>}
                {item.shortcut && (
                  <kbd className="ml-auto shrink-0 rounded-md border border-border bg-muted px-1.5 py-0.5 font-mono text-[10px] text-muted-foreground">
                    {item.shortcut}
                  </kbd>
                )}
              </li>
            ))}
          </ul>
        )}

        <div className="flex items-center gap-3.5 border-t border-border/80 bg-muted/35 px-4 py-2 text-[11px] text-muted-foreground">
          <span>↑↓ 选择</span>
          <span>↵ 打开</span>
          <span>Tab 分类</span>
          <span>Esc 关闭</span>
        </div>
      </div>
    </div>
  );
}
