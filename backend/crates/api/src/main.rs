//! HTTP API. Configuration via environment:
//! - `DATABASE_URL` (required), e.g. `postgres://erp:erp@localhost/erp`
//! - `BIND_ADDR` (default `127.0.0.1:8080`)
//! - `RUN_MIGRATIONS` (default `true`)

use std::net::SocketAddr;

use anyhow::Context;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::NaiveDate;
use erp_db::{engine, reference, reports, DbError};
use erp_domain::journal::EntryDraft;
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use tower_http::cors::CorsLayer;
use tower_http::trace::TraceLayer;

#[derive(Clone)]
struct AppState {
    pool: PgPool,
}

struct ApiError(DbError);

impl From<DbError> for ApiError {
    fn from(e: DbError) -> Self {
        ApiError(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, kind) = match &self.0 {
            e if e.is_rejection() => (StatusCode::UNPROCESSABLE_ENTITY, "rejected"),
            DbError::NotFound(_) => (StatusCode::NOT_FOUND, "not_found"),
            _ => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
        };
        if status == StatusCode::INTERNAL_SERVER_ERROR {
            tracing::error!(error = %self.0, "request failed");
        }
        let message =
            if status == StatusCode::INTERNAL_SERVER_ERROR { "internal error".to_owned() } else { self.0.to_string() };
        (status, Json(json!({ "error": kind, "message": message }))).into_response()
    }
}

type ApiResult<T> = Result<Json<T>, ApiError>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,tower_http=info,sqlx=warn".into()),
        )
        .init();

    let url = std::env::var("DATABASE_URL").context("DATABASE_URL must be set")?;
    let pool = erp_db::connect(&url).await.context("connecting to the database")?;
    if std::env::var("RUN_MIGRATIONS").map(|v| v != "false").unwrap_or(true) {
        erp_db::MIGRATOR.run(&pool).await.context("running migrations")?;
    }

    let addr: SocketAddr =
        std::env::var("BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:8080".into()).parse().context("BIND_ADDR")?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "listening");
    axum::serve(listener, app(AppState { pool }))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

fn app(state: AppState) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/entities", get(entities))
        .route("/api/ledgers", get(ledgers))
        .route("/api/accounts", get(accounts))
        .route("/api/dimension-values", get(dimension_values))
        .route("/api/journal-entries", get(list_entries).post(post_entry))
        .route("/api/journal-entries/{id}", get(get_entry))
        .route("/api/journal-entries/{id}/reverse", post(reverse_entry))
        .route("/api/reports/trial-balance", get(trial_balance))
        .route("/api/reports/summary", get(summary))
        .route("/api/reports/cash-flow", get(cash_flow))
        .layer(TraceLayer::new_for_http())
        // Pilot: the Vite dev server proxies /api, so CORS is only needed for direct calls.
        .layer(CorsLayer::permissive())
        .with_state(state)
}

async fn health(State(s): State<AppState>) -> Result<Json<serde_json::Value>, ApiError> {
    sqlx::query("select 1").execute(&s.pool).await.map_err(DbError::from)?;
    Ok(Json(json!({ "status": "ok" })))
}

async fn entities(State(s): State<AppState>) -> ApiResult<Vec<reference::EntityInfo>> {
    Ok(Json(reference::entities(&s.pool).await?))
}

async fn ledgers(State(s): State<AppState>) -> ApiResult<Vec<reference::LedgerInfo>> {
    Ok(Json(reference::ledgers(&s.pool).await?))
}

async fn accounts(State(s): State<AppState>) -> ApiResult<Vec<reference::AccountInfo>> {
    Ok(Json(reference::accounts(&s.pool).await?))
}

async fn dimension_values(State(s): State<AppState>) -> ApiResult<Vec<reference::DimensionValueInfo>> {
    Ok(Json(reference::dimension_values(&s.pool).await?))
}

async fn post_entry(
    State(s): State<AppState>,
    Json(draft): Json<EntryDraft>,
) -> Result<(StatusCode, Json<engine::PostedEntry>), ApiError> {
    let posted = engine::post(&s.pool, draft).await?;
    let status = if posted.replayed { StatusCode::OK } else { StatusCode::CREATED };
    Ok((status, Json(posted)))
}

#[derive(Deserialize)]
struct ListQuery {
    entity: String,
    ledger: Option<String>,
    limit: Option<i64>,
}

async fn list_entries(State(s): State<AppState>, Query(q): Query<ListQuery>) -> ApiResult<Vec<reports::EntrySummary>> {
    Ok(Json(reports::list_entries(&s.pool, &q.entity, q.ledger.as_deref(), q.limit.unwrap_or(50)).await?))
}

async fn get_entry(State(s): State<AppState>, Path(id): Path<i64>) -> ApiResult<reports::EntryDetail> {
    Ok(Json(reports::get_entry(&s.pool, id).await?))
}

#[derive(Deserialize)]
struct ReverseBody {
    posting_date: NaiveDate,
    reason_code: String,
    created_by: String,
}

async fn reverse_entry(
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Json(b): Json<ReverseBody>,
) -> Result<(StatusCode, Json<engine::PostedEntry>), ApiError> {
    let posted = engine::reverse(&s.pool, id, b.posting_date, &b.reason_code, &b.created_by).await?;
    Ok((StatusCode::CREATED, Json(posted)))
}

#[derive(Deserialize)]
struct ReportQuery {
    entity: String,
    ledger: String,
    year: i32,
    period_from: Option<i16>,
    period_to: Option<i16>,
}

async fn trial_balance(
    State(s): State<AppState>,
    Query(q): Query<ReportQuery>,
) -> ApiResult<Vec<reports::TrialBalanceRow>> {
    Ok(Json(
        reports::trial_balance(
            &s.pool,
            &q.entity,
            &q.ledger,
            q.year,
            q.period_from.unwrap_or(1),
            q.period_to.unwrap_or(16),
        )
        .await?,
    ))
}

async fn summary(State(s): State<AppState>, Query(q): Query<ReportQuery>) -> ApiResult<reports::StatementSummary> {
    Ok(Json(reports::statement_summary(&s.pool, &q.entity, &q.ledger, q.year, q.period_to.unwrap_or(16)).await?))
}

async fn cash_flow(State(s): State<AppState>, Query(q): Query<ReportQuery>) -> ApiResult<Vec<reports::CashFlowRow>> {
    Ok(Json(
        reports::cash_flow(
            &s.pool,
            &q.entity,
            &q.ledger,
            q.year,
            q.period_from.unwrap_or(1),
            q.period_to.unwrap_or(16),
        )
        .await?,
    ))
}
