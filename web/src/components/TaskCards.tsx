import { useState } from "react";
import { api } from "../api/client";
import { STATE_LABEL, isFinished } from "../api/tasks";
import type { TaskActions } from "../api/useWorkspace";
import type {
  Artifact,
  Bot,
  BotId,
  DeskDiff,
  ResultCard,
  Task,
  TaskId,
  TaskState,
} from "../api/types";
import { DiffView } from "./FilesPanel";
import { Markdown } from "./Markdown";

export function StateBadge({ state }: { state: TaskState }) {
  return (
    <span className="sa-badge" data-state={state}>
      {STATE_LABEL[state]}
    </span>
  );
}

const ARTIFACT_LABEL: Record<Artifact["kind"], string> = {
  pr: "PR",
  branch: "分支",
  file: "文件",
  report: "报告",
};

export function Artifacts({ artifacts }: { artifacts: readonly Artifact[] }) {
  if (artifacts.length === 0) return null;
  return (
    <ul className="sa-artifacts" aria-label="交付物">
      {artifacts.map((artifact) => (
        <li key={artifact.id}>
          <span className="sa-tag">{ARTIFACT_LABEL[artifact.kind]}</span>
          {artifact.kind === "pr" && /^https?:\/\//.test(artifact.reference) ? (
            <a
              className="sa-artifact-ref"
              href={artifact.reference}
              target="_blank"
              rel="noreferrer noopener"
              title={artifact.reference}
            >
              {artifact.reference}
            </a>
          ) : (
            <span className="sa-artifact-ref" title={artifact.reference}>
              {artifact.reference}
            </span>
          )}
          <span className="sa-row-meta">{artifact.summary}</span>
        </li>
      ))}
    </ul>
  );
}

const NOTE_HINT: Partial<Record<TaskState, string>> = {
  review: "哪里不行？打回重做时要写",
  waiting: "写下你的回答",
  blocked: "补充说明（可以不写）",
  working: "补充一句，它下一步就能看到",
};

interface ActionProps {
  task: Task;
  actions: TaskActions;
  /** 房间里启用着的 Bot，可以当负责人。 */
  members: readonly Bot[];
}

export interface DraftResumePlan {
  /** 草稿上是否挂着主控提问（需要人同时选负责人并作答）。 */
  hasQuestion: boolean;
  /** 草稿输入提示：带提问时要求填写回答，普通草稿不强制输入。 */
  noteHint: string | undefined;
  /** 按钮文案与是否可提交。 */
  label: string;
  canSubmit: boolean;
  /** 提交给 `actions.resume` 的参数。 */
  submit(actions: Pick<TaskActions, "resume">): Promise<void>;
}

/** 计算草稿任务的操作栏状态：带主控提问的草稿同时提交负责人与回答；普通草稿不要求填回答。 */
export function draftResumePlan(task: Task, note: string, owner: BotId | ""): DraftResumePlan {
  const hasQuestion = task.state === "draft" && task.note.trim() !== "";
  const written = note.trim() !== "";
  return {
    hasQuestion,
    noteHint: hasQuestion ? "写下你的回答" : NOTE_HINT[task.state],
    label: hasQuestion ? "回答并开工" : "开工",
    canSubmit: owner !== "" && (!hasQuestion || written),
    submit: (actions) => actions.resume(task.id, hasQuestion ? note : "", owner || undefined),
  };
}

