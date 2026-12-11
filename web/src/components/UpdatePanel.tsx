import { useEffect, useState } from "react";
import { ArrowRight, ExternalLink, RefreshCw, X } from "lucide-react";
import { api } from "../api/client";
import type { DesktopState, DesktopUpdateInfo } from "../api/desktop";
import type { UpdateStatus } from "../api/types";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";

interface Props {
  serverVersion: string | null;
  desktop: DesktopState | null;
  invokeDesktop: ((command: string, args?: Record<string, unknown>) => Promise<unknown>) | null;
  initialServerUpdate: UpdateStatus | null;
  initialDesktopUpdate: DesktopUpdateInfo | null;
  onChecked(server: UpdateStatus | null, desktop: DesktopUpdateInfo | null): void;
  onClose(): void;
}

export function UpdatePanel({
  serverVersion,
  desktop,
  invokeDesktop,
  initialServerUpdate,
  initialDesktopUpdate,
  onChecked,
  onClose,
}: Props) {
  const [serverUpdate, setServerUpdate] = useState<UpdateStatus | null>(initialServerUpdate);
  const [desktopUpdate, setDesktopUpdate] = useState<DesktopUpdateInfo | null>(initialDesktopUpdate);
  const [checking, setChecking] = useState(false);
  const [busy, setBusy] = useState<"server" | "desktop" | "both" | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const checkAll = async () => {
    setChecking(true);
    setError(null);
    let nextServer: UpdateStatus | null = null;
    let nextDesktop: DesktopUpdateInfo | null = null;
    const errors: string[] = [];

    const tasks: Promise<void>[] = [
      api.checkUpdate().then(
        (found) => {
          nextServer = found;
          setServerUpdate(found);
        },
        (cause: unknown) => {
          errors.push(`服务端：${cause instanceof Error ? cause.message : String(cause)}`);
        },
      ),
    ];

    if (invokeDesktop) {
      tasks.push(
        (invokeDesktop("check_desktop_update") as Promise<DesktopUpdateInfo>).then(
          (found) => {
            nextDesktop = found;
            setDesktopUpdate(found);
          },
          (cause: unknown) => {
            errors.push(`桌面版：${cause instanceof Error ? cause.message : String(cause)}`);
          },
        ),
      );
    }

    await Promise.all(tasks);
    onChecked(nextServer ?? serverUpdate, nextDesktop ?? desktopUpdate);
    if (errors.length > 0) setError(errors.join("；"));
    setChecking(false);
  };

  useEffect(() => {
    void checkAll();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !busy) onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

  const updateServer = async () => {
    setError(null);
    setNotice("正在下载并校验服务端更新…");
    const result = await api.applyUpdate();
    setNotice(result.message);
    return result;
  };

  const updateDesktop = async () => {
    if (!invokeDesktop) return;
    setError(null);
    setNotice("正在下载并校验桌面更新…");
    const result = (await invokeDesktop("install_desktop_update")) as {
      version: string;
      path: string;
      silent?: boolean;
    };
    setNotice(
      result.silent
        ? `桌面版 v${result.version} 已校验，正在自动重启更新…`
        : `桌面版 v${result.version} 安装包已启动（${result.path}）。`,
    );
  };

  const runAction = async (kind: "server" | "desktop" | "both") => {
    setBusy(kind);
    setError(null);
    try {
      if (kind === "server") {
        await updateServer();
      } else if (kind === "desktop") {
        await updateDesktop();
      } else {
        const res = await updateServer();
        if (desktopUpdate?.can_download) {
          setNotice(`${res.message} 正在下载桌面版…`);
          await updateDesktop();
        }
      }
    } catch (cause) {
      setNotice(null);
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(null);
    }
  };

  const remoteServer = desktop?.current.mode === "server" ? desktop.current.server : null;
  const isRemote = remoteServer !== null;
  const isDesktopLocal = Boolean(invokeDesktop && !isRemote);

  const showServerUpdate = !isDesktopLocal && Boolean(serverUpdate?.can_self_update);
  const showDesktopUpdate = Boolean(invokeDesktop && desktopUpdate?.can_download);
  const canSyncBoth = showServerUpdate && showDesktopUpdate;
  const releaseUrl = serverUpdate?.release_url ?? desktopUpdate?.release_url ?? null;

  const desktopCurrent = desktopUpdate?.current ?? desktop?.version ?? serverVersion ?? "—";
  const serverCurrent = serverUpdate?.current ?? serverVersion ?? "—";

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-4"
      onMouseDown={(event) => event.target === event.currentTarget && !busy && onClose()}
    >
      <div
        className="flex max-h-[85vh] w-full max-w-md flex-col overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground shadow-2xl"
        role="dialog"
        aria-modal="true"
        aria-label="软件更新"
      >
        <header className="flex items-center justify-between border-b border-border px-4 py-3">
          <h2 className="text-sm font-semibold text-foreground">软件更新</h2>
          <Button variant="ghost" size="icon" disabled={busy !== null} onClick={onClose} aria-label="关闭">
            <X className="h-4 w-4" />
          </Button>
        </header>

        <section className="flex flex-col gap-3 overflow-y-auto p-4 text-xs">
          <div className="flex flex-col gap-2">
            {!isDesktopLocal && (
              <Card>
                <CardContent className="flex flex-col gap-1.5 pt-3">
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-medium text-foreground">
                      {remoteServer ? `远端服务端（${remoteServer}）` : "服务端（sa）"}
                    </span>
                    <StatusPill
                      checking={checking}
                      available={Boolean(serverUpdate?.available)}
                      hasLatest={Boolean(serverUpdate?.latest)}
                    />
                  </div>
                  <div className="flex items-center gap-1.5 font-mono text-[11px] text-muted-foreground">
                    <span>v{serverCurrent}</span>
                    {serverUpdate?.latest && serverUpdate.available && (
                      <>
                        <ArrowRight className="h-3 w-3" />
                        <strong className="text-foreground">v{serverUpdate.latest}</strong>
                      </>
                    )}
                  </div>
                </CardContent>
              </Card>
            )}

            {invokeDesktop && (
              <Card>
                <CardContent className="flex flex-col gap-1.5 pt-3">
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-medium text-foreground">
                      {isDesktopLocal ? "Myriad 桌面版" : "本机桌面版"}
                    </span>
                    <StatusPill
                      checking={checking}
                      available={Boolean(desktopUpdate?.available)}
                      hasLatest={Boolean(desktopUpdate?.latest)}
                    />
                  </div>
                  <div className="flex items-center gap-1.5 font-mono text-[11px] text-muted-foreground">
                    <span>v{desktopCurrent}</span>
                    {desktopUpdate?.latest && desktopUpdate.available && (
                      <>
                        <ArrowRight className="h-3 w-3" />
                        <strong className="text-foreground">v{desktopUpdate.latest}</strong>
                      </>
                    )}
                  </div>
                </CardContent>
              </Card>
            )}
          </div>

          {serverUpdate?.notes && (
            <pre className="max-h-40 overflow-y-auto rounded-md border border-border bg-muted/40 p-2.5 font-mono text-[11px] text-muted-foreground whitespace-pre-wrap">
              {serverUpdate.notes}
            </pre>
          )}

          {(canSyncBoth || showServerUpdate || showDesktopUpdate) && (
            <div className="flex flex-wrap items-center gap-2">
              {canSyncBoth && (
                <Button size="sm" disabled={busy !== null || checking} onClick={() => void runAction("both")}>
                  {busy === "both" ? "同步更新中…" : "同步更新全部"}
                </Button>
              )}
              {showServerUpdate && (
                <Button
                  variant={canSyncBoth ? "outline" : "default"}
                  size="sm"
                  disabled={busy !== null || checking}
                  onClick={() => void runAction("server")}
                >
                  {busy === "server" ? "更新中…" : canSyncBoth ? "仅更新服务端" : "更新服务端"}
                </Button>
              )}
              {showDesktopUpdate && (
                <Button
                  variant={canSyncBoth ? "outline" : "default"}
                  size="sm"
                  disabled={busy !== null || checking}
                  onClick={() => void runAction("desktop")}
                >
                  {busy === "desktop"
                    ? "下载中…"
                    : canSyncBoth
                      ? "仅更新桌面版"
                      : desktopUpdate?.latest
                        ? `更新至 v${desktopUpdate.latest}`
                        : "更新桌面版"}
                </Button>
              )}
            </div>
          )}

          <div className="flex items-center justify-between gap-2 border-t border-border pt-3">
            <Button variant="outline" size="xs" disabled={busy !== null || checking} onClick={() => void checkAll()}>
              <RefreshCw className="h-3 w-3" />
              {checking ? "检查中…" : "重新检查"}
            </Button>
            {releaseUrl && /^https?:\/\//i.test(releaseUrl) && (
              <a
                className="inline-flex items-center gap-1 text-[11px] text-muted-foreground hover:text-foreground"
                href={releaseUrl}
                target="_blank"
                rel="noreferrer"
              >
                GitHub Releases
                <ExternalLink className="h-3 w-3" />
              </a>
            )}
          </div>

          {notice && (
            <div role="status" className="rounded-md border border-border bg-muted/50 px-3 py-2 text-foreground">
              {notice}
            </div>
          )}
          {error && (
            <div role="alert" className="rounded-md border border-destructive/30 bg-destructive/10 px-3 py-2 text-destructive">
              {error}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}

function StatusPill({
  checking,
  available,
  hasLatest,
}: {
  checking: boolean;
  available: boolean;
  hasLatest: boolean;
}) {
  if (checking) return <Badge variant="outline">检查中…</Badge>;
  if (available) return <Badge variant="default">可更新</Badge>;
  if (hasLatest) return <Badge variant="secondary">已是最新</Badge>;
  return <Badge variant="outline">无发布</Badge>;
}
