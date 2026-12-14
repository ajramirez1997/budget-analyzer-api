use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
};
use serde::Deserialize;
use time::Date;
use uuid::Uuid;

use crate::{
    dto::{
        ValidatedJson,
        auth::ApiResponse,
        budget::{
            ItemPriceHistoryData, ItemPriceHistoryQuery, PaginationQuery, TransactionCreateRequest,
            TransactionFormOptionsData, TransactionResponse, TransactionUpdateRequest,
        },
        common::EmptyData,
    },
    errors::AppError,
    models::user::AuthenticatedUser,
    services::transaction_service,
    state::AppState,
};

#[utoipa::path(
    get,
    path = "/api/v1/transactions",
    params(
        ("page" = Option<u32>, Query, description = "Page number"),
        ("page_size" = Option<u32>, Query, description = "Items per page")
    ),
    responses(
        (status = 200, description = "Paginated transaction history", body = ApiResponse<Vec<TransactionResponse>>),
        (status = 401, description = "Authentication required"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Returns one page of the caller's transaction history plus pagination metadata.
pub async fn list_transactions(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Query(query): Query<PaginationQuery>,
) -> Result<Json<ApiResponse<Vec<TransactionResponse>>>, AppError> {
    let (page, page_size) = query.bounds().map_err(AppError::Validation)?;
    let (transactions, pagination) =
        transaction_service::list(&state.pool, authenticated.id, page, page_size).await?;
    Ok(Json(ApiResponse {
        success: true,
        message: "Request completed successfully",
        data: Some(transactions),
        meta: Some(serde_json::json!(pagination)),
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/transactions/form-options",
    responses(
        (status = 200, description = "Budgets, categories and merchants for the transaction form", body = ApiResponse<TransactionFormOptionsData>),
        (status = 401, description = "Authentication required")
    ),
    security(("sessionCookie" = []))
)]
/// Supplies the budgets, categories, and merchants that populate the transaction form.
pub async fn form_options(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
) -> Result<Json<ApiResponse<TransactionFormOptionsData>>, AppError> {
    let data = transaction_service::form_options(&state.pool, authenticated.id).await?;
    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        data,
    )))
}

#[derive(Debug, Deserialize)]
pub struct TransactionExportQuery {
    /// Inclusive range start (`YYYY-MM-DD`); omitted = no lower bound.
    pub from: Option<String>,
    /// Inclusive range end (`YYYY-MM-DD`); omitted = no upper bound.
    pub to: Option<String>,
}

#[utoipa::path(
    get,
    path = "/api/v1/transactions/item-price-history",
    params(
        ("name" = Option<String>, Query, description = "Item name"),
        ("exclude_transaction_id" = Option<Uuid>, Query, description = "Transaction to exclude")
    ),
    responses(
        (status = 200, description = "Latest unit price per merchant for an item", body = ApiResponse<ItemPriceHistoryData>),
        (status = 401, description = "Authentication required"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Returns the latest unit price per merchant for an item name.
pub async fn item_price_history(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Query(query): Query<ItemPriceHistoryQuery>,
) -> Result<Json<ApiResponse<ItemPriceHistoryData>>, AppError> {
    let data = transaction_service::item_price_history(
        &state.pool,
        authenticated.id,
        query.name.as_deref().unwrap_or_default(),
        query.exclude_transaction_id,
    )
    .await?;

    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        data,
    )))
}

