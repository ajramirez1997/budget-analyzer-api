use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
};
use uuid::Uuid;

use crate::{
    dto::{
        ValidatedJson,
        auth::ApiResponse,
        budget::{
            CategoryCreateRequest, CategoryDeleteData, CategoryIconsData, CategoryResponse,
            CategoryUpdateRequest,
        },
        validation::CATEGORY_ICONS,
    },
    errors::AppError,
    models::user::AuthenticatedUser,
    services::category_service,
    state::AppState,
};

#[utoipa::path(
    get,
    path = "/api/v1/category-icons",
    responses(
        (status = 200, description = "Curated icon catalog for categories", body = ApiResponse<CategoryIconsData>),
        (status = 401, description = "Authentication required")
    ),
    security(("sessionCookie" = []))
)]
/// Serves the curated category icon catalog the picker renders and category
/// validation accepts, so both sides agree on one server-defined list.
pub async fn list_icons() -> Json<ApiResponse<CategoryIconsData>> {
    Json(ApiResponse::success(
        "Request completed successfully",
        CategoryIconsData {
            icons: CATEGORY_ICONS.to_vec(),
        },
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/categories",
    responses(
        (status = 200, description = "Categories owned by the authenticated user", body = ApiResponse<Vec<CategoryResponse>>),
        (status = 401, description = "Authentication required")
    ),
    security(("sessionCookie" = []))
)]
/// Lists all categories owned by the authenticated user.
pub async fn list_categories(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
) -> Result<Json<ApiResponse<Vec<CategoryResponse>>>, AppError> {
    let categories = category_service::list(&state.pool, authenticated.id).await?;
    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        categories,
    )))
}

#[utoipa::path(
    post,
    path = "/api/v1/categories",
    request_body = CategoryCreateRequest,
    responses(
        (status = 201, description = "Category created", body = ApiResponse<CategoryResponse>),
        (status = 401, description = "Authentication required"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Creates a new category for the authenticated user.
pub async fn create_category(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    ValidatedJson(payload): ValidatedJson<CategoryCreateRequest>,
) -> Result<(StatusCode, Json<ApiResponse<CategoryResponse>>), AppError> {
    let category = category_service::create(&state.pool, authenticated.id, &payload).await?;
    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::success("Category created.", category)),
    ))
}

#[utoipa::path(
    patch,
    path = "/api/v1/categories/{category_id}",
    params(("category_id" = Uuid, Path, description = "Category identifier")),
    request_body = CategoryUpdateRequest,
    responses(
        (status = 200, description = "Category updated", body = ApiResponse<CategoryResponse>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Category belongs to another user"),
        (status = 404, description = "Category not found"),
        (status = 422, description = "Validation failed", body = crate::errors::ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
/// Updates a category owned by the caller.
pub async fn update_category(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(category_id): Path<Uuid>,
    ValidatedJson(payload): ValidatedJson<CategoryUpdateRequest>,
) -> Result<Json<ApiResponse<CategoryResponse>>, AppError> {
    let category =
        category_service::update(&state.pool, authenticated.id, category_id, &payload).await?;
    Ok(Json(ApiResponse::success("Category updated.", category)))
}

#[utoipa::path(
    delete,
    path = "/api/v1/categories/{category_id}",
    params(("category_id" = Uuid, Path, description = "Category identifier")),
    responses(
        (status = 200, description = "Category deleted or archived", body = ApiResponse<CategoryDeleteData>),
        (status = 401, description = "Authentication required"),
        (status = 403, description = "Category belongs to another user"),
        (status = 404, description = "Category not found")
    ),
    security(("sessionCookie" = []))
)]
/// Deletes a category, archiving it instead when transactions still reference it.
pub async fn delete_category(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(category_id): Path<Uuid>,
) -> Result<Json<ApiResponse<CategoryDeleteData>>, AppError> {
    let result = category_service::delete(&state.pool, authenticated.id, category_id).await?;
    let message = if result.archived {
        "Category archived."
    } else {
        "Category deleted."
    };
    Ok(Json(ApiResponse::success(message, result)))
}
