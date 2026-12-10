use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use utoipa::ToSchema;

use crate::state::AppState;

#[derive(Serialize, ToSchema)]
pub struct HealthResponse {
    status: &'static str,
}

#[utoipa::path(
    get,
    path = "/health",
    responses((status = 200, description = "Application liveness", body = HealthResponse))
)]
/// Reports basic application liveness.
pub async fn liveness() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok" })
}

#[utoipa::path(
    get,
    path = "/api/v1/health",
    responses((status = 200, description = "Versioned application liveness", body = HealthResponse))
)]
/// Liveness probe exposed under the versioned API prefix.
pub async fn versioned_liveness() -> Json<HealthResponse> {
    liveness().await
}

#[utoipa::path(
    get,
    path = "/ready",
    responses(
        (status = 200, description = "Application dependencies are ready", body = HealthResponse),
        (status = 503, description = "Required dependency is unavailable", body = HealthResponse)
    )
)]
/// Verifies the PostgreSQL dependency with a trivial query before reporting readiness.
pub async fn readiness(State(state): State<AppState>) -> Response {
    match sqlx::query("SELECT 1").execute(&state.pool).await {
        Ok(_) => (StatusCode::OK, Json(HealthResponse { status: "ready" })).into_response(),
        Err(error) => {
            tracing::warn!(%error, "readiness check failed");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(HealthResponse {
                    status: "not_ready",
                }),
            )
                .into_response()
        }
    }
}
