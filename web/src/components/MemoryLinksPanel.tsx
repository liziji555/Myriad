import { useCallback, useEffect, useState } from "react";
import { api } from "../api/client";
import { linkReason, memoryLabel, sortLinks } from "../api/memoryLinks";
import type { MemoryLink } from "../api/types";
import { useBots } from "./BotDirectoryContext";

/**
 * 右栏的「记忆关联」页：哪些记忆常被一起读。两周内一起读过两次，Bot 读一篇时会被递上另一篇；
 * 不再一起读就慢慢变淡，太淡的自动忘掉。只看不改。
 */
export function MemoryLinksPanel() {
  const bots = useBots();
  const [links, setLinks] = useState<MemoryLink[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    setBusy(true);
    try {
      setLinks(sortLinks(await api.memoryLinks()));
      setError(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setBusy(false);
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const name = (id: string) => bots.find((bot) => bot.id === id)?.name;
  const now = Date.now();

  return (
    <div className="sa-members">
      {error && (
        <p className="sa-form-error" role="alert">
          记忆关联没拉到：{error}
        </p>
      )}
      {links === null ? (
        !error && <p className="sa-panel-empty">正在加载…</p>
      ) : links.length === 0 ? (
        <p className="sa-panel-empty">还没有关联。Bot 半小时内先后读两篇记忆，就算一起读了一次。</p>
      ) : (
        <ol className="sa-audit" aria-label="记忆关联">
          {links.map((link) => (
            <li key={`${link.a}|${link.b}`} className="sa-audit-entry" data-recommended={link.recommended}>
              <div className="sa-audit-head">
                <span className="sa-audit-who">
                  {memoryLabel(link.a, name)} ↔ {memoryLabel(link.b, name)}
                </span>
              </div>
              <p className="sa-audit-summary">{linkReason(link, now)}</p>
            </li>
          ))}
        </ol>
      )}
      <div className="sa-audit-buttons">
        <button type="button" className="sa-button sa-button-quiet" disabled={busy} onClick={() => void load()}>
          {busy ? "正在刷新…" : "刷新"}
        </button>
      </div>
    </div>
  );
}