/** 一个任务现在能做的操作：验收、打回、回答、继续、停止、取消。结束了的任务没有操作。 */
export function TaskActionBar({ task, actions, members }: ActionProps) {
  const [note, setNote] = useState("");
  const [owner, setOwner] = useState<BotId | "">(task.owner_bot_id ?? "");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  if (isFinished(task.state)) return null;

  const run = async (name: string, action: () => Promise<void>) => {
    setBusy(name);
    setError(null);
    try {
      await action();
      setNote("");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
    setBusy(null);
  };
  const { state } = task;
  const written = note.trim() !== "";
  const draftPlan = draftResumePlan(task, note, owner);
  const noteHint = draftPlan.noteHint;
  // 草稿要先定负责人；卡住的任务可以顺便换一个。
  const pickOwner = state === "draft" || state === "blocked";
  const changedOwner = owner !== "" && owner !== task.owner_bot_id ? owner : undefined;
  const button = (name: string, label: string, action: () => Promise<void>, enabled = true, quiet = true) => (
    <button
      type="button"
      className={quiet ? "sa-button sa-button-quiet" : "sa-button"}
      disabled={busy !== null || !enabled}
      onClick={() => void run(name, action)}
    >
      {busy === name ? "正在提交…" : label}
    </button>
  );

  return (
    <div className="sa-task-actions" role="group" aria-label={`任务「${task.title}」的操作`}>
      {pickOwner && (
        <label className="sa-field">
          <span>负责的 Bot</span>
          <select value={owner} onChange={(event) => setOwner(event.target.value)}>
            <option value="">还没有负责人</option>
            {members.map((bot) => (
              <option key={bot.id} value={bot.id}>
                {bot.name}
              </option>
            ))}
          </select>
        </label>
      )}
      {noteHint && (
        <textarea
          rows={2}
          value={note}
          placeholder={noteHint}
          aria-label={noteHint}
          onChange={(event) => setNote(event.target.value)}
        />
      )}
      {error && (
        <p className="sa-form-error" role="alert">
          {error}
        </p>
      )}
      <div className="sa-form-actions">
        {state === "review" &&
          button(
            "accept",
            // 开了 PR 的任务，验收不往本地合：改动由人在 GitHub 上合并。
            task.artifacts.some((artifact) => artifact.kind === "pr") ? "验收通过（改动留在 PR 里）" : "验收通过",
            () => actions.accept(task.id),
            true,
            false,
          )}
        {state === "review" && button("reject", "打回重做", () => actions.reject(task.id, note), written)}
        {state === "waiting" &&
          button("resume", "回答并继续", () => actions.resume(task.id, note), written, false)}
        {state === "blocked" &&
          button("resume", "继续", () => actions.resume(task.id, note, changedOwner), owner !== "", false)}
        {state === "draft" &&
          button("resume", draftPlan.label, () => draftPlan.submit(actions), draftPlan.canSubmit, false)}
        {state === "working" && button("resume", "带话给它", () => actions.resume(task.id, note), written)}
        {state === "working" && button("stop", "停止", () => actions.stop(task.id))}
        <button
          type="button"
          className="sa-link sa-link-danger"
          disabled={busy !== null}
          onClick={() => {
            // 上面写了话的，当作取消的原因带上，而不是悄悄丢掉。
            const why = written ? `\n原因：${note.trim()}` : "";
            if (window.confirm(`取消任务「${task.title}」？它的改动不会保留。${why}`)) {
              void run("cancel", () => actions.cancel(task.id, note.trim()));
            }
          }}
        >
          取消任务
        </button>
      </div>
    </div>
  );
}

/** 交付卡的标题：最新的那张跟着任务现在的状态说话。 */
export function deliveryHeading(task: Task | undefined, latest: boolean): string {
  if (!task || !latest) return "之前交的结果";
  switch (task.state) {
    case "review":
      return "做完了，等你验收";
    case "waiting":
      return "有个问题要问你";
    case "blocked":
      return "卡住了";
    case "dropped":
      return "这件事不需要做";
    case "done":
      return "已经验收";
    case "cancelled":
      return "任务已取消";
    default:
      // 打回或者继续之后又开工了。
      return "之前交的结果";
  }
}

const CHECK_STATUS_LABEL: Record<string, string> = {
  passed: "通过",
  failed: "失败",
  skipped: "跳过",
  pending: "待跑",
};

export function formatResultCost(cost: number, currency: string): string {
  const unit = currency.trim() || "CNY";
  const fixed = cost > 0 && cost < 0.01 ? cost.toFixed(4) : cost.toFixed(2);
  if (unit.toUpperCase() === "CNY" || unit === "元") return `¥${fixed}`;
  if (unit.toUpperCase() === "USD") return `$${fixed}`;
  return `${fixed} ${unit}`;
}

export function formatResultDuration(durationMs: number): string {
  const secs = Math.max(0, Math.round(durationMs / 1000));
  if (secs < 60) return `${secs} 秒`;
  const mins = Math.floor(secs / 60);
  const rem = secs % 60;
  return rem === 0 ? `${mins} 分钟` : `${mins} 分 ${rem} 秒`;
}

function safePrUrl(raw: string | undefined): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  return /^https?:\/\//i.test(trimmed) ? trimmed : null;
}

