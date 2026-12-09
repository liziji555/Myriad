import { useState } from "react";
import { planEstimateLine, planSummary } from "../api/tasks";
import type { PlanStep, StepEffect, StepStatus, TaskPlan } from "../api/types";

const STATUS_LABEL: Record<StepStatus, string> = {
  done: "已完成",
  running: "进行中",
  pending: "待处理",
  failed: "失败",
  cancelled: "已取消",
};

const EFFECT_LABEL: Record<StepEffect, string> = {
  pure: "纯计算",
  read: "只读",
  write: "改文件",
  external: "外部操作",
};

interface Props {
  plan: TaskPlan | undefined;
  /** 紧凑模式用于右侧任务详情面板；完整模式用于中间画布进度单。 */
  compact?: boolean;
  /** 仅持有最新版快照且存在更早修订时，展开修改记录按需拉取完整历史。 */
  onLoadHistory?(): Promise<unknown>;
}

/**
 * 任务落盘计划进度单（框架.md 第 4、12 节 & 01 第 2 节）：
 * 默认只给「已完成、进行中、待处理」的清晰进度；作用范围、依赖、验收命令与修改历史折进技术细节，点开再看。
 */
export function TaskPlanSheet({ plan, compact = false, onLoadHistory }: Props) {
  const [loadingHistory, setLoadingHistory] = useState(false);
  const current = plan?.current;
  if (!current || current.steps.length === 0) return null;

  const stats = planSummary(current);
  const estimate = planEstimateLine(current);
  const ratio = stats.total > 0 ? Math.round((stats.done / stats.total) * 100) : 0;
  const totalRevisions = Math.max(current.revision, plan?.revisions.length ?? 0);
  const hasHistory = totalRevisions > 1;
  const historyIncomplete = (plan?.revisions.length ?? 0) < current.revision;

  return (
    <section
      className="sa-plan-sheet"
      data-compact={compact}
      aria-label={`任务计划进度单（第 ${current.revision} 版）`}
    >
      <header className="sa-plan-head">
        <div className="sa-plan-title-row">
          <strong className="sa-plan-title">进度单</strong>
          <span className="sa-tag">第 {current.revision} 版</span>
        </div>
        <div className="sa-plan-counts">
          <span data-status="done">已完成 {stats.done}</span>
          <span data-status="running">进行中 {stats.running}</span>
          <span data-status="pending">待处理 {stats.pending}</span>
          {stats.failed > 0 && <span data-status="failed">失败 {stats.failed}</span>}
          {stats.cancelled > 0 && <span data-status="cancelled">已取消 {stats.cancelled}</span>}
        </div>
      </header>

      {estimate && (
        <div className="sa-plan-estimate">
          <span>{estimate.summary}</span>
          {estimate.weak.length > 0 && (
            <span className="sa-plan-estimate-weak">
              {estimate.weak.join("、")} 这类活以前成功率不到 40%，可以换更强的模型或拆小
            </span>
          )}
        </div>
      )}

      <div className="sa-plan-bar" aria-hidden="true">
        <span className="sa-plan-bar-fill" style={{ width: `${ratio}%` }} />
      </div>

      <ol className="sa-plan-steps">
        {current.steps.map((step) => (
          <PlanStepRow key={step.id} step={step} />
        ))}
      </ol>

      {hasHistory && (
        <details
          className="sa-plan-history"
          onToggle={(event) => {
            if (event.currentTarget.open && historyIncomplete && onLoadHistory && !loadingHistory) {
              setLoadingHistory(true);
              void onLoadHistory().finally(() => setLoadingHistory(false));
            }
          }}
        >
          <summary>计划修改记录（共 {totalRevisions} 版）</summary>
          {loadingHistory && historyIncomplete && (
            <p className="sa-plan-step-outcome">正在加载完整修改记录…</p>
          )}
          <ol className="sa-plan-rev-list">
            {[...(plan?.revisions ?? [])].reverse().map((rev) => (
              <li key={rev.revision}>
                <div className="sa-plan-rev-head">
                  <span className="sa-tag">v{rev.revision}</span>
                  <span>{rev.reason || "（无说明）"}</span>
                </div>
                {rev.diff.length > 0 && (
                  <ul className="sa-plan-diff-list">
                    {rev.diff.map((d, idx) => (
                      <li key={`${rev.revision}-${d.step_id}-${idx}`}>
                        <code>{d.step_id}</code> · {d.summary}
                      </li>
                    ))}
                  </ul>
                )}
              </li>
            ))}
          </ol>
        </details>
      )}
    </section>
  );
}

function PlanStepRow({ step }: { step: PlanStep }) {
  const hasTech =
    Boolean(step.role) ||
    step.needs.length > 0 ||
    step.touches.length > 0 ||
    Boolean(step.check) ||
    Boolean(step.fallback) ||
    Boolean(step.budget?.cny != null || step.budget?.minutes != null);

  return (
    <li className="sa-plan-step" data-status={step.status}>
      <div className="sa-plan-step-main">
        <span className="sa-plan-status-badge" data-status={step.status}>
          {STATUS_LABEL[step.status]}
        </span>
        <span className="sa-plan-step-goal">{step.goal}</span>
      </div>
      {step.outcome !== "" && <p className="sa-plan-step-outcome">{step.outcome}</p>}
      {hasTech && (
        <details className="sa-plan-tech">
          <summary>技术细节（{step.id} · {EFFECT_LABEL[step.effect]}）</summary>
          <dl className="sa-plan-tech-grid">
            <dt>编号</dt>
            <dd><code>{step.id}</code></dd>
            <dt>作用范围</dt>
            <dd>{EFFECT_LABEL[step.effect]}</dd>
            {step.role !== "" && (
              <>
                <dt>角色</dt>
                <dd>{step.role}</dd>
              </>
            )}
            {step.needs.length > 0 && (
              <>
                <dt>依赖</dt>
                <dd>{step.needs.join("、")}</dd>
              </>
            )}
            {step.touches.length > 0 && (
              <>
                <dt>预计范围</dt>
                <dd>{step.touches.join("、")}</dd>
              </>
            )}
            {step.check !== "" && (
              <>
                <dt>验收条件</dt>
                <dd><code>{step.check}</code></dd>
              </>
            )}
            {(step.budget?.cny != null || step.budget?.minutes != null) && (
              <>
                <dt>预算</dt>
                <dd>
                  {[
                    step.budget?.cny != null ? `¥${step.budget.cny}` : null,
                    step.budget?.minutes != null ? `${step.budget.minutes} 分钟` : null,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </dd>
              </>
            )}
            {step.fallback !== "" && (
              <>
                <dt>备用方案</dt>
                <dd>{step.fallback}</dd>
              </>
            )}
          </dl>
        </details>
      )}
    </li>
  );
}
