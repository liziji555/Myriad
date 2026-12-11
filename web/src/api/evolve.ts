import type { ApiError, Experience, ExperienceId } from "./types";

export interface EvolveCandidate {
  id: string;
  version_id: string;
  parent_version: string;
  method: string;
  item: string;
  entry: string;
  state: string;
  note: string;
  reason: string;
  created_by: string;
  created_at: number;
  updated_at: number;
  rollback_version: string;
  trial_target: number;
  trial_completed: number;
  trial_failures: number;
  trial_consecutive_failures: number;
}

export interface DiffEntry {
  key: string;
  label: string;
  before: unknown;
  after: unknown;
}

export interface DiffItem {
  item: string;
  entries: DiffEntry[];
}

export interface VersionDiff {
  from: string;
  to: string;
  items: DiffItem[];
}

export interface CandidateDetail {
  candidate: EvolveCandidate;
  diff: VersionDiff;
}

export interface RedTeamFinding {
  code: string;
  message: string;
}

export interface RedTeamReport {
  passed: boolean;
  findings: RedTeamFinding[];
}

export interface TidyReport {
  merged: number;
  disabled: number;
  archived: number;
  untouched_user_rules: number;
  details: string[];
}

export type EvolutionMode = "off" | "distill_only" | "semi_auto";

export const EVOLVE_CHANGED = "myriad:evolve-changed";

export interface EvolutionSettings {
  mode: EvolutionMode;
  daily_budget_usd: number;
  updated_at?: number;
}

export interface GeneExperience {
  kind: string;
  body: string;
  code?: string;
}

export interface GenePack {
  schema_version: number;
  exported_at: number;
  experiences: GeneExperience[];
  sha256: string;
}

export interface GeneImportReport {
  imported: number;
  skipped: number;
}

export class EvolveApiError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

async function req<T>(path: string, init?: RequestInit): Promise<T> {
  let response: Response;
  try {
    response = await fetch(path, init);
  } catch {
    throw new EvolveApiError(0, "network", "连不上本机服务，请确认 sa serve 正在运行");
  }
  if (!response.ok) {
    const body: Partial<ApiError> = await response.json().catch(() => ({}));
    throw new EvolveApiError(
      response.status,
      body.code ?? "http_error",
      body.message ?? `请求失败（${response.status}）`,
    );
  }
  return response.json() as Promise<T>;
}

function post<T>(path: string, body: unknown = {}, method = "POST"): Promise<T> {
  return req<T>(path, {
    method,
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
}

export const evolveApi = {
  listCandidates: () => req<EvolveCandidate[]>("/api/evolve/candidates"),
  getCandidate: (id: string) => req<CandidateDetail>(`/api/evolve/candidates/${encodeURIComponent(id)}`),
  redteamCandidate: (id: string) => post<RedTeamReport>(`/api/evolve/candidates/${encodeURIComponent(id)}/redteam`),
  startTrial: (id: string, target = 5) =>
    post<EvolveCandidate>(`/api/evolve/candidates/${encodeURIComponent(id)}/trial`, { target }),
  rejectCandidate: (id: string, reason: string) =>
    post<EvolveCandidate>(`/api/evolve/candidates/${encodeURIComponent(id)}/reject`, { reason }),
  rollbackTrial: (reason = "手动退回") => post<EvolveCandidate>("/api/evolve/rollback", { reason }),
  sleepTidy: () => post<TidyReport>("/api/evolve/tidy"),
  getSettings: () => req<EvolutionSettings>("/api/evolve/settings"),
  saveSettings: (settings: EvolutionSettings) => post<EvolutionSettings>("/api/evolve/settings", settings, "PUT"),
  exportGenePack: () => req<GenePack>("/api/evolve/export"),
  importGenePack: (pack: GenePack) => post<GeneImportReport>("/api/evolve/import", pack),
  listExperiences: () => req<Experience[]>("/api/experiences?limit=60"),
  setExperienceState: (id: ExperienceId, state: "active" | "retired") =>
    post<Experience>(`/api/experiences/${encodeURIComponent(id)}/state`, { state }),
};

export function isFeatureDisabled(err: unknown): boolean {
  return err instanceof EvolveApiError && err.status === 404;
}

export function formatDiffValue(value: unknown): string {
  if (value === null || value === undefined) return "（无）";
  if (typeof value === "string") return value;
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}
