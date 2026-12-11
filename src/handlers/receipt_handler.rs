use axum::{
    Extension, Json,
    extract::{Path, Query, State, multipart::Multipart},
    http::{HeaderValue, StatusCode, header},
    response::IntoResponse,
};
use std::str::FromStr;
use uuid::Uuid;

use crate::{
    dto::{
        ValidatedJson,
        auth::ApiResponse,
        budget::{
            ReceiptConfirmResponse, ReceiptDiscardResponse, ReceiptFormOptionsData,
            ReceiptListQuery, ReceiptResponse, ReceiptUploadResponse, TransactionCreateRequest,
        },
        common::EmptyData,
    },
    errors::AppError,
    models::user::AuthenticatedUser,
    services::receipt_service,
    state::AppState,
};

#[utoipa::path(
    post,
    path = "/api/v1/receipts",
    request_body(content_type = "multipart/form-data", description = "Receipt upload: `file` (required), `budget_id` (required, must be one of the user's budgets), `description` (required), `notes` (optional)"),
    responses(
        (status = 201, description = "Receipt uploaded", body = ApiResponse<ReceiptUploadResponse>),
        (status = 401, description = "Authentication required"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Uploads a receipt file (image/jpeg, image/png, application/pdf) for AI
/// extraction, storing the uploader's budget, expense description, and notes
/// so the review form always starts from them.
pub async fn upload_receipt(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    multipart: Multipart,
) -> Result<(StatusCode, Json<ApiResponse<ReceiptUploadResponse>>), AppError> {
    let mut file_data: Option<Vec<u8>> = None;
    let mut filename: Option<String> = None;
    let mut mime_type: Option<String> = None;
    let mut budget_id: Option<Uuid> = None;
    let mut user_description: Option<String> = None;
    let mut user_notes: Option<String> = None;

    let mut multipart = multipart;
    while let Some(field) = multipart.next_field().await.map_err(|_| {
        AppError::Validation(std::collections::BTreeMap::from([(
            "file".to_owned(),
            vec!["Failed to parse multipart form".to_owned()],
        )]))
    })? {
        let name = field.name().unwrap_or("").to_owned();
        match name.as_str() {
            "file" => {
                filename = field.file_name().map(|s| s.to_owned());
                mime_type = field.content_type().map(|s| s.to_owned());
                let bytes = field.bytes().await.map_err(|_| {
                    AppError::Validation(std::collections::BTreeMap::from([(
                        "file".to_owned(),
                        vec!["Failed to read file".to_owned()],
                    )]))
                })?;
                file_data = Some(bytes.to_vec());
            }
            "budget_id" => {
                let value = field.text().await.unwrap_or_default();
                let trimmed = value.trim().to_owned();
                if !trimmed.is_empty() {
                    let parsed = Uuid::from_str(&trimmed).map_err(|_| {
                        AppError::Validation(std::collections::BTreeMap::from([(
                            "budget_id".to_owned(),
                            vec!["Must be a valid budget".to_owned()],
                        )]))
                    })?;
                    budget_id = Some(parsed);
                }
            }
            "description" => {
                let value = field.text().await.unwrap_or_default();
                let trimmed = value.trim().to_owned();
                if !trimmed.is_empty() {
                    user_description = Some(trimmed);
                }
            }
            "notes" => {
                let value = field.text().await.unwrap_or_default();
                let trimmed = value.trim().to_owned();
                if !trimmed.is_empty() {
                    user_notes = Some(trimmed);
                }
            }
            _ => {}
        }
    }

    // Validate file
    let file_bytes = file_data.ok_or_else(|| {
        AppError::Validation(std::collections::BTreeMap::from([(
            "file".to_owned(),
            vec!["File is required".to_owned()],
        )]))
    })?;

    let mime = mime_type.ok_or_else(|| {
        AppError::Validation(std::collections::BTreeMap::from([(
            "file".to_owned(),
            vec!["File type could not be determined".to_owned()],
        )]))
    })?;

    // The declared content-type header is client-controlled, so the actual
    // file bytes are sniffed (JPEG/PNG/PDF magic numbers) and cross-checked
    // against the declared type. The shared validator covers the allow-list,
    // the size bound, and the content checks; every failure is a 422 on the
    // `file` field, never a 500.
    receipt_service::validate_uploaded_file(&mime, file_bytes.len() as i64, &file_bytes)?;

    let original_filename = filename.unwrap_or_else(|| "receipt".to_owned());

    // Use the service to upload the receipt
    let response = receipt_service::upload_receipt(
        &state.pool,
        authenticated.id,
        original_filename,
        mime,
        file_bytes.len() as i64,
        file_bytes,
        budget_id,
        user_description,
        user_notes,
    )
    .await?;

    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::success(
            "Receipt uploaded. Processing will begin shortly.",
            response,
        )),
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/receipts",
    params(
        ("page" = Option<u32>, Query, description = "Page number"),
        ("page_size" = Option<u32>, Query, description = "Items per page"),
        ("status" = Option<String>, Query, description = "Filter by pipeline stage: processing, review, confirmed, discarded, failed")
    ),
    responses(
        (status = 200, description = "Paginated receipts", body = ApiResponse<Vec<ReceiptResponse>>),
        (status = 401, description = "Authentication required"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Lists receipts with optional status filter and pagination.
pub async fn list_receipts(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Query(query): Query<ReceiptListQuery>,
) -> Result<Json<ApiResponse<Vec<ReceiptResponse>>>, AppError> {
    let (receipts, pagination) =
        receipt_service::list_receipts(&state.pool, authenticated.id, query).await?;

    Ok(Json(ApiResponse {
        success: true,
        message: "Request completed successfully",
        data: Some(receipts),
        meta: Some(serde_json::to_value(pagination).unwrap_or_default()),
    }))
}

#[utoipa::path(
    get,
    path = "/api/v1/receipts/{receipt_id}",
    params(("receipt_id" = Uuid, Path, description = "Receipt identifier")),
    responses(
        (status = 200, description = "Receipt details", body = ApiResponse<ReceiptResponse>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Receipt belongs to another user"),
        (status = 404, description = "Receipt not found")
    ),
    security(("sessionCookie" = []))
)]
/// Fetches a single receipt with OCR results and items.
pub async fn get_receipt(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(receipt_id): Path<Uuid>,
) -> Result<Json<ApiResponse<ReceiptResponse>>, AppError> {
    let receipt = receipt_service::get_receipt(&state.pool, authenticated.id, receipt_id).await?;

    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        receipt,
    )))
}

