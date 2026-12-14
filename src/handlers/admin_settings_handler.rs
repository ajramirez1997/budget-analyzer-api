use axum::{Extension, Json, extract::State};

use crate::{
    dto::auth::{AdminSettingItem, AdminSettingsData, ApiResponse, UpdateAppSettingsRequest},
    errors::AppError,
    models::user::AuthenticatedUser,
    services::app_settings_service,
    state::AppState,
};

fn settings_items(settings: &app_settings_service::AppSettings) -> Vec<AdminSettingItem> {
    vec![
        AdminSettingItem {
            key: "receipt_monthly_quota".to_owned(),
            value: settings.receipt_monthly_quota.to_string(),
        },
        AdminSettingItem {
            key: "price_deal_threshold_pct".to_owned(),
            value: settings.price_deal_threshold_pct.to_string(),
        },
        AdminSettingItem {
            key: "reminder_lead_days".to_owned(),
            value: settings.reminder_lead_days.to_string(),
        },
        AdminSettingItem {
            key: "max_ocr_attempts".to_owned(),
            value: settings.max_ocr_attempts.to_string(),
        },
    ]
}

#[utoipa::path(
    get,
    path = "/api/v1/admin/settings",
    responses(
        (status = 200, description = "The admin-editable app settings", body = ApiResponse<AdminSettingsData>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Admin access required")
    ),
    security(("sessionCookie" = []))
)]
/// Lists the admin-editable app settings.
pub async fn get_settings(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
) -> Result<Json<ApiResponse<AdminSettingsData>>, AppError> {
    if authenticated.role != "admin" {
        return Err(AppError::Forbidden);
    }

    let settings = app_settings_service::get_all(&state.pool).await?;
    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        AdminSettingsData {
            settings: settings_items(&settings),
        },
    )))
}

#[utoipa::path(
    patch,
    path = "/api/v1/admin/settings",
    request_body = UpdateAppSettingsRequest,
    responses(
        (status = 200, description = "Settings updated", body = ApiResponse<AdminSettingsData>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Admin access required"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Updates the admin-editable app settings.
pub async fn update_settings(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Json(payload): Json<UpdateAppSettingsRequest>,
) -> Result<Json<ApiResponse<AdminSettingsData>>, AppError> {
    if authenticated.role != "admin" {
        return Err(AppError::Forbidden);
    }

    let updates = vec![
        (
            "receipt_monthly_quota".to_owned(),
            payload.receipt_monthly_quota.trim().to_owned(),
        ),
        (
            "price_deal_threshold_pct".to_owned(),
            payload.price_deal_threshold_pct.trim().to_owned(),
        ),
        (
            "reminder_lead_days".to_owned(),
            payload.reminder_lead_days.trim().to_owned(),
        ),
        (
            "max_ocr_attempts".to_owned(),
            payload.max_ocr_attempts.trim().to_owned(),
        ),
    ];

    let settings =
        app_settings_service::update_many(&state.pool, &updates, authenticated.id).await?;

    Ok(Json(ApiResponse::success(
        "Settings updated",
        AdminSettingsData {
            settings: settings_items(&settings),
        },
    )))
}
