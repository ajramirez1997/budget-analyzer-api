use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
};
use rust_decimal::Decimal;
use uuid::Uuid;

use crate::{
    dto::{
        ValidatedJson,
        auth::ApiResponse,
        budget::{
            RecurringCreateRequest, RecurringResponse, RecurringUpdateRequest,
            UpcomingRecurringData,
        },
        common::EmptyData,
        validation::parse_date,
    },
    errors::AppError,
    models::user::AuthenticatedUser,
    services::recurring_service,
    state::AppState,
};

#[utoipa::path(
    get,
    path = "/api/v1/recurring",
    responses(
        (status = 200, description = "Recurring rules owned by the authenticated user", body = ApiResponse<Vec<RecurringResponse>>),
        (status = 401, description = "Authentication required")
    ),
    security(("sessionCookie" = []))
)]
/// Lists the user's recurring rules, soonest occurrence first.
pub async fn list_rules(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
) -> Result<Json<ApiResponse<Vec<RecurringResponse>>>, AppError> {
    let rules = recurring_service::list_rules(&state.pool, authenticated.id).await?;
    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        rules,
    )))
}

#[utoipa::path(
    get,
    path = "/api/v1/recurring/upcoming",
    responses(
        (status = 200, description = "Rules due within the reminder horizon and overdue ones", body = ApiResponse<UpcomingRecurringData>),
        (status = 401, description = "Authentication required")
    ),
    security(("sessionCookie" = []))
)]
/// Lists the rules due within the reminder horizon (5 days) plus overdue ones,
/// driving the notification bell and dashboard strip.
pub async fn upcoming(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
) -> Result<Json<ApiResponse<UpcomingRecurringData>>, AppError> {
    let data = recurring_service::upcoming(&state.pool, authenticated.id).await?;
    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        data,
    )))
}

#[utoipa::path(
    post,
    path = "/api/v1/recurring",
    request_body = RecurringCreateRequest,
    responses(
        (status = 201, description = "Recurring rule created", body = ApiResponse<RecurringResponse>),
        (status = 401, description = "Authentication required"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Creates a recurring expense rule.
pub async fn create_rule(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    ValidatedJson(payload): ValidatedJson<RecurringCreateRequest>,
) -> Result<(StatusCode, Json<ApiResponse<RecurringResponse>>), AppError> {
    let rule = recurring_service::create_rule(
        &state.pool,
        authenticated.id,
        payload.name.trim(),
        parse_amount(&payload.amount)?,
        payload.merchant_name.as_deref(),
        payload.payment_method.as_deref(),
        payload.budget_id.ok_or(AppError::Internal)?,
        payload.budget_category_id.ok_or(AppError::Internal)?,
        payload.cadence.trim(),
        payload.weekday,
        payload.day_of_month,
        payload.yearly_month,
        payload.yearly_day,
        parse_date(&payload.start_date).ok_or(AppError::Internal)?,
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::success("Recurring rule created.", rule)),
    ))
}

#[utoipa::path(
    patch,
    path = "/api/v1/recurring/{rule_id}",
    request_body = RecurringUpdateRequest,
    responses(
        (status = 200, description = "Recurring rule updated", body = ApiResponse<RecurringResponse>),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Recurring rule not found"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Updates a recurring rule; changes apply from the next occurrence onward.
pub async fn update_rule(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(rule_id): Path<Uuid>,
    ValidatedJson(payload): ValidatedJson<RecurringUpdateRequest>,
) -> Result<Json<ApiResponse<RecurringResponse>>, AppError> {
    let rule = recurring_service::update_rule(
        &state.pool,
        authenticated.id,
        rule_id,
        payload.name.trim(),
        parse_amount(&payload.amount)?,
        payload.merchant_name.as_deref(),
        payload.payment_method.as_deref(),
        payload.budget_id.ok_or(AppError::Internal)?,
        payload.budget_category_id.ok_or(AppError::Internal)?,
        payload.cadence.trim(),
        payload.weekday,
        payload.day_of_month,
        payload.yearly_month,
        payload.yearly_day,
    )
    .await?;
    Ok(Json(ApiResponse::success("Recurring rule updated.", rule)))
}

#[utoipa::path(
    delete,
    path = "/api/v1/recurring/{rule_id}",
    responses(
        (status = 200, description = "Recurring rule deleted", body = ApiResponse<EmptyData>),
        (status = 401, description = "Authentication required"),
        (status = 404, description = "Recurring rule not found")
    ),
    security(("sessionCookie" = []))
)]
/// Deletes a recurring rule; posted transactions are never touched.
pub async fn delete_rule(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(rule_id): Path<Uuid>,
) -> Result<Json<ApiResponse<EmptyData>>, AppError> {
    recurring_service::delete_rule(&state.pool, authenticated.id, rule_id).await?;
    Ok(Json(ApiResponse::success(
        "Recurring rule deleted.",
        EmptyData {},
    )))
}

