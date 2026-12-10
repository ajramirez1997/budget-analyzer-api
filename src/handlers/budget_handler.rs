use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use uuid::Uuid;

use crate::{
    dto::{
        ValidatedJson,
        auth::ApiResponse,
        budget::{
            BudgetCreateRequest, BudgetResponse, BudgetUpdateRequest, DashboardData, DashboardQuery,
        },
        common::EmptyData,
    },
    errors::AppError,
    models::user::AuthenticatedUser,
    services::budget_service,
    state::AppState,
};

/// Aggregates budget, spending, and category totals for one selected budget
/// (defaults to the most recently created budget), with an optional chart
/// window (`year`, `6m`, or `week`) that scopes the trend and breakdown.
#[utoipa::path(
    get,
    path = "/api/v1/dashboard",
    params(
        ("budget_id" = Option<Uuid>, Query, description = "Budget to report on; defaults to the newest budget"),
        ("range" = Option<String>, Query, description = "Chart window: year, 6m, or week; omitted returns the full trajectory")
    ),
    responses(
        (status = 200, description = "Dashboard aggregation for the selected budget", body = ApiResponse<DashboardData>),
        (status = 401, description = "Authentication required"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
pub async fn dashboard(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Query(query): Query<DashboardQuery>,
) -> Result<Json<ApiResponse<DashboardData>>, AppError> {
    let data = budget_service::dashboard(
        &state.pool,
        authenticated.id,
        query.budget_id,
        query.range.as_deref(),
    )
    .await?;
    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        data,
    )))
}

/// Creates a monthly budget for the authenticated user.
#[utoipa::path(
    post,
    path = "/api/v1/budgets",
    request_body = BudgetCreateRequest,
    responses(
        (status = 201, description = "Monthly budget created", body = ApiResponse<BudgetResponse>),
        (status = 401, description = "Authentication required"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
pub async fn create_budget(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    ValidatedJson(payload): ValidatedJson<BudgetCreateRequest>,
) -> Result<(StatusCode, Json<ApiResponse<BudgetResponse>>), AppError> {
    let budget = budget_service::create_budget(&state.pool, authenticated.id, &payload).await?;
    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::success("Monthly budget created.", budget)),
    ))
}

/// Updates a monthly budget owned by the caller.
#[utoipa::path(
    patch,
    path = "/api/v1/budgets/{budget_id}",
    params(("budget_id" = Uuid, Path, description = "Budget identifier")),
    request_body = BudgetUpdateRequest,
    responses(
        (status = 200, description = "Monthly budget updated", body = ApiResponse<BudgetResponse>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Budget belongs to another user"),
        (status = 404, description = "Budget not found"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
pub async fn update_budget(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(budget_id): Path<Uuid>,
    ValidatedJson(payload): ValidatedJson<BudgetUpdateRequest>,
) -> Result<Json<ApiResponse<BudgetResponse>>, AppError> {
    let budget =
        budget_service::update_budget(&state.pool, authenticated.id, budget_id, &payload).await?;
    Ok(Json(ApiResponse::success(
        "Monthly budget updated.",
        budget,
    )))
}

/// Deletes a monthly budget; rejected when transactions still reference it.
#[utoipa::path(
    delete,
    path = "/api/v1/budgets/{budget_id}",
    params(("budget_id" = Uuid, Path, description = "Budget identifier")),
    responses(
        (status = 200, description = "Monthly budget deleted", body = ApiResponse<EmptyData>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Budget belongs to another user"),
        (status = 404, description = "Budget not found"),
        (status = 422, description = "Budget has transactions", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
pub async fn delete_budget(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(budget_id): Path<Uuid>,
) -> Result<Json<ApiResponse<EmptyData>>, AppError> {
    budget_service::delete_budget(&state.pool, authenticated.id, budget_id).await?;
    Ok(Json(ApiResponse::success(
        "Monthly budget deleted.",
        EmptyData {},
    )))
}