#[utoipa::path(
    post,
    path = "/api/v1/receipts/{receipt_id}/confirm",
    params(("receipt_id" = Uuid, Path, description = "Receipt identifier")),
    request_body(content = TransactionCreateRequest, description = "User-reviewed receipt values"),
    responses(
        (status = 200, description = "Receipt confirmed and transaction created", body = ApiResponse<ReceiptConfirmResponse>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Receipt belongs to another user"),
        (status = 404, description = "Receipt not found"),
        (status = 422, description = "Receipt not in extracted/failed status, inconsistent line items vs total, or a possible duplicate (retry with `force: true` in the request body)", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Confirms the OCR extraction and creates a transaction from the receipt data.
///
/// Guards: the line-item sum must match the entered total within 0.50 and the
/// total must be positive; a possible duplicate (same merchant, date, and
/// amount already recorded) is rejected unless `force` is set.
pub async fn confirm_receipt(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(receipt_id): Path<Uuid>,
    ValidatedJson(payload): ValidatedJson<TransactionCreateRequest>,
) -> Result<Json<ApiResponse<ReceiptConfirmResponse>>, AppError> {
    let response =
        receipt_service::confirm_receipt(&state.pool, authenticated.id, receipt_id, &payload)
            .await?;

    Ok(Json(ApiResponse::success(
        "Receipt confirmed and transaction created.",
        response,
    )))
}

#[utoipa::path(
    post,
    path = "/api/v1/receipts/{receipt_id}/discard",
    params(("receipt_id" = Uuid, Path, description = "Receipt identifier")),
    responses(
        (status = 200, description = "Receipt discarded", body = ApiResponse<ReceiptDiscardResponse>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Receipt belongs to another user"),
        (status = 404, description = "Receipt not found")
    ),
    security(("sessionCookie" = []))
)]
/// Discards a receipt (user rejected the extraction).
pub async fn discard_receipt(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(receipt_id): Path<Uuid>,
) -> Result<Json<ApiResponse<ReceiptDiscardResponse>>, AppError> {
    let response =
        receipt_service::discard_receipt(&state.pool, authenticated.id, receipt_id).await?;

    Ok(Json(ApiResponse::success("Receipt discarded.", response)))
}

#[utoipa::path(
    delete,
    path = "/api/v1/receipts/{receipt_id}",
    params(("receipt_id" = Uuid, Path, description = "Receipt identifier")),
    responses(
        (status = 200, description = "Receipt deleted", body = ApiResponse<EmptyData>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Receipt belongs to another user"),
        (status = 404, description = "Receipt not found"),
        (status = 422, description = "Cannot delete receipt linked to a transaction", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Deletes a receipt and its file (only if not linked to a transaction).
pub async fn delete_receipt(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(receipt_id): Path<Uuid>,
) -> Result<Json<ApiResponse<EmptyData>>, AppError> {
    receipt_service::delete_receipt(&state.pool, authenticated.id, receipt_id).await?;

    Ok(Json(ApiResponse::success("Receipt deleted.", EmptyData {})))
}

#[utoipa::path(
    get,
    path = "/api/v1/receipts/{receipt_id}/download",
    params(("receipt_id" = Uuid, Path, description = "Receipt identifier")),
    responses(
        (status = 200, description = "Receipt file downloaded", body = Vec<u8>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Receipt belongs to another user"),
        (status = 404, description = "Receipt not found"),
        (status = 422, description = "Receipt file not found")
    ),
    security(("sessionCookie" = []))
)]
/// Downloads the original receipt file (image/PDF).
pub async fn download_receipt(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(receipt_id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError> {
    let (file_data, filename, mime_type) =
        receipt_service::get_receipt_file(&state.pool, authenticated.id, receipt_id).await?;

    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("attachment; filename=\"{}\"", filename)).unwrap(),
    );
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&mime_type).unwrap(),
    );

    Ok((StatusCode::OK, headers, file_data).into_response())
}

#[utoipa::path(
    get,
    path = "/api/v1/receipts/form-options",
    responses(
        (status = 200, description = "Budgets, categories and merchants for the receipt review form", body = ApiResponse<ReceiptFormOptionsData>),
        (status = 401, description = "Authentication required")
    ),
    security(("sessionCookie" = []))
)]
/// Supplies the budgets, categories, and merchants that populate the receipt review form.
pub async fn receipt_form_options(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
) -> Result<Json<ApiResponse<ReceiptFormOptionsData>>, AppError> {
    let data = receipt_service::receipt_form_options(&state.pool, authenticated.id).await?;
    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        data,
    )))
}