#[utoipa::path(
    post,
    path = "/api/v1/recurring/{rule_id}/pause",
    responses(
        (status = 200, description = "Recurring rule paused", body = ApiResponse<RecurringResponse>),
        (status = 401, description = "Authentication required")
    ),
    security(("sessionCookie" = []))
)]
/// Pauses a recurring rule so nothing posts until it is resumed.
pub async fn pause_rule(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(rule_id): Path<Uuid>,
) -> Result<Json<ApiResponse<RecurringResponse>>, AppError> {
    recurring_service::set_active(&state.pool, authenticated.id, rule_id, false).await?;
    respond_with_rule(&state, authenticated.id, rule_id).await
}

#[utoipa::path(
    post,
    path = "/api/v1/recurring/{rule_id}/resume",
    responses(
        (status = 200, description = "Recurring rule resumed", body = ApiResponse<RecurringResponse>),
        (status = 401, description = "Authentication required")
    ),
    security(("sessionCookie" = []))
)]
/// Resumes a paused recurring rule.
pub async fn resume_rule(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(rule_id): Path<Uuid>,
) -> Result<Json<ApiResponse<RecurringResponse>>, AppError> {
    recurring_service::set_active(&state.pool, authenticated.id, rule_id, true).await?;
    respond_with_rule(&state, authenticated.id, rule_id).await
}

#[utoipa::path(
    post,
    path = "/api/v1/recurring/{rule_id}/skip",
    responses(
        (status = 200, description = "Occurrence skipped", body = ApiResponse<RecurringResponse>),
        (status = 401, description = "Authentication required")
    ),
    security(("sessionCookie" = []))
)]
/// Skips the current occurrence without posting anything.
pub async fn skip_occurrence(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(rule_id): Path<Uuid>,
) -> Result<Json<ApiResponse<RecurringResponse>>, AppError> {
    recurring_service::skip_occurrence(&state.pool, authenticated.id, rule_id).await?;
    respond_with_rule(&state, authenticated.id, rule_id).await
}

#[utoipa::path(
    post,
    path = "/api/v1/recurring/{rule_id}/run-now",
    responses(
        (status = 200, description = "Occurrence recorded", body = ApiResponse<RecurringResponse>),
        (status = 401, description = "Authentication required")
    ),
    security(("sessionCookie" = []))
)]
/// Posts the current occurrence immediately.
pub async fn run_now(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(rule_id): Path<Uuid>,
) -> Result<Json<ApiResponse<RecurringResponse>>, AppError> {
    recurring_service::run_now(&state.pool, authenticated.id, rule_id).await?;
    respond_with_rule(&state, authenticated.id, rule_id).await
}

/// Re-reads the rule after an action so the UI reflects the new schedule.
async fn respond_with_rule(
    state: &AppState,
    user_id: Uuid,
    rule_id: Uuid,
) -> Result<Json<ApiResponse<RecurringResponse>>, AppError> {
    let rule = recurring_service::find_rule(&state.pool, user_id, rule_id).await?;
    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        rule,
    )))
}

/// Parses the decimal amount; `Internal` when the DTO validation was bypassed.
fn parse_amount(amount: &str) -> Result<Decimal, AppError> {
    amount
        .trim()
        .parse::<Decimal>()
        .map_err(|_| AppError::Internal)
}
