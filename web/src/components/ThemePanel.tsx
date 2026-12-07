import {
  THEME_PRESETS,
  type CustomTheme,
  type Theme,
} from "../api/theme";

interface Props {
  theme: Theme;
  custom: CustomTheme;
  onSelectTheme(theme: Theme): void;
  onChangeCustom(custom: CustomTheme): void;
}

/**
 * Myriad 2.0 主题引擎设置面板：
 * 1. 选择官方预设（跟随系统 / Obsidian / Paper / Slate）；
 * 2. 用“底色 + 强调色”双色 DIY 实时派生整套界面配色。
 */
export function ThemePanel({ theme, custom, onSelectTheme, onChangeCustom }: Props) {
  const activePreset = THEME_PRESETS.find((p) => p.id === theme) ?? THEME_PRESETS[0]!;
  const currentBg = custom.bg ?? activePreset.bg;
  const currentAccent = custom.accent ?? activePreset.accent;
  const hasCustom = Boolean(custom.bg || custom.accent);

  return (
    <div className="sa-theme-panel">
      <section className="sa-theme-section">
        <div className="sa-theme-heading">官方主题预设</div>
        <div className="sa-theme-grid">
          {THEME_PRESETS.map((preset) => {
            const active = theme === preset.id;
            return (
              <button
                key={preset.id}
                type="button"
                className={active ? "sa-theme-card is-active" : "sa-theme-card"}
                onClick={() => onSelectTheme(preset.id)}
              >
                <span className="sa-theme-swatches" aria-hidden="true">
                  <span className="sa-theme-swatch" style={{ background: preset.bg }} />
                  <span className="sa-theme-swatch" style={{ background: preset.accent }} />
                </span>
                <span className="sa-theme-card-body">
                  <span className="sa-theme-card-title">{preset.label}</span>
                  <span className="sa-theme-card-desc">{preset.description}</span>
                </span>
              </button>
            );
          })}
        </div>
      </section>

      <section className="sa-theme-section">
        <div className="sa-theme-row-head">
          <span className="sa-theme-heading">双色 DIY 派生</span>
          {hasCustom ? (
            <button
              type="button"
              className="sa-link-btn"
              onClick={() => onChangeCustom({})}
            >
              恢复预设
            </button>
          ) : null}
        </div>
        <p className="sa-theme-hint">
          只需修改底色和强调色，文字明暗、侧栏层次、边框与高亮态都会自动计算。
        </p>
        <div className="sa-theme-pickers">
          <label className="sa-theme-picker">
            <span>底色</span>
            <span className="sa-theme-picker-input">
              <input
                type="color"
                value={currentBg}
                onChange={(e) => onChangeCustom({ ...custom, bg: e.target.value })}
              />
              <code>{currentBg}</code>
            </span>
          </label>
          <label className="sa-theme-picker">
            <span>强调色</span>
            <span className="sa-theme-picker-input">
              <input
                type="color"
                value={currentAccent}
                onChange={(e) => onChangeCustom({ ...custom, accent: e.target.value })}
              />
              <code>{currentAccent}</code>
            </span>
          </label>
        </div>
      </section>
    </div>
  );
}
