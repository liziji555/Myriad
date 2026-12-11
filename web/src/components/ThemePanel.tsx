import { Check, RotateCcw } from "lucide-react";
import { THEME_PRESETS, type CustomTheme, type Theme } from "../api/theme";
import { Button } from "@/components/ui/button";
import { Separator } from "@/components/ui/separator";
import { cn } from "@/lib/utils";

interface Props {
  theme: Theme;
  custom: CustomTheme;
  onSelectTheme(theme: Theme): void;
  onChangeCustom(custom: CustomTheme): void;
}

export function ThemePanel({ theme, custom, onSelectTheme, onChangeCustom }: Props) {
  const activePreset = THEME_PRESETS.find((p) => p.id === theme) ?? THEME_PRESETS[0]!;
  const currentBg = custom.bg ?? activePreset.bg;
  const currentAccent = custom.accent ?? activePreset.accent;
  const hasCustom = Boolean(custom.bg || custom.accent);

  return (
    <div className="flex flex-col gap-4 p-3.5 text-xs">
      <section className="flex flex-col gap-2">
        <h4 className="px-0.5 text-xs font-medium text-foreground">主题预设</h4>
        <div className="grid grid-cols-1 gap-1.5">
          {THEME_PRESETS.map((preset) => {
            const active = theme === preset.id;
            return (
              <button
                key={preset.id}
                type="button"
                onClick={() => onSelectTheme(preset.id)}
                className={cn(
                  "flex items-center justify-between gap-3 rounded-lg border px-3 py-2.5 text-left transition-colors cursor-pointer",
                  active
                    ? "border-primary bg-accent text-foreground"
                    : "border-border bg-card text-foreground hover:bg-accent/60",
                )}
              >
                <div className="flex items-center gap-2.5 min-w-0">
                  <span className="flex items-center gap-1 shrink-0" aria-hidden="true">
                    <span
                      className="h-4 w-4 rounded-full border border-border"
                      style={{ background: preset.bg }}
                    />
                    <span
                      className="h-4 w-4 rounded-full border border-border"
                      style={{ background: preset.accent }}
                    />
                  </span>
                  <div className="flex flex-col min-w-0">
                    <span className="font-medium leading-tight">{preset.label}</span>
                    <span className="truncate text-[11px] text-muted-foreground">{preset.description}</span>
                  </div>
                </div>
                {active && <Check className="h-3.5 w-3.5 shrink-0 text-primary" />}
              </button>
            );
          })}
        </div>
      </section>

      <Separator />

      <section className="flex flex-col gap-2.5">
        <div className="flex items-center justify-between px-0.5">
          <h4 className="text-xs font-medium text-foreground">双色自定义</h4>
          {hasCustom && (
            <Button variant="ghost" size="xs" onClick={() => onChangeCustom({})}>
              <RotateCcw className="h-3 w-3" />
              恢复预设
            </Button>
          )}
        </div>
        <div className="grid grid-cols-2 gap-2">
          <label className="flex items-center justify-between rounded-md border border-border bg-card px-2.5 py-2 cursor-pointer hover:bg-accent/40">
            <span className="text-muted-foreground">底色</span>
            <span className="flex items-center gap-1.5">
              <input
                type="color"
                value={currentBg}
                className="h-5 w-5 cursor-pointer rounded border-0 bg-transparent p-0"
                onChange={(e) => onChangeCustom({ ...custom, bg: e.target.value })}
              />
              <code className="font-mono text-[11px] text-foreground">{currentBg}</code>
            </span>
          </label>
          <label className="flex items-center justify-between rounded-md border border-border bg-card px-2.5 py-2 cursor-pointer hover:bg-accent/40">
            <span className="text-muted-foreground">强调色</span>
            <span className="flex items-center gap-1.5">
              <input
                type="color"
                value={currentAccent}
                className="h-5 w-5 cursor-pointer rounded border-0 bg-transparent p-0"
                onChange={(e) => onChangeCustom({ ...custom, accent: e.target.value })}
              />
              <code className="font-mono text-[11px] text-foreground">{currentAccent}</code>
            </span>
          </label>
        </div>
      </section>
    </div>
  );
}
