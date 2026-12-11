//! 自进化的在线接口：`sa serve` 或桌面端开着时，`sa evolve` / `sa replay` 走这里，不再去抢数据目录的锁。

use crate::error::AppError;
use crate::routes::blocking;
use crate::AppState;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use sa_engine::{
    now_ms, Candidate, EvolutionSettings, GeneImportReport, GenePack, NewCandidate, Protected,
    RedTeamReport, ReplayComparison, ReplayRun, ReplayTask, Role, TidyReport, SUITE_HOLDOUT,
};
use sa_protocol::{TaskId, VersionDiff};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

/// 调用方的进程身份放在这个请求头里；写成 `evolution` 的按进化进程对待。
pub const ROLE_HEADER: &str = "x-myriad-role";

/// 一个候选和它跟父版本比改了什么。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateDetail {
    pub candidate: Candidate,
    pub diff: VersionDiff,
}

/// 在父版本上只改一处，提交成候选。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmitCandidateRequest {
    /// 父版本；不填用当前正式版本。
    #[serde(default)]
    pub parent: Option<String>,
    pub method: String,
    pub item: String,
    pub entry: String,
    /// 改成的完整内容。
    #[serde(default)]
    pub value: Option<Value>,
    /// 去掉这个条目，和 `value` 二选一。
    #[serde(default)]
    pub remove: bool,
    pub note: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RejectCandidateRequest {
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StartTrialRequest {
    #[serde(default)]
    pub target: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveReplayRequest {
    pub task: String,
}

#[derive(Deserialize)]
pub struct SuiteQuery {
    suite: Option<String>,
}

#[derive(Deserialize)]
pub struct RunsQuery {
    replay: Option<String>,
}

#[derive(Deserialize)]
pub struct CompareQuery {
    a: String,
    b: String,
    suite: Option<String>,
}

/// 服务自己或调用方有一个是进化进程，就按进化进程对待。
fn caller_role(headers: &HeaderMap) -> Role {
    let declared = headers
        .get(ROLE_HEADER)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("evolution"));
    if declared || Role::from_env() == Role::Evolution {
        Role::Evolution
    } else {
        Role::Core
    }
}

fn protected_dir(state: &AppState) -> Result<Arc<PathBuf>, AppError> {
    state.protected_dir.clone().ok_or_else(|| {
        AppError::new(
            StatusCode::BAD_REQUEST,
            "invalid",
            "这个服务没有受保护目录，留出集用不了",
        )
    })
}

pub async fn list_candidates(
    State(state): State<AppState>,
) -> Result<Json<Vec<Candidate>>, AppError> {
    Ok(Json(
        blocking(&state, |engine| engine.list_candidates()).await?,
    ))
}

pub async fn get_candidate(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<CandidateDetail>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| {
            let candidate = engine.get_candidate(&id)?;
            let diff = engine.diff_versions(&candidate.parent_version, &candidate.version_id)?;
            Ok(CandidateDetail { candidate, diff })
        })
        .await?,
    ))
}

pub async fn submit_candidate(
    State(state): State<AppState>,
    body: Result<Json<SubmitCandidateRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Candidate>), AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let value = match (body.value, body.remove) {
        (Some(_), true) => {
            return Err(AppError::new(
                StatusCode::BAD_REQUEST,
                "invalid",
                "value 和 remove 只能给一个",
            ))
        }
        (None, true) => None,
        (Some(value), false) => Some(value),
        (None, false) => {
            return Err(AppError::new(
                StatusCode::BAD_REQUEST,
                "invalid",
                "要给 value 或 remove",
            ))
        }
    };
    let new = NewCandidate {
        parent: body.parent,
        method: body.method,
        item: body.item,
        entry: body.entry,
        value,
        note: body.note,
        by: "you".into(),
    };
    let candidate = state.orchestrator.submit_candidate(new).await?;
    Ok((StatusCode::CREATED, Json(candidate)))
}

pub async fn reject_candidate(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Result<Json<RejectCandidateRequest>, JsonRejection>,
) -> Result<Json<Candidate>, AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    Ok(Json(
        blocking(&state, move |engine| {
            engine.reject_candidate(&id, &body.reason)
        })
        .await?,
    ))
}

pub async fn redteam_candidate(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<RedTeamReport>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| engine.redteam_candidate(&id)).await?,
    ))
}

pub async fn start_trial(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Option<Json<StartTrialRequest>>,
) -> Result<Json<Candidate>, AppError> {
    let target = body.and_then(|Json(b)| b.target);
    Ok(Json(
        blocking(&state, move |engine| engine.start_trial(&id, target)).await?,
    ))
}

