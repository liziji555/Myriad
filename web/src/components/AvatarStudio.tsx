import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Upload, X } from "lucide-react";
import {
  isArchetypeShape,
  MASCOT_COLORS,
  MASCOT_SHAPES,
  resolveMascotColor,
  resolveMascotShape,
  type MascotColorId,
  type MascotShapeDef,
  type MascotShapeId,
  type MascotState,
} from "../api/mascotShapes";
import { BotMascot } from "./BotMascot";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

const PREVIEW_STATES: readonly { id: MascotState; label: string }[] = [
  { id: "idle", label: "空闲" },
  { id: "thinking", label: "思考" },
  { id: "searching", label: "检索" },
  { id: "working", label: "工作中" },
  { id: "sending", label: "派活" },
  { id: "waiting", label: "等审批" },
  { id: "done", label: "完成" },
  { id: "error", label: "报错" },
  { id: "sleeping", label: "休眠" },
];

export interface AvatarDraft {
  avatar_shape: string;
  avatar_color: string;
  avatar_image: string;
}

async function cropAvatarFile(file: File): Promise<string> {
  const dataUrl = await new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ""));
    reader.onerror = () => reject(new Error("读取图片失败"));
    reader.readAsDataURL(file);
  });
  const img = await new Promise<HTMLImageElement>((resolve, reject) => {
    const el = new Image();
    el.onload = () => resolve(el);
    el.onerror = () => reject(new Error("无法解析该图片"));
    el.src = dataUrl;
  });
  const side = 160;
  const canvas = document.createElement("canvas");
  canvas.width = side;
  canvas.height = side;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("浏览器不支持图片裁剪");
  const minDim = Math.min(img.width, img.height);
  const sx = (img.width - minDim) / 2;
  const sy = (img.height - minDim) / 2;
  ctx.drawImage(img, sx, sy, minDim, minDim, 0, 0, side, side);
  const webp = canvas.toDataURL("image/webp", 0.88);
  if (webp.startsWith("data:image/webp;base64,") && webp.length < 250_000) return webp;
  const png = canvas.toDataURL("image/png");
  if (png.length < 250_000) return png;
  return canvas.toDataURL("image/jpeg", 0.85);
}

interface Props {
  botId: string;
  botName: string;
  isMaster?: boolean;
  initial: AvatarDraft;
  onSave(draft: AvatarDraft): Promise<void> | void;
  onClose(): void;
}

/**
 * 形象工作室弹窗：
 * - 统一收拢 34 款 3D 立体造型（无冗余分类）与自定义上传图片；
 * - 实时预览 9 大状态、眼部跟鼠、摸头微笑与点击弹跳/专属动作。
 */