#[utoipa::path(
    get,
    path = "/api/v1/transactions/export.csv",
    params(
        ("from" = Option<String>, Query, description = "Inclusive range start (YYYY-MM-DD)"),
        ("to" = Option<String>, Query, description = "Inclusive range end (YYYY-MM-DD)")
    ),
    responses(
        (status = 200, description = "CSV export of the user's transactions", body = String),
        (status = 401, description = "Authentication required"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Streams the user's transactions as an RFC 4180 CSV download.
pub async fn export_csv(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Query(query): Query<TransactionExportQuery>,
) -> Result<axum::response::Response, AppError> {
    let parse_date_param =
        |name: &'static str, value: Option<&String>| -> Result<Option<Date>, AppError> {
            match value {
                Some(raw) if !raw.trim().is_empty() => crate::dto::validation::parse_date(raw)
                    .map(Some)
                    .ok_or_else(|| {
                        AppError::Validation(std::collections::BTreeMap::from([(
                            name.to_owned(),
                            vec!["Must be a valid date (YYYY-MM-DD)".to_owned()],
                        )]))
                    }),
                _ => Ok(None),
            }
        };
    let from = parse_date_param("from", query.from.as_ref())?;
    let to = parse_date_param("to", query.to.as_ref())?;

    let (csv, filename) =
        transaction_service::export_csv(&state.pool, authenticated.id, from, to).await?;

    let headers = [
        (
            axum::http::header::CONTENT_TYPE,
            "text/csv; charset=utf-8".to_string(),
        ),
        (
            axum::http::header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{filename}\""),
        ),
    ];

    Ok((StatusCode::OK, headers, csv).into_response())
}

#[utoipa::path(
    post,
    path = "/api/v1/transactions",
    request_body = TransactionCreateRequest,
    responses(
        (status = 201, description = "Transaction created", body = ApiResponse<TransactionResponse>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Budget or category belongs to another user"),
        (status = 404, description = "Budget not found"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Records a new transaction against one of the caller's budgets.
pub async fn create_transaction(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    ValidatedJson(payload): ValidatedJson<TransactionCreateRequest>,
) -> Result<(StatusCode, Json<ApiResponse<TransactionResponse>>), AppError> {
    let transaction = transaction_service::create(&state.pool, authenticated.id, &payload).await?;
    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::success("Transaction created.", transaction)),
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/transactions/{transaction_id}",
    params(("transaction_id" = Uuid, Path, description = "Transaction identifier")),
    responses(
        (status = 200, description = "Transaction details", body = ApiResponse<TransactionResponse>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Transaction belongs to another user"),
        (status = 404, description = "Transaction not found")
    ),
    security(("sessionCookie" = []))
)]
/// Fetches a single transaction owned by the caller.
pub async fn get_transaction(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(transaction_id): Path<Uuid>,
) -> Result<Json<ApiResponse<TransactionResponse>>, AppError> {
    let transaction =
        transaction_service::get(&state.pool, authenticated.id, transaction_id).await?;
    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        transaction,
    )))
}

#[utoipa::path(
    patch,
    path = "/api/v1/transactions/{transaction_id}",
    params(("transaction_id" = Uuid, Path, description = "Transaction identifier")),
    request_body = TransactionUpdateRequest,
    responses(
        (status = 200, description = "Transaction updated", body = ApiResponse<TransactionResponse>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Transaction belongs to another user"),
        (status = 404, description = "Transaction or budget not found"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Updates an existing transaction owned by the caller.
pub async fn update_transaction(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(transaction_id): Path<Uuid>,
    ValidatedJson(payload): ValidatedJson<TransactionUpdateRequest>,
) -> Result<Json<ApiResponse<TransactionResponse>>, AppError> {
    let transaction =
        transaction_service::update(&state.pool, authenticated.id, transaction_id, &payload)
            .await?;
    Ok(Json(ApiResponse::success(
        "Transaction updated.",
        transaction,
    )))
}

#[utoipa::path(
    delete,
    path = "/api/v1/transactions/{transaction_id}",
    params(("transaction_id" = Uuid, Path, description = "Transaction identifier")),
    responses(
        (status = 200, description = "Transaction deleted", body = ApiResponse<EmptyData>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Transaction belongs to another user"),
        (status = 404, description = "Transaction not found")
    ),
    security(("sessionCookie" = []))
)]
/// Deletes a transaction owned by the caller.
pub async fn delete_transaction(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(transaction_id): Path<Uuid>,
) -> Result<Json<ApiResponse<EmptyData>>, AppError> {
    transaction_service::delete(&state.pool, authenticated.id, transaction_id).await?;
    Ok(Json(ApiResponse::success(
        "Transaction deleted.",
        EmptyData {},
    )))
}
