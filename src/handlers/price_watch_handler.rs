use axum::{
    Extension, Json,
    extract::{Query, State},
};

use crate::{
    dto::{
        auth::ApiResponse,
        price_watch::{
            NearbyDealsData, PriceWatchItemData, PriceWatchItemQuery, PriceWatchSummaryData,
        },
    },
    errors::AppError,
    models::user::AuthenticatedUser,
    services::price_watch_service,
    state::AppState,
};

#[utoipa::path(
    get,
    path = "/api/v1/price-watch/summary",
    responses(
        (status = 200, description = "Aggregate price statistics for the caller's purchased items", body = ApiResponse<PriceWatchSummaryData>),
        (status = 401, description = "Authentication required")
    ),
    security(("sessionCookie" = []))
)]
/// Returns per-item price statistics over the caller's own purchase history.
pub async fn list_summary(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
) -> Result<Json<ApiResponse<PriceWatchSummaryData>>, AppError> {
    let data = price_watch_service::summary(&state.pool, authenticated.id).await?;
    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        data,
    )))
}

#[utoipa::path(
    get,
    path = "/api/v1/price-watch/item",
    params(
        ("name" = Option<String>, Query, description = "Item name to inspect")
    ),
    responses(
        (status = 200, description = "Unit price time series for one item", body = ApiResponse<PriceWatchItemData>),
        (status = 401, description = "Authentication required"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Returns the caller's recorded purchases of one item, oldest first.
pub async fn item_history(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Query(query): Query<PriceWatchItemQuery>,
) -> Result<Json<ApiResponse<PriceWatchItemData>>, AppError> {
    let data = price_watch_service::item_history(
        &state.pool,
        authenticated.id,
        query.name.as_deref().unwrap_or_default(),
    )
    .await?;
    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        data,
    )))
}

#[utoipa::path(
    get,
    path = "/api/v1/price-watch/nearby",
    responses(
        (status = 200, description = "Anonymized community deals for items the caller recently bought", body = ApiResponse<NearbyDealsData>),
        (status = 401, description = "Authentication required")
    ),
    security(("sessionCookie" = []))
)]
/// Returns community deals where other price-sharing shoppers recently paid
/// less for items the caller recently bought at the same-named merchant.
pub async fn nearby_deals(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
) -> Result<Json<ApiResponse<NearbyDealsData>>, AppError> {
    let data = price_watch_service::nearby_deals(&state.pool, authenticated.id).await?;
    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        data,
    )))
}