export function AvatarStudioModal({
  botId,
  botName,
  isMaster = false,
  initial,
  onSave,
  onClose,
}: Props) {
  const defaultShape = resolveMascotShape(botId, initial.avatar_shape, isMaster).id;
  const defaultColor = resolveMascotColor(botId, initial.avatar_color, isMaster && !isArchetypeShape(defaultShape)).id;
  const [shape, setShape] = useState<MascotShapeId>(defaultShape);
  const [color, setColor] = useState<MascotColorId>(defaultColor);
  const [image, setImage] = useState(initial.avatar_image);
  const [tab, setTab] = useState<"mascot" | "upload">(initial.avatar_image ? "upload" : "mascot");
  const [previewState, setPreviewState] = useState<MascotState>("idle");
  const [burstTick, setBurstTick] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape" && !busy) {
        event.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

  const pickShape = (def: MascotShapeDef) => {
    setShape(def.id);
    setImage("");
    if (def.defaultColor) setColor(def.defaultColor);
    if (isArchetypeShape(def.id)) setBurstTick((t) => t + 1);
  };

  const handleFile = async (file: File | undefined) => {
    if (!file) return;
    setError(null);
    try {
      const encoded = await cropAvatarFile(file);
      setImage(encoded);
      setTab("upload");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const handleSave = async () => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      await onSave({
        avatar_shape: tab === "upload" ? "" : shape,
        avatar_color: tab === "upload" ? "" : color,
        avatar_image: tab === "upload" ? image : "",
      });
      onClose();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(false);
    }
  };

  const modal = (
    <div
      className="sa-backdrop-animate fixed inset-0 z-[70] flex items-center justify-center bg-black/45 p-4"
      onMouseDown={(event) => event.target === event.currentTarget && !busy && onClose()}
    >
      <div
        className="sa-modal-animate flex max-h-[90vh] w-full max-w-[560px] flex-col overflow-hidden rounded-2xl border border-border/80 bg-popover text-popover-foreground"
        role="dialog"
        aria-modal="true"
        aria-label="自定义 Bot 形象"
      >
        <header className="flex items-center justify-between border-b border-border/80 px-5 py-4">
          <div>
            <h2 className="text-[15px] font-semibold text-foreground">
              {botName ? `「${botName}」的专属形象` : "定制 Bot 专属形象"}
            </h2>
            <p className="mt-0.5 text-[11.5px] text-muted-foreground">
              眼睛跟随鼠标、悬停微笑、点击弹跳，自由组合造型与配色
            </p>
          </div>
          <Button variant="ghost" size="icon" className="rounded-full" disabled={busy} onClick={onClose} aria-label="关闭">
            <X className="h-4 w-4" />
          </Button>
        </header>

        <div className="flex flex-1 flex-col gap-4 overflow-y-auto px-5 py-4 text-xs">
          {/* 实时 3D 舞台预览 */}
          <div className="flex flex-col items-center gap-4 rounded-2xl border border-border/80 bg-muted/50 p-4 sm:flex-row">
            <div className="flex shrink-0 flex-col items-center gap-1 min-w-[96px]">
              <BotMascot
                id={botId}
                name={botName || "Bot"}
                isMaster={isMaster && tab !== "upload" && !isArchetypeShape(shape)}
                shape={tab === "upload" ? "" : shape}
                color={tab === "upload" ? "" : color}
                image={tab === "upload" ? image : ""}
                state={previewState}
                size={84}
                gaze
                interactive
                burstTick={burstTick}
              />
              <span className="text-[10.5px] text-muted-foreground">点击可互动</span>
            </div>

            <div className="flex min-w-0 flex-1 flex-wrap gap-1.5">
              {PREVIEW_STATES.map((st) => (
                <button
                  key={st.id}
                  type="button"
                  onClick={() => setPreviewState(st.id)}
                  className={cn(
                    "rounded-full px-2.5 py-1 text-[11px] font-medium transition-colors cursor-pointer",
                    previewState === st.id
                      ? "bg-primary text-primary-foreground"
                      : "bg-background/80 text-muted-foreground hover:bg-background hover:text-foreground",
                  )}
                >
                  {st.label}
                </button>
              ))}
            </div>
          </div>

          {/* 极简两页签：角色造型 / 上传图片 */}
          <div className="grid grid-cols-2 gap-1 rounded-xl bg-muted/65 p-1" role="tablist">
            <button
              type="button"
              role="tab"
              aria-selected={tab === "mascot"}
              onClick={() => setTab("mascot")}
              className={cn(
                "rounded-lg py-1.5 text-xs font-medium transition-all cursor-pointer",
                tab === "mascot"
                  ? "bg-background text-foreground shadow-xs"
                  : "text-muted-foreground hover:text-foreground",
              )}
            >
              角色造型 ({MASCOT_SHAPES.length})
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={tab === "upload"}
              onClick={() => setTab("upload")}
              className={cn(
                "inline-flex items-center justify-center gap-1.5 rounded-lg py-1.5 text-xs font-medium transition-all cursor-pointer",
                tab === "upload"
                  ? "bg-background text-foreground shadow-xs"
                  : "text-muted-foreground hover:text-foreground",
              )}
            >
              <Upload className="h-3.5 w-3.5" />
              上传图片
            </button>
          </div>

          {tab === "mascot" && (
            <>
              <div className="grid max-h-[248px] grid-cols-5 gap-1.5 overflow-y-auto pr-1 sm:grid-cols-6">
                {MASCOT_SHAPES.map((def) => {
                  const selected = shape === def.id;
                  return (
                    <button
                      key={def.id}
                      type="button"
                      title={def.label}
                      aria-label={def.label}
                      onClick={() => pickShape(def)}
                      className={cn(
                        "flex flex-col items-center justify-center gap-1 rounded-xl border p-2 transition-all duration-150 cursor-pointer",
                        selected
                          ? "border-primary/75 bg-primary/10 shadow-xs"
                          : "border-border/75 bg-background/60 hover:border-border hover:bg-accent",
                      )}
                    >
                      <BotMascot
                        id={`${botId}-${def.id}`}
                        name={def.label}
                        shape={def.id}
                        color={selected ? color : (def.defaultColor ?? color)}
                        size={36}
                        state="idle"
                        gaze={false}
                        interactive={false}
                        showBadge={false}
                      />
                    </button>
                  );
                })}
              </div>

              <div className="flex flex-col gap-2">
                <span className="text-[11.5px] font-medium text-foreground">配色</span>
                <div className="flex flex-wrap gap-2">
                  {MASCOT_COLORS.map((c) => {
                    const selected = color === c.id;
                    return (
                      <button
                        key={c.id}
                        type="button"
                        title={c.label}
                        aria-label={c.label}
                        onClick={() => setColor(c.id)}
                        className={cn(
                          "h-6 w-6 rounded-full border-2 transition-transform cursor-pointer hover:scale-110",
                          selected ? "border-foreground scale-110 ring-2 ring-primary/40" : "border-transparent",
                        )}
                        style={{ backgroundColor: c.stops[1] }}
                      />
                    );
                  })}
                </div>
              </div>
            </>
          )}

          {tab === "upload" && (
            <div className="flex flex-col items-center gap-3 rounded-xl border border-dashed border-border p-6 text-center">
              <input
                ref={fileRef}
                type="file"
                accept="image/*"
                className="hidden"
                onChange={(e) => void handleFile(e.target.files?.[0])}
              />
              <Button variant="outline" size="sm" onClick={() => fileRef.current?.click()}>
                <Upload className="h-3.5 w-3.5" />
                选择本地图片（自动居中裁剪 160×160）
              </Button>
              {image && (
                <button
                  type="button"
                  onClick={() => setImage("")}
                  className="text-[11px] text-destructive hover:underline cursor-pointer"
                >
                  清除已上传图片
                </button>
              )}
            </div>
          )}

          {error && (
            <div role="alert" className="rounded-lg border border-destructive/30 bg-destructive/10 px-3 py-2 text-destructive">
              {error}
            </div>
          )}
        </div>

        <footer className="flex items-center justify-end gap-2 border-t border-border/80 px-5 py-3.5">
          <Button variant="ghost" size="sm" disabled={busy} onClick={onClose}>
            取消
          </Button>
          <Button size="sm" className="px-4" disabled={busy} onClick={() => void handleSave()}>
            {busy ? "保存中…" : "应用形象"}
          </Button>
        </footer>
      </div>
    </div>
  );

  return typeof document !== "undefined" ? createPortal(modal, document.body) : modal;
}