#[utoipa::path(
    post,
    path = "/api/v1/receipts/{receipt_id}/process",
    params(("receipt_id" = Uuid, Path, description = "Receipt identifier")),
    responses(
        (status = 200, description = "OCR processing started", body = ApiResponse<EmptyData>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Receipt belongs to another user"),
        (status = 404, description = "Receipt not found")
    ),
    security(("sessionCookie" = []))
)]
/// (Re-)triggers OCR processing for a receipt. Used by the "Try again" action.
pub async fn process_receipt(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(receipt_id): Path<Uuid>,
) -> Result<Json<ApiResponse<EmptyData>>, AppError> {
    receipt_service::process_receipt(&state.pool, authenticated.id, receipt_id).await?;
    Ok(Json(ApiResponse::success(
        "OCR processing started.",
        EmptyData {},
    )))
}

#[utoipa::path(
    get,
    path = "/api/v1/receipts/{receipt_id}/preview",
    params(("receipt_id" = Uuid, Path, description = "Receipt identifier")),
    responses(
        (status = 200, description = "Receipt file previewed inline", body = Vec<u8>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Receipt belongs to another user"),
        (status = 404, description = "Receipt not found"),
        (status = 422, description = "Receipt file not found")
    ),
    security(("sessionCookie" = []))
)]
/// Serves the original receipt file inline for preview in the review screen.
pub async fn preview_receipt(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(receipt_id): Path<Uuid>,
) -> Result<impl IntoResponse, AppError> {
    let (file_data, _filename, mime_type) =
        receipt_service::get_receipt_file(&state.pool, authenticated.id, receipt_id).await?;

    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&mime_type).unwrap(),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("inline; filename=\"{}\"", receipt_id)).unwrap(),
    );

    Ok((StatusCode::OK, headers, file_data).into_response())
}
