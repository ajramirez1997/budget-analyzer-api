use axum::{
    Extension, Json,
    extract::{Query, State},
};
use serde::Deserialize;
use time::Date;
use uuid::Uuid;

use crate::{
    dto::{
        auth::ApiResponse,
        report::{AiInsightsData, ReportData, TopMerchantsData},
    },
    errors::AppError,
    models::user::AuthenticatedUser,
    services::report_service,
    state::AppState,
};

#[derive(Debug, Deserialize)]
pub struct ReportRangeQuery {
    pub budget_id: Uuid,
    /// Inclusive range start (`YYYY-MM-DD`).
    pub from: String,
    /// Inclusive range end (`YYYY-MM-DD`).
    pub to: String,
}

#[derive(Debug, Deserialize)]
pub struct AiInsightsQuery {
    pub budget_id: Uuid,
    /// `true` regenerates even when insights are already cached this month.
    pub force: Option<bool>,
}

/// Parses and validates one report range bound.
fn parse_bound(name: &'static str, value: &str) -> Result<Date, AppError> {
    crate::dto::validation::parse_date(value.trim()).ok_or_else(|| {
        AppError::Validation(std::collections::BTreeMap::from([(
            name.to_owned(),
            vec!["Must be a valid date (YYYY-MM-DD)".to_owned()],
        )]))
    })
}

#[utoipa::path(
    get,
    path = "/api/v1/reports/spending",
    params(
        ("budget_id" = Uuid, Query, description = "The budget to report on"),
        ("from" = String, Query, description = "Inclusive range start (YYYY-MM-DD)"),
        ("to" = String, Query, description = "Inclusive range end (YYYY-MM-DD)")
    ),
    responses(
        (status = 200, description = "Spending totals per bucket and per category", body = ApiResponse<ReportData>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Budget belongs to another user"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Spending totals over the requested range — daily buckets for short ranges,
/// calendar months for longer ones.
pub async fn spending_report(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Query(query): Query<ReportRangeQuery>,
) -> Result<Json<ApiResponse<ReportData>>, AppError> {
    let from = parse_bound("from", &query.from)?;
    let to = parse_bound("to", &query.to)?;
    if from > to {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "from".to_owned(),
            vec!["Must be on or before the end date".to_owned()],
        )])));
    }

    let data =
        report_service::spending_report(&state.pool, authenticated.id, query.budget_id, from, to)
            .await?;

    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        data,
    )))
}

#[utoipa::path(
    get,
    path = "/api/v1/reports/merchants",
    params(
        ("budget_id" = Uuid, Query, description = "The budget to report on"),
        ("from" = String, Query, description = "Inclusive range start (YYYY-MM-DD)"),
        ("to" = String, Query, description = "Inclusive range end (YYYY-MM-DD)")
    ),
    responses(
        (status = 200, description = "Top merchants by spending", body = ApiResponse<TopMerchantsData>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Budget belongs to another user"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// The top merchants by spending inside the covered range.
pub async fn top_merchants(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Query(query): Query<ReportRangeQuery>,
) -> Result<Json<ApiResponse<TopMerchantsData>>, AppError> {
    let from = parse_bound("from", &query.from)?;
    let to = parse_bound("to", &query.to)?;
    if from > to {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "from".to_owned(),
            vec!["Must be on or before the end date".to_owned()],
        )])));
    }

    let data =
        report_service::top_merchants(&state.pool, authenticated.id, query.budget_id, from, to)
            .await?;

    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        data,
    )))
}

#[utoipa::path(
    get,
    path = "/api/v1/reports/ai-insights",
    params(
        ("budget_id" = Uuid, Query, description = "The budget to analyze"),
        ("force" = Option<bool>, Query, description = "Regenerate even when cached insights exist")
    ),
    responses(
        (status = 200, description = "AI spending insights for the current month (generated on first request)", body = ApiResponse<AiInsightsData>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Budget belongs to another user"),
        (status = 422, description = "AI provider not configured or generation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Returns the AI insights for the current month, generating and caching them
/// on first request.
pub async fn get_ai_insights(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Query(query): Query<AiInsightsQuery>,
) -> Result<Json<ApiResponse<AiInsightsData>>, AppError> {
    let data =
        report_service::get_ai_insights(&state.pool, authenticated.id, query.budget_id).await?;

    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        data,
    )))
}

#[utoipa::path(
    post,
    path = "/api/v1/reports/ai-insights",
    params(
        ("budget_id" = Uuid, Query, description = "The budget to analyze"),
        ("force" = Option<bool>, Query, description = "Regenerate even when cached insights exist")
    ),
    responses(
        (status = 200, description = "AI spending insights regenerated", body = ApiResponse<AiInsightsData>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Budget belongs to another user"),
        (status = 422, description = "AI provider not configured or generation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Regenerates the AI insights for the current month.
pub async fn generate_ai_insights(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Query(query): Query<AiInsightsQuery>,
) -> Result<Json<ApiResponse<AiInsightsData>>, AppError> {
    let data = report_service::generate_ai_insights(
        &state.pool,
        authenticated.id,
        query.budget_id,
        query.force.unwrap_or(true),
    )
    .await?;

    Ok(Json(ApiResponse::success("AI insights generated", data)))
}
