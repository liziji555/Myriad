import { useEffect, useState, type FormEvent } from "react";
import { Unlink } from "lucide-react";
import {
  looksLikeRepo,
  minutesLeft,
  pairingCommand,
  pairingGroupCommand,
  pairingLink,
  repoFromInput,
} from "../api/links";
import type { LinkActions } from "../api/useWorkspace";
import type { Link, Pairing, Room } from "../api/types";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Separator } from "@/components/ui/separator";

interface Props {
  room: Room;
  links: readonly Link[];
  actions: LinkActions;
}

export function LinksPanel({ room, links, actions }: Props) {
  const [repo, setRepo] = useState("");
  const [pairing, setPairing] = useState<Pairing | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [, setTick] = useState(0);

  useEffect(() => {
    setPairing(null);
    setError(null);
  }, [room.id]);

  useEffect(() => {
    if (!pairing) return;
    const timer = setInterval(() => setTick((n) => n + 1), 30_000);
    return () => clearInterval(timer);
  }, [pairing]);

  const run = async (action: () => Promise<unknown>) => {
    setError(null);
    setBusy(true);
    try {
      await action();
      return true;
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
      return false;
    } finally {
      setBusy(false);
    }
  };

  const repos = links.filter((link) => link.source === "github");
  const chats = links.filter((link) => link.source === "telegram");
  const wanted = repoFromInput(repo);
  const left = pairing ? minutesLeft(pairing) : 0;
  const link = pairing ? pairingLink(pairing) : undefined;
  const groupCommand = pairing ? pairingGroupCommand(pairing) : undefined;

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (await run(() => actions.linkRepo(room.id, wanted))) setRepo("");
  };

  const renderList = (items: readonly Link[], label: string) => (
    <ul className="flex flex-col divide-y divide-border rounded-lg border border-border bg-card" aria-label={label}>
      {items.map((item) => (
        <li key={item.id} className="flex items-center justify-between gap-2 px-3 py-2">
          <span className="truncate font-medium text-foreground" title={item.external}>
            {item.title}
          </span>
          <Button
            variant="ghost"
            size="xs"
            className="text-destructive hover:text-destructive"
            disabled={busy}
            onClick={() => {
              if (window.confirm(`断开「${item.title}」？`)) void run(() => actions.remove(item.id));
            }}
          >
            <Unlink className="h-3 w-3" />
            断开
          </Button>
        </li>
      ))}
    </ul>
  );

  return (
    <div className="flex flex-col gap-4 p-3.5 text-xs">
      {error && (
        <div role="alert" className="rounded-md border border-destructive/30 bg-destructive/10 px-3 py-2 text-destructive">
          {error}
        </div>
      )}

      <section className="flex flex-col gap-2" aria-labelledby="sa-links-github">
        <h3 id="sa-links-github" className="px-0.5 text-xs font-medium text-foreground">
          GitHub 仓库
        </h3>
        {repos.length === 0 ? (
          <p className="px-0.5 text-muted-foreground">未连接仓库。</p>
        ) : (
          renderList(repos, "已连接 GitHub 仓库")
        )}
        <form className="flex items-center gap-2" onSubmit={(event) => void submit(event)}>
          <Input
            value={repo}
            spellCheck={false}
            placeholder="owner/name"
            aria-label="GitHub 仓库（owner/name）"
            onChange={(event) => setRepo(event.target.value)}
          />
          <Button type="submit" variant="outline" size="sm" disabled={busy || !looksLikeRepo(wanted)}>
            连接
          </Button>
        </form>
        <p className="px-0.5 text-[11px] text-muted-foreground">
          Webhook 地址：<code>/hooks/github</code>，密钥取环境变量 <code>GITHUB_WEBHOOK_SECRET</code>。
        </p>
      </section>

      <Separator />

      <section className="flex flex-col gap-2" aria-labelledby="sa-links-telegram">
        <h3 id="sa-links-telegram" className="px-0.5 text-xs font-medium text-foreground">
          Telegram
        </h3>
        {chats.length === 0 ? (
          <p className="px-0.5 text-muted-foreground">未连接聊天。</p>
        ) : (
          renderList(chats, "已连接 Telegram 聊天")
        )}
        {pairing && left > 0 ? (
          <div className="flex flex-col gap-1.5 rounded-lg border border-border bg-muted/40 p-3" role="status">
            <p className="text-muted-foreground">私聊发送配对命令：</p>
            <code className="rounded border border-border bg-background px-2 py-1 font-mono text-[11px] text-foreground">
              {pairingCommand(pairing)}
            </code>
            {link ? (
              <a
                href={link}
                target="_blank"
                rel="noreferrer"
                className="text-primary underline underline-offset-2"
              >
                打开 @{pairing.bot_username} 私聊
              </a>
            ) : (
              <p className="text-[11px] text-muted-foreground">
                请先配置环境变量 <code>TELEGRAM_BOT_TOKEN</code> 后重启服务。
              </p>
            )}
            {groupCommand && (
              <>
                <p className="mt-1 text-muted-foreground">群聊配对命令：</p>
                <code className="rounded border border-border bg-background px-2 py-1 font-mono text-[11px] text-foreground">
                  {groupCommand}
                </code>
              </>
            )}
            <p className="text-[11px] text-muted-foreground">一次性有效 · 剩余 {left} 分钟</p>
          </div>
        ) : (
          pairing && <p className="px-0.5 text-[11px] text-muted-foreground">配对码已过期。</p>
        )}
        <Button
          variant="outline"
          size="sm"
          className="w-fit"
          disabled={busy}
          onClick={() => void run(async () => setPairing(await actions.pair(room.id)))}
        >
          {pairing ? "重新生成配对码" : "生成配对码"}
        </Button>
      </section>
    </div>
  );
}