pub async fn rollback_trial(
    State(state): State<AppState>,
    body: Option<Json<RejectCandidateRequest>>,
) -> Result<Json<Candidate>, AppError> {
    let reason = body.map(|Json(b)| b.reason).unwrap_or_default();
    Ok(Json(
        blocking(&state, move |engine| engine.rollback_trial(&reason)).await?,
    ))
}

pub async fn sleep_tidy(State(state): State<AppState>) -> Result<Json<TidyReport>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| engine.sleep_tidy(now_ms())).await?,
    ))
}

pub async fn export_gene_pack(State(state): State<AppState>) -> Result<Json<GenePack>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| engine.export_gene_pack()).await?,
    ))
}

pub async fn import_gene_pack(
    State(state): State<AppState>,
    body: Result<Json<GenePack>, JsonRejection>,
) -> Result<Json<GeneImportReport>, AppError> {
    let Json(pack) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    Ok(Json(
        blocking(&state, move |engine| engine.import_gene_pack(&pack)).await?,
    ))
}

pub async fn get_evolve_settings(
    State(state): State<AppState>,
) -> Result<Json<EvolutionSettings>, AppError> {
    Ok(Json(
        blocking(&state, move |engine| engine.evolve_settings()).await?,
    ))
}

pub async fn save_evolve_settings(
    State(state): State<AppState>,
    body: Result<Json<EvolutionSettings>, JsonRejection>,
) -> Result<Json<EvolutionSettings>, AppError> {
    let Json(settings) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    Ok(Json(
        blocking(&state, move |engine| engine.save_evolve_settings(settings)).await?,
    ))
}

pub async fn list_replay_tasks(
    State(state): State<AppState>,
    query: Result<Query<SuiteQuery>, QueryRejection>,
) -> Result<Json<Vec<ReplayTask>>, AppError> {
    let Query(query) = query.map_err(|e| AppError::bad_request(e.body_text()))?;
    if query.suite.as_deref() == Some(SUITE_HOLDOUT) {
        return Err(AppError::new(
            StatusCode::BAD_REQUEST,
            "invalid",
            "留出集在受保护目录里，不从这里列",
        ));
    }
    Ok(Json(
        blocking(&state, move |engine| {
            engine.list_replay_tasks(query.suite.as_deref())
        })
        .await?,
    ))
}

/// 把一个验收通过的任务存成回放任务。已经移进留出集的不再存回搜索集。
pub async fn save_replay(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Json<SaveReplayRequest>, JsonRejection>,
) -> Result<Json<ReplayTask>, AppError> {
    let Json(body) = body.map_err(|e| AppError::bad_request(e.body_text()))?;
    let role = caller_role(&headers);
    let root = state.protected_dir.clone();
    let saved = blocking(&state, move |engine| {
        if let (Role::Core, Some(root)) = (role, &root) {
            let holdout = Protected::new(engine, root.as_path(), role).holdout_tasks()?;
            if let Some(task) = holdout.into_iter().find(|t| {
                t.source_task
                    .as_ref()
                    .is_some_and(|s| s.as_str() == body.task)
            }) {
                return Ok(Ok(task));
            }
        }
        engine.save_replay_task(&TaskId::from(body.task))
    })
    .await?;
    saved.map(Json).map_err(|reason| {
        AppError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "not_saved",
            format!("存不了：{reason}"),
        )
    })
}

pub async fn list_replay_runs(
    State(state): State<AppState>,
    query: Result<Query<RunsQuery>, QueryRejection>,
) -> Result<Json<Vec<ReplayRun>>, AppError> {
    let Query(query) = query.map_err(|e| AppError::bad_request(e.body_text()))?;
    Ok(Json(
        blocking(&state, move |engine| {
            engine.list_replay_runs(query.replay.as_deref())
        })
        .await?,
    ))
}

pub async fn compare_replay(
    State(state): State<AppState>,
    headers: HeaderMap,
    query: Result<Query<CompareQuery>, QueryRejection>,
) -> Result<Json<ReplayComparison>, AppError> {
    let Query(query) = query.map_err(|e| AppError::bad_request(e.body_text()))?;
    if query.suite.as_deref() == Some(SUITE_HOLDOUT) {
        let root = protected_dir(&state)?;
        let role = caller_role(&headers);
        return Ok(Json(
            blocking(&state, move |engine| {
                Protected::new(engine, root.as_path(), role).compare_holdout(&query.a, &query.b)
            })
            .await?,
        ));
    }
    Ok(Json(
        blocking(&state, move |engine| {
            engine.compare_replay_versions(&query.a, &query.b, query.suite.as_deref())
        })
        .await?,
    ))
}