export interface ResultCardProps {
  card: ResultCard;
  task: Task | undefined;
  taskId: TaskId | undefined;
  /** 交付消息全文；若比一句话结论更长，可折叠展开查看细节。 */
  detailContent?: string;
  latest: boolean;
  actions: TaskActions;
  onShowTask(taskId: TaskId): void;
  onPrefill?(text: string): void;
}

/** 解析指定文件的展示 Diff：优先返回已拉取的完整 Diff，否则回退到结果卡固化快照；使用 Map 防止 `constructor` 等原型链名冲突。 */
export function resolveResultFileDiff(
  card: ResultCard,
  diffCache: ReadonlyMap<string, DeskDiff>,
  path: string | null,
): DeskDiff | undefined {
  if (!path) return undefined;
  return diffCache.get(path) ?? card.files.find((f) => f.path === path)?.diff;
}

/** 结构化结果卡（01 主控与执行 第 6 节）：固定展示结论、文件 Diff、检查结果、开销与预估对比及五个固定操作按钮。 */
export function ResultCardView({
  card,
  task,
  taskId,
  detailContent,
  latest,
  actions,
  onShowTask,
  onPrefill,
}: ResultCardProps) {
  const [openPath, setOpenPath] = useState<string | null>(null);
  const [diffCache, setDiffCache] = useState<Map<string, DeskDiff>>(() => new Map());
  const [diffLoading, setDiffLoading] = useState(false);
  const [diffError, setDiffError] = useState<string | null>(null);
  const [noteMode, setNoteMode] = useState<"continue" | "reject" | null>(null);
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const resolvedTaskId = task?.id ?? taskId;
  const isReview = latest && task?.state === "review";
  const prHref = safePrUrl(card.pr_url);
  const extraDetail =
    detailContent &&
    detailContent.trim() !== "" &&
    detailContent.trim() !== card.conclusion.trim()
      ? detailContent
      : null;

  const openFileDiff = async (path: string) => {
    if (openPath === path) {
      setOpenPath(null);
      setDiffError(null);
      return;
    }
    setOpenPath(path);
    setDiffError(null);
    const matched = card.files.find((f) => f.path === path);
    const snapshot = matched?.diff;
    if (diffCache.has(path)) return;
    // 未截断的固化快照直接展示（不受后续重做或验收清理影响）。
    if (snapshot && !snapshot.truncated) return;
    // 最新待验收卡上的快照被 32 KiB 截断时，尝试从实时接口拉取最高 256 KiB 的完整 Diff；失败时优雅回退到快照。
    if (!latest) {
      if (!snapshot) setDiffError("该历史交付未缓存此文件 Diff 快照");
      return;
    }
    if (snapshot && task?.state !== "review") return;
    if (!resolvedTaskId) return;
    setDiffLoading(true);
    try {
      const diff = await api.taskDiff(resolvedTaskId, path);
      setDiffCache((prev) => {
        const next = new Map(prev);
        next.set(path, diff);
        return next;
      });
    } catch (cause) {
      if (!snapshot) {
        setDiffError(cause instanceof Error ? cause.message : String(cause));
      }
    } finally {
      setDiffLoading(false);
    }
  };

  const runAction = async (name: string, fn: () => Promise<void>) => {
    setBusy(name);
    setActionError(null);
    try {
      await fn();
      setNote("");
      setNoteMode(null);
    } catch (cause) {
      setActionError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(null);
    }
  };

  const handleContinue = () => {
    if (isReview) {
      setNoteMode((prev) => (prev === "continue" ? null : "continue"));
      setActionError(null);
      return;
    }
    if (onPrefill) {
      const label = task ? `「${task.title}」` : resolvedTaskId ?? "该任务";
      onPrefill(`请继续修改任务${label}：`);
    } else if (resolvedTaskId) {
      onShowTask(resolvedTaskId);
    }
  };

  const handleBranchOrPr = () => {
    if (prHref) {
      window.open(prHref, "_blank", "noopener,noreferrer");
      return;
    }
    if (onPrefill) {
      const title = task ? `「${task.title}」` : "";
      const idPart = resolvedTaskId ? `（任务 ${resolvedTaskId}${card.branch ? `，分支 ${card.branch}` : ""}）` : "";
      onPrefill(`请为任务${title}${idPart}推送分支并开 PR。`);
    } else if (resolvedTaskId) {
      onShowTask(resolvedTaskId);
    }
  };

  const handleReject = () => {
    if (!isReview) return;
    setNoteMode((prev) => (prev === "reject" ? null : "reject"));
    setActionError(null);
  };

  const activeDiff = resolveResultFileDiff(card, diffCache, openPath);

  return (
    <div className="sa-result-card" aria-label="任务结果卡">
      <p className="sa-result-conclusion">{card.conclusion}</p>

      {extraDetail && (
        <details className="sa-result-detail">
          <summary>查看完整说明</summary>
          <Markdown content={extraDetail} />
        </details>
      )}

      <dl className="sa-result-metrics" aria-label="开销与执行统计">
        <div>
          <dt>花费</dt>
          <dd>{formatResultCost(card.cost, card.currency)}</dd>
        </div>
        <div>
          <dt>耗时</dt>
          <dd>{formatResultDuration(card.duration_ms)}</dd>
        </div>
        <div>
          <dt>节点</dt>
          <dd>{card.node_count} 个</dd>
        </div>
        <div>
          <dt>重试</dt>
          <dd>{card.retry_count} 次</dd>
        </div>
      </dl>

      <p className="sa-result-estimate">
        <span className="sa-result-label">预估对比</span>
        <span>{card.estimate_comparison.summary}</span>
      </p>

      {(card.branch || prHref) && (
        <div className="sa-result-refs">
          {card.branch && (
            <span className="sa-result-ref">
              <span className="sa-tag">分支</span>
              <code>{card.branch}</code>
            </span>
          )}
          {prHref && (
            <span className="sa-result-ref">
              <span className="sa-tag">PR</span>
              <a href={prHref} target="_blank" rel="noreferrer noopener">
                {prHref}
              </a>
            </span>
          )}
        </div>
      )}

      <section className="sa-result-section" aria-label="生成和修改的文件">
        <div className="sa-result-section-head">
          <span className="sa-result-label">改动文件</span>
          <span className="sa-row-meta">{card.files.length} 个</span>
        </div>
        {card.files.length === 0 ? (
          <p className="sa-result-empty">本次交付未记录文件变动</p>
        ) : (
          <ul className="sa-result-files">
            {card.files.map((file) => {
              const selected = openPath === file.path;
              return (
                <li key={file.path}>
                  <button
                    type="button"
                    className="sa-result-file-btn"
                    data-active={selected}
                    aria-expanded={selected}
                    onClick={() => void openFileDiff(file.path)}
                  >
                    <span className="sa-tag">{file.change}</span>
                    <span className="sa-result-file-path" title={file.path}>
                      {file.path}
                    </span>
                    <span className="sa-row-meta">{selected ? "收起 Diff" : "看 Diff"}</span>
                  </button>
                </li>
              );
            })}
          </ul>
        )}
        {openPath && (
          <div className="sa-result-diff" aria-label={`文件修改 ${openPath}`}>
            <div className="sa-result-diff-head">
              <code>{openPath}</code>
              <button
                type="button"
                className="sa-link"
                onClick={() => {
                  setOpenPath(null);
                  setDiffError(null);
                }}
              >
                收起
              </button>
            </div>
            {diffLoading && !activeDiff ? (
              <p className="sa-panel-empty">正在读取 Diff…</p>
            ) : diffError ? (
              <p className="sa-form-error" role="alert">
                {diffError}
              </p>
            ) : activeDiff ? (
              <DiffView diff={activeDiff} />
            ) : null}
          </div>
        )}
      </section>

      <section className="sa-result-section" aria-label="跑过的检查和结果">
        <div className="sa-result-section-head">
          <span className="sa-result-label">检查结果</span>
          <span className="sa-row-meta">{card.checks.length} 项</span>
        </div>
        {card.checks.length === 0 ? (
          <p className="sa-result-empty">未记录检查命令</p>
        ) : (
          <ul className="sa-result-checks">
            {card.checks.map((check, idx) => (
              <li key={`${check.command}-${idx}`} className="sa-result-check" data-status={check.status}>
                <span className="sa-result-check-badge" data-status={check.status}>
                  {CHECK_STATUS_LABEL[check.status] ?? check.status}
                </span>
                <code className="sa-result-check-cmd" title={check.command}>
                  {check.command}
                </code>
                <span className="sa-result-check-counts">
                  {check.passed != null && check.failed != null
                    ? `通过 ${check.passed} / 失败 ${check.failed}`
                    : "未记录用例数"}
                </span>
                {check.detail && <span className="sa-result-check-detail">{check.detail}</span>}
              </li>
            ))}
          </ul>
        )}
      </section>

      {actionError && (
        <p className="sa-form-error" role="alert">
          {actionError}
        </p>
      )}

      {noteMode && isReview && task && (
        <div className="sa-result-note-box">
          <textarea
            rows={2}
            value={note}
            placeholder={
              noteMode === "continue"
                ? "写下需要继续修改的具体要求"
                : "哪里不行？写明退回原因"
            }
            aria-label={noteMode === "continue" ? "继续修改说明" : "退回原因"}
            onChange={(event) => setNote(event.target.value)}
          />
          <div className="sa-form-actions">
            <button
              type="button"
              className="sa-button"
              disabled={busy !== null || note.trim() === ""}
              onClick={() =>
                void runAction(noteMode, () => actions.reject(task.id, note.trim()))
              }
            >
              {busy === noteMode
                ? "正在提交…"
                : noteMode === "continue"
                  ? "提交继续修改"
                  : "确认退回重做"}
            </button>
            <button
              type="button"
              className="sa-button sa-button-quiet"
              disabled={busy !== null}
              onClick={() => setNoteMode(null)}
            >
              取消
            </button>
          </div>
        </div>
      )}

      <div className="sa-result-actions" role="group" aria-label="结果卡操作">
        {isReview && task && (
          <button
            type="button"
            className="sa-button"
            disabled={busy !== null}
            onClick={() => void runAction("accept", () => actions.accept(task.id))}
          >
            {busy === "accept"
              ? "正在验收…"
              : prHref || task.artifacts.some((a) => a.kind === "pr")
                ? "验收通过（PR 合并）"
                : "验收通过"}
          </button>
        )}
        <button
          type="button"
          className="sa-button sa-button-quiet"
          disabled={!resolvedTaskId}
          onClick={() => resolvedTaskId && onShowTask(resolvedTaskId)}
        >
          打开结果
        </button>
        <button
          type="button"
          className="sa-button sa-button-quiet"
          disabled={card.files.length === 0}
          title={card.files.length === 0 ? "本次没有改动文件" : "查看文件修改 Diff"}
          onClick={() => {
            if (openPath) {
              setOpenPath(null);
            } else if (card.files[0]) {
              void openFileDiff(card.files[0].path);
            }
          }}
        >
          看修改
        </button>
        <button
          type="button"
          className="sa-button sa-button-quiet"
          disabled={busy !== null || (!isReview && !onPrefill && !resolvedTaskId)}
          onClick={handleContinue}
        >
          继续改
        </button>
        <button
          type="button"
          className="sa-button sa-button-quiet"
          disabled={!prHref && !onPrefill && !resolvedTaskId}
          title={prHref ? `打开 ${prHref}` : "在输入框填入开分支 / PR 指令"}
          onClick={handleBranchOrPr}
        >
          开分支/PR
        </button>
        <button
          type="button"
          className="sa-button sa-button-quiet"
          disabled={busy !== null || !isReview}
          title={isReview ? "写明意见打回重做" : "仅待验收状态支持退回"}
          onClick={handleReject}
        >
          退回
        </button>
      </div>
    </div>
  );
}
