import { useCallback, useEffect, useState } from "react";
import { api } from "../api/client";
import { EXTENSIONS_CHANGED } from "../api/extensions";
import {
  PLUGINS_CHANGED,
  PLUGIN_STATE_LABEL,
  canTogglePluginEnabled,
  capabilityLabel,
  configDraftOf,
  enforcementLabel,
  originLabel,
  parseDirtyConfigDraft,
  permissionRows,
  pluginDot,
} from "../api/plugins";
import type { PluginInstallPreview, PluginSummary } from "../api/types";

/** 齿轮菜单里的「插件」页（总纲 §5.9、P2-7）：安装（查权限再确认）、启停、换版本、重启、改配置、看日志与卸载。 */
export function PluginsPanel() {
  const [plugins, setPlugins] = useState<PluginSummary[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busyPlugin, setBusyPlugin] = useState<string | null>(null);

  // 两阶段安装：先输入来源预检权限，再点确认落盘。
  const [installOpen, setInstallOpen] = useState(false);
  const [sourceInput, setSourceInput] = useState("");
  const [shaInput, setShaInput] = useState("");
  const [preview, setPreview] = useState<PluginInstallPreview | null>(null);
  const [installBusy, setInstallBusy] = useState(false);

  // 单个插件详情展开（版本切换 / 权限 / 配置 / 日志 / 卸载）
  const [expanded, setExpanded] = useState<string | null>(null);
  const [versionPick, setVersionPick] = useState<Record<string, string>>({});
  // 仅保存用户实际改动的脏字段；未改动的字段直接派生自最新服务端快照，避免覆盖 CLI/并发改动或隐藏键。
  const [dirtyConfig, setDirtyConfig] = useState<Record<string, Record<string, string>>>({});
  const [logsByPlugin, setLogsByPlugin] = useState<Record<string, string[]>>({});
  const [logsLoading, setLogsLoading] = useState<string | null>(null);
  const [removeTarget, setRemoveTarget] = useState<string | null>(null);
  const [keepData, setKeepData] = useState(true);

  const load = useCallback(async () => {
    try {
      const list = await api.listPlugins();
      setPlugins(list);
      setVersionPick((prev) => {
        const next = { ...prev };
        for (const item of list) {
          if (!next[item.name] || !item.installed_versions.includes(next[item.name]!)) {
            next[item.name] = item.version;
          }
        }
        return next;
      });
      setError(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  }, []);

  useEffect(() => {
    void load();
    const onChanged = () => void load();
    window.addEventListener(PLUGINS_CHANGED, onChanged);
    return () => window.removeEventListener(PLUGINS_CHANGED, onChanged);
  }, [load]);

  const loadLogs = useCallback(async (name: string) => {
    setLogsLoading(name);
    try {
      const resp = await api.pluginLogs(name);
      setLogsByPlugin((prev) => ({ ...prev, [name]: resp.lines }));
      setError(null);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setLogsLoading(null);
  }, []);

  const toggleExpand = (plugin: PluginSummary) => {
    if (expanded === plugin.name) {
      setExpanded(null);
      return;
    }
    setExpanded(plugin.name);
    setRemoveTarget(null);
    setKeepData(true);
    setVersionPick((prev) => ({ ...prev, [plugin.name]: plugin.version }));
    void loadLogs(plugin.name);
  };

  const handlePrepareInstall = async () => {
    const trimmed = sourceInput.trim();
    if (!trimmed) {
      setError("请输入插件目录路径或 git+https:// 仓库地址");
      return;
    }
    setInstallBusy(true);
    setError(null);
    setNotice(null);
    try {
      const result = await api.preparePluginInstall({
        source: trimmed,
        ...(shaInput.trim() ? { sha256: shaInput.trim() } : {}),
      });
      setPreview(result);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setInstallBusy(false);
  };

  const handleConfirmInstall = async (enable: boolean) => {
    if (!preview) return;
    setInstallBusy(true);
    setError(null);
    try {
      const installed = await api.confirmPluginInstall(preview.name, {
        install_id: preview.install_id,
        enable,
      });
      setPreview(null);
      setSourceInput("");
      setShaInput("");
      setInstallOpen(false);
      setNotice(`已安装插件「${installed.name}@${installed.version}」`);
      setExpanded(installed.name);
      await load();
      window.dispatchEvent(new Event(EXTENSIONS_CHANGED));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setInstallBusy(false);
  };

  const runAction = async (name: string, successMessage: string, fn: () => Promise<unknown>) => {
    setBusyPlugin(name);
    setError(null);
    setNotice(null);
    try {
      await fn();
      setNotice(successMessage);
      await load();
      window.dispatchEvent(new Event(EXTENSIONS_CHANGED));
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setBusyPlugin(null);
  };

  const handleSaveConfig = async (plugin: PluginSummary) => {
    const dirty = dirtyConfig[plugin.name] ?? {};
    if (Object.keys(dirty).length === 0) {
      setNotice("配置没有改动");
      return;
    }
    const parsed = parseDirtyConfigDraft(plugin.config_schema, dirty);
    if (!parsed.ok) {
      setError(parsed.error);
      return;
    }
    await runAction(plugin.name, `已保存插件「${plugin.name}」的配置`, async () => {
      await api.updatePluginConfig(plugin.name, {
        config: parsed.updates,
        merge: true,
        ...(parsed.unset.length > 0 ? { unset: parsed.unset } : {}),
      });
      setDirtyConfig((prev) => {
        const copy = { ...prev };
        delete copy[plugin.name];
        return copy;
      });
    });
  };

  if (!plugins) {
    return <p className="sa-panel-empty">{error ?? "正在加载插件列表…"}</p>;
  }

  return (
    <div className="sa-members sa-plugins">
      {error && (
        <p className="sa-form-error" role="alert">
          {error}
        </p>
      )}
      {notice && (
        <p className="sa-plugin-notice" role="status">
          {notice}
        </p>
      )}

      {/* 安装区：先检查权限再确认 */}
      <section className="sa-links-section" aria-labelledby="sa-plugins-install-head">
        <div className="sa-plugin-head-row">
          <h3 id="sa-plugins-install-head" className="sa-section-title">
            安装插件
          </h3>
          <button
            type="button"
            className="sa-button sa-button-quiet"
            onClick={() => {
              setInstallOpen((open) => !open);
              setPreview(null);
              setError(null);
            }}
          >
            {installOpen ? "收起" : "安装新插件"}
          </button>
        </div>

        {installOpen && (
          <div className="sa-form sa-plugin-install-box">
            <label className="sa-field">
              <span>来源（本地目录或 git+https://…）</span>
              <input
                value={sourceInput}
                placeholder="例如 /path/to/plugin 或 git+https://github.com/org/repo#v1.0.0"
                spellCheck={false}
                disabled={installBusy}
                onChange={(event) => {
                  setSourceInput(event.target.value);
                  setPreview(null);
                }}
              />
            </label>
            <label className="sa-field">
              <span>SHA-256（可选；远程 Git 来源必填）</span>
              <input
                value={shaInput}
                placeholder="64 位十六进制 SHA-256 校验值"
                spellCheck={false}
                disabled={installBusy}
                onChange={(event) => {
                  setShaInput(event.target.value);
                  setPreview(null);
                }}
              />
            </label>
            <div className="sa-plugin-actions">
              <button
                type="button"
                className="sa-button"
                disabled={installBusy}
                onClick={() => void handlePrepareInstall()}
              >
                {installBusy && !preview ? "正在检查清单与权限…" : "检查权限"}
              </button>
            </div>

            {preview && (
              <div className="sa-plugin-preview" role="region" aria-label="权限确认">
                <div className="sa-plugin-preview-title">
                  <strong>
                    {preview.name}@{preview.version}
                  </strong>
                  <span className="sa-plugin-badge">{originLabel(preview.origin)}</span>
                  <span className="sa-plugin-badge">协议 {preview.protocol}</span>
                </div>
                {preview.description && <p className="sa-member-role">{preview.description}</p>}
                <p className="sa-plugin-meta-line">
                  能力：
                  {preview.capabilities.length > 0
                    ? preview.capabilities.map(capabilityLabel).join("、")
                    : "无"}
                </p>
                <p className="sa-plugin-meta-line sa-plugin-mono" title={preview.sha256}>
                  SHA-256：{preview.sha256.slice(0, 16)}…
                </p>

                <div className="sa-plugin-perm-box">
                  <div className="sa-plugin-perm-head">
                    <span>声明的权限</span>
                    <span className="sa-plugin-enforce">
                      {enforcementLabel(preview.permissions.enforcement)}
                    </span>
                  </div>
                  <ul className="sa-plugin-perm-list">
                    {permissionRows(preview.permissions).map((row) => (
                      <li key={row.label} data-elevated={row.elevated || undefined}>
                        <span>{row.label}</span>
                        <span>{row.value}</span>
                      </li>
                    ))}
                  </ul>
                </div>

                {preview.new_permissions.length > 0 && (
                  <div className="sa-plugin-warn" role="alert">
                    <strong>升级新增权限，请再次确认：</strong>
                    <ul>
                      {preview.new_permissions.map((item) => (
                        <li key={item}>{item}</li>
                      ))}
                    </ul>
                  </div>
                )}

                <div className="sa-plugin-actions">
                  <button
                    type="button"
                    className="sa-button"
                    disabled={installBusy}
                    onClick={() => void handleConfirmInstall(true)}
                  >
                    {installBusy ? "正在安装…" : "确认安装并启用"}
                  </button>
                  <button
                    type="button"
                    className="sa-button sa-button-quiet"
                    disabled={installBusy}
                    onClick={() => void handleConfirmInstall(false)}
                  >
                    仅安装
                  </button>
                  <button
                    type="button"
                    className="sa-button sa-button-quiet"
                    disabled={installBusy}
                    onClick={() => setPreview(null)}
                  >
                    取消
                  </button>
                </div>
              </div>
            )}
          </div>
        )}
      </section>

      {/* 插件列表 */}
      <section className="sa-links-section" aria-labelledby="sa-plugins-list-head">
        <div className="sa-plugin-head-row">
          <h3 id="sa-plugins-list-head" className="sa-section-title">
            已安装与内置插件（{plugins.length}）
          </h3>
          <button type="button" className="sa-link" onClick={() => void load()}>
            刷新
          </button>
        </div>

        {plugins.length === 0 ? (
          <p className="sa-panel-empty">
            还没有任何插件。点击上方「安装新插件」填入插件目录即可查看权限并安装。
          </p>
        ) : (
          <ul className="sa-list sa-plugin-list" aria-label="插件列表">
            {plugins.map((plugin) => {
              const isOpen = expanded === plugin.name;
              const isBusy = busyPlugin === plugin.name;
              const isRunning = plugin.state === "running";
              const pickedVer = versionPick[plugin.name] ?? plugin.version;
              const logs = logsByPlugin[plugin.name];
              const baseDraft = configDraftOf(plugin.config_schema, plugin.config);
              const pluginDirty = dirtyConfig[plugin.name] ?? {};
              const hasDirtyConfig = Object.keys(pluginDirty).length > 0;
              const toggleable = canTogglePluginEnabled(plugin);

              return (
                <li key={plugin.name} className="sa-member sa-plugin-card">
                  <div className="sa-plugin-card-top">
                    <button
                      type="button"
                      className="sa-plugin-summary-btn"
                      aria-expanded={isOpen}
                      onClick={() => toggleExpand(plugin)}
                    >
                      <span
                        className="sa-dot"
                        data-state={pluginDot(plugin.state)}
                        aria-hidden="true"
                      />
                      <span className="sa-plugin-name-wrap">
                        <span className="sa-row-label">{plugin.name}</span>
                        <span className="sa-plugin-ver">v{plugin.version}</span>
                        <span className="sa-plugin-badge">{originLabel(plugin.origin)}</span>
                        {plugin.circuit_tripped && (
                          <span className="sa-plugin-badge sa-plugin-badge-danger">已熔断</span>
                        )}
                      </span>
                      <span className="sa-row-meta">{PLUGIN_STATE_LABEL[plugin.state]}</span>
                    </button>
                  </div>

                  {plugin.description && <p className="sa-member-role">{plugin.description}</p>}

                  {plugin.capabilities.length > 0 && (
                    <div className="sa-plugin-caps">
                      {plugin.capabilities.map((cap) => (
                        <span key={cap} className="sa-plugin-cap-chip">
                          {capabilityLabel(cap)}
                        </span>
                      ))}
                    </div>
                  )}

                  {plugin.detail && plugin.state !== "running" && (
                    <p
                      className="sa-routine-last"
                      data-result={
                        plugin.state === "failed" || plugin.state === "incompatible"
                          ? "failed"
                          : undefined
                      }
                    >
                      {plugin.detail}
                    </p>
                  )}

                  {isOpen && (
                    <div className="sa-plugin-detail">
                      {/* 生命周期操作 */}
                      <div className="sa-plugin-actions">
                        {toggleable && !isRunning && (
                          <button
                            type="button"
                            className="sa-button"
                            disabled={isBusy}
                            onClick={() =>
                              void runAction(plugin.name, `已启用插件「${plugin.name}」`, () =>
                                api.enablePlugin(
                                  plugin.name,
                                  plugin.builtin ? {} : { version: plugin.version },
                                ),
                              )
                            }
                          >
                            启用
                          </button>
                        )}
                        {toggleable && (isRunning || plugin.state === "degraded") && (
                          <button
                            type="button"
                            className="sa-button sa-button-quiet"
                            disabled={isBusy}
                            onClick={() =>
                              void runAction(plugin.name, `已停用插件「${plugin.name}」`, () =>
                                api.disablePlugin(plugin.name),
                              )
                            }
                          >
                            停用
                          </button>
                        )}
                        {!toggleable && (
                          <span className="sa-plugin-meta-line">
                            由 config.toml 托管，可在「技能和 MCP」页热重载
                          </span>
                        )}
                        {!plugin.builtin && (
                          <button
                            type="button"
                            className={
                              plugin.circuit_tripped ? "sa-button" : "sa-button sa-button-quiet"
                            }
                            disabled={isBusy}
                            onClick={() =>
                              void runAction(plugin.name, `已重启插件「${plugin.name}」`, () =>
                                api.restartPlugin(plugin.name),
                              )
                            }
                          >
                            {plugin.circuit_tripped ? "重置熔断并重启" : "重启"}
                          </button>
                        )}
                        {!plugin.builtin && (
                          <button
                            type="button"
                            className="sa-button sa-button-quiet sa-plugin-danger-btn"
                            disabled={isBusy}
                            onClick={() =>
                              setRemoveTarget((cur) => (cur === plugin.name ? null : plugin.name))
                            }
                          >
                            卸载
                          </button>
                        )}
                      </div>

                      {removeTarget === plugin.name && (
                        <div className="sa-plugin-warn" role="region" aria-label="卸载确认">
                          <p>确定要卸载插件「{plugin.name}」吗？它的工具、钩子和卡片将立即撤销。</p>
                          <label className="sa-plugin-check">
                            <input
                              type="checkbox"
                              checked={keepData}
                              onChange={(event) => setKeepData(event.target.checked)}
                            />
                            <span>保留插件数据目录（data/）</span>
                          </label>
                          <div className="sa-plugin-actions">
                            <button
                              type="button"
                              className="sa-button sa-plugin-danger-solid"
                              disabled={isBusy}
                              onClick={() =>
                                void runAction(
                                  plugin.name,
                                  `已卸载插件「${plugin.name}」`,
                                  async () => {
                                    await api.deletePlugin(plugin.name, keepData);
                                    setExpanded(null);
                                    setRemoveTarget(null);
                                  },
                                )
                              }
                            >
                              确认卸载
                            </button>
                            <button
                              type="button"
                              className="sa-button sa-button-quiet"
                              onClick={() => setRemoveTarget(null)}
                            >
                              取消
                            </button>
                          </div>
                        </div>
                      )}

                      {/* 版本切换 */}
                      {!plugin.builtin && plugin.installed_versions.length > 0 && (
                        <div className="sa-plugin-subblock">
                          <div className="sa-plugin-subhead">版本切换</div>
                          <div className="sa-plugin-version-row">
                            <select
                              aria-label={`${plugin.name} 版本选择`}
                              value={pickedVer}
                              disabled={isBusy}
                              onChange={(event) =>
                                setVersionPick((prev) => ({
                                  ...prev,
                                  [plugin.name]: event.target.value,
                                }))
                              }
                            >
                              {plugin.installed_versions.map((ver) => (
                                <option key={ver} value={ver}>
                                  v{ver}
                                  {ver === plugin.version ? "（当前）" : ""}
                                </option>
                              ))}
                            </select>
                            <button
                              type="button"
                              className="sa-button sa-button-quiet"
                              disabled={isBusy || pickedVer === plugin.version}
                              onClick={() =>
                                void runAction(
                                  plugin.name,
                                  `已将插件「${plugin.name}」切换至 v${pickedVer}`,
                                  () =>
                                    api.switchPluginVersion(plugin.name, { version: pickedVer }),
                                )
                              }
                            >
                              切换版本
                            </button>
                          </div>
                        </div>
                      )}

                      {/* 权限声明 */}
                      <div className="sa-plugin-subblock">
                        <div className="sa-plugin-perm-head">
                          <span className="sa-plugin-subhead">权限声明</span>
                          <span className="sa-plugin-enforce">
                            {enforcementLabel(plugin.permissions.enforcement)}
                          </span>
                        </div>
                        <ul className="sa-plugin-perm-list">
                          {permissionRows(plugin.permissions).map((row) => (
                            <li key={row.label} data-elevated={row.elevated || undefined}>
                              <span>{row.label}</span>
                              <span>{row.value}</span>
                            </li>
                          ))}
                        </ul>
                      </div>

                      {/* 配置编辑 */}
                      {!plugin.builtin && plugin.config_schema.length > 0 && (
                        <div className="sa-plugin-subblock">
                          <div className="sa-plugin-subhead">插件配置</div>
                          <div className="sa-form">
                            {plugin.config_schema.map((field) => {
                              const currentVal = Object.prototype.hasOwnProperty.call(
                                pluginDirty,
                                field.key,
                              )
                                ? pluginDirty[field.key]!
                                : (baseDraft[field.key] ?? "");
                              const onFieldChange = (nextVal: string) =>
                                setDirtyConfig((prev) => ({
                                  ...prev,
                                  [plugin.name]: {
                                    ...(prev[plugin.name] ?? {}),
                                    [field.key]: nextVal,
                                  },
                                }));
                              return (
                                <label key={field.key} className="sa-field">
                                  <span>
                                    {field.label}
                                    {field.required ? " *" : ""}
                                  </span>
                                  {field.field_type === "boolean" ? (
                                    <select
                                      value={currentVal || "false"}
                                      disabled={isBusy}
                                      onChange={(event) => onFieldChange(event.target.value)}
                                    >
                                      <option value="true">开启（true）</option>
                                      <option value="false">关闭（false）</option>
                                    </select>
                                  ) : (
                                    <input
                                      value={currentVal}
                                      placeholder={field.description || field.field_type}
                                      disabled={isBusy}
                                      onChange={(event) => onFieldChange(event.target.value)}
                                    />
                                  )}
                                </label>
                              );
                            })}
                            <div className="sa-plugin-actions">
                              <button
                                type="button"
                                className="sa-button sa-button-quiet"
                                disabled={isBusy || !hasDirtyConfig}
                                onClick={() => void handleSaveConfig(plugin)}
                              >
                                保存配置
                              </button>
                            </div>
                          </div>
                        </div>
                      )}

                      {/* 运行日志 */}
                      <div className="sa-plugin-subblock">
                        <div className="sa-plugin-perm-head">
                          <span className="sa-plugin-subhead">运行日志</span>
                          <button
                            type="button"
                            className="sa-link"
                            disabled={logsLoading === plugin.name}
                            onClick={() => void loadLogs(plugin.name)}
                          >
                            {logsLoading === plugin.name ? "读取中…" : "刷新日志"}
                          </button>
                        </div>
                        {logs && logs.length > 0 ? (
                          <pre className="sa-plugin-logs">{logs.join("\n")}</pre>
                        ) : (
                          <p className="sa-plugin-meta-line">暂无 stderr 或宿主诊断日志。</p>
                        )}
                      </div>
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
        )}
      </section>
    </div>
  );
}
