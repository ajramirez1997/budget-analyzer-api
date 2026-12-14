use axum::{
    Extension, Json,
    extract::{Path, Query, State},
    http::StatusCode,
};
use serde::Deserialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    dto::{
        ValidatedJson,
        auth::{
            AdminUserCreateData, AdminUserCreateRequest, AdminUserListResponse,
            AdminUserStatusRequest, AdminUserUpdateData, AdminUserUpdateRequest,
            AdminUsersPagination, ApiResponse, UserResponse,
        },
    },
    errors::{AppError, ErrorResponse},
    models::user::{AuthenticatedUser, User},
    services::{admin_user_service, auth_service, authorization},
    state::AppState,
};

#[derive(serde::Serialize, ToSchema)]
pub struct EmptyData {}

const DEFAULT_PAGE_SIZE: u32 = 25;
const MAX_PAGE_SIZE: u32 = 100;

#[derive(Debug, Deserialize)]
pub struct AdminUsersQuery {
    #[serde(default = "default_page")]
    page: u32,
    #[serde(default = "default_page_size")]
    page_size: u32,
}

/// Default first page number for admin user queries.
fn default_page() -> u32 {
    1
}

/// Default page size for admin user queries.
fn default_page_size() -> u32 {
    DEFAULT_PAGE_SIZE
}

/// Lists every user with pagination; returns one page plus pagination metadata.
#[utoipa::path(
    get,
    path = "/api/v1/admin/users",
    params(
        ("page" = Option<u32>, Query, description = "1-based page number", minimum = 1),
        ("page_size" = Option<u32>, Query, description = "Number of users per page (1-100)", minimum = 1, maximum = 100)
    ),
    responses(
        (status = 200, description = "Paginated users available to administrators; pagination details are in meta", body = AdminUserListResponse),
        (status = 422, description = "Invalid pagination parameters", body = ErrorResponse),
        (status = 403, description = "Permission denied")
    ),
    security(("sessionCookie" = []))
)]
pub async fn list_users(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Query(query): Query<AdminUsersQuery>,
) -> Result<Json<AdminUserListResponse>, AppError> {
    authorization::require_permission(&state.pool, &authenticated.role, "users:read").await?;
    validate_pagination(&query)?;
    let offset = (i64::from(query.page) - 1) * i64::from(query.page_size);
    let (users, total_items) = crate::repositories::user_repository::list_users_page(
        &state.pool,
        i64::from(query.page_size),
        offset,
    )
    .await?;
    let users = users
        .iter()
        .map(user_response)
        .collect::<Result<Vec<_>, _>>()?;
    let total_pages = if total_items == 0 {
        0
    } else {
        1 + (total_items - 1) / i64::from(query.page_size)
    };
    Ok(Json(AdminUserListResponse {
        success: true,
        message: "Users retrieved",
        data: users,
        meta: AdminUsersPagination {
            page: query.page,
            page_size: query.page_size,
            total_items,
            total_pages,
        },
    }))
}

/// Checks that `page` and `page_size` fall within their allowed bounds.
fn validate_pagination(query: &AdminUsersQuery) -> Result<(), AppError> {
    let mut errors = std::collections::BTreeMap::new();
    if query.page == 0 {
        errors.insert("page".to_owned(), vec!["Must be greater than 0".to_owned()]);
    }
    if query.page_size == 0 || query.page_size > MAX_PAGE_SIZE {
        errors.insert(
            "page_size".to_owned(),
            vec![format!("Must be between 1 and {MAX_PAGE_SIZE}")],
        );
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(AppError::Validation(errors))
    }
}

/// Fetches a single user by identifier.
#[utoipa::path(
    get,
    path = "/api/v1/admin/users/{user_id}",
    params(("user_id" = Uuid, Path, description = "User identifier")),
    responses(
        (status = 200, description = "User details", body = ApiResponse<UserResponse>),
        (status = 403, description = "Permission denied"),
        (status = 404, description = "User not found")
    ),
    security(("sessionCookie" = []))
)]
pub async fn get_user(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(user_id): Path<Uuid>,
) -> Result<Json<ApiResponse<UserResponse>>, AppError> {
    authorization::require_permission(&state.pool, &authenticated.role, "users:read").await?;
    let user = crate::repositories::user_repository::find_by_id(&state.pool, user_id)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(Json(ApiResponse::success(
        "User retrieved",
        user_response(&user)?,
    )))
}

/// Creates a new user account and attempts to send a setup email.
#[utoipa::path(
    post,
    path = "/api/v1/admin/users",
    request_body = AdminUserCreateRequest,
    responses(
        (status = 201, description = "User created and setup email attempted", body = ApiResponse<AdminUserCreateData>),
        (status = 403, description = "Permission denied"),
        (status = 409, description = "Email already registered"),
        (status = 422, description = "Request validation failed", body = ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
pub async fn create_user(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    ValidatedJson(payload): ValidatedJson<AdminUserCreateRequest>,
) -> Result<(StatusCode, Json<ApiResponse<AdminUserCreateData>>), AppError> {
    authorization::require_permission(&state.pool, &authenticated.role, "users:write").await?;
    let (user, setup_email_sent) = admin_user_service::create_user(
        &state.pool,
        &state.settings,
        &payload.name,
        &payload.email,
        &payload.role,
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(ApiResponse::success(
            "User created",
            AdminUserCreateData {
                user: user_response(&user)?,
                setup_email_sent,
            },
        )),
    ))
}

/// Updates a user's name, email, or role.
#[utoipa::path(
    patch,
    path = "/api/v1/admin/users/{user_id}",
    params(("user_id" = Uuid, Path, description = "User identifier")),
    request_body = AdminUserUpdateRequest,
    responses(
        (status = 200, description = "User updated", body = ApiResponse<AdminUserUpdateData>),
        (status = 403, description = "Permission denied"),
        (status = 404, description = "User not found"),
        (status = 409, description = "Email already registered"),
        (status = 422, description = "Request validation failed", body = ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
pub async fn update_user(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(user_id): Path<Uuid>,
    ValidatedJson(payload): ValidatedJson<AdminUserUpdateRequest>,
) -> Result<Json<ApiResponse<AdminUserUpdateData>>, AppError> {
    authorization::require_permission(&state.pool, &authenticated.role, "users:write").await?;
    let (user, verification_email_sent) = admin_user_service::update_user(
        &state.pool,
        &state.settings,
        authenticated.id,
        user_id,
        &payload.name,
        &payload.email,
        &payload.role,
    )
    .await?
    .ok_or(AppError::NotFound)?;
    Ok(Json(ApiResponse::success(
        "User updated",
        AdminUserUpdateData {
            user: user_response(&user)?,
            verification_email_sent,
        },
    )))
}

/// Activates or deactivates a user account.
#[utoipa::path(
    patch,
    path = "/api/v1/admin/users/{user_id}/status",
    params(("user_id" = Uuid, Path, description = "User identifier")),
    request_body = AdminUserStatusRequest,
    responses(
        (status = 200, description = "User account status updated", body = ApiResponse<UserResponse>),
        (status = 403, description = "Permission denied; cannot deactivate yourself or the last active administrator"),
        (status = 404, description = "User not found")
    ),
    security(("sessionCookie" = []))
)]
pub async fn set_user_status(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(user_id): Path<Uuid>,
    Json(payload): Json<AdminUserStatusRequest>,
) -> Result<Json<ApiResponse<UserResponse>>, AppError> {
    authorization::require_permission(&state.pool, &authenticated.role, "users:write").await?;
    let user = admin_user_service::set_user_active(
        &state.pool,
        user_id,
        authenticated.id,
        payload.is_active,
    )
    .await?
    .ok_or(AppError::NotFound)?;
    let message = if payload.is_active {
        "User activated"
    } else {
        "User deactivated"
    };
    Ok(Json(ApiResponse::success(message, user_response(&user)?)))
}

/// Permanently deletes a user account.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/users/{user_id}",
    params(("user_id" = Uuid, Path, description = "User identifier")),
    responses(
        (status = 200, description = "User deleted", body = ApiResponse<EmptyData>),
        (status = 403, description = "Permission denied; administrators cannot delete themselves or the last administrator"),
        (status = 404, description = "User not found")
    ),
    security(("sessionCookie" = []))
)]
pub async fn delete_user(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(user_id): Path<Uuid>,
) -> Result<Json<ApiResponse<EmptyData>>, AppError> {
    authorization::require_permission(&state.pool, &authenticated.role, "users:write").await?;
    if !admin_user_service::delete_user(&state.pool, user_id, authenticated.id).await? {
        return Err(AppError::NotFound);
    }
    Ok(Json(ApiResponse::success("User deleted", EmptyData {})))
}

/// Restores a pending-deletion account within its grace period, reactivating
/// it with its original email (refused if that email was re-registered).
#[utoipa::path(
    post,
    path = "/api/v1/admin/users/{user_id}/restore",
    params(("user_id" = Uuid, Path, description = "User identifier")),
    responses(
        (status = 200, description = "Account restored with its original email", body = ApiResponse<UserResponse>),
        (status = 403, description = "Permission denied"),
        (status = 404, description = "User not found"),
        (status = 422, description = "Account is not pending deletion or its original email is now in use", body = ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
pub async fn restore_user(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(user_id): Path<Uuid>,
) -> Result<Json<ApiResponse<UserResponse>>, AppError> {
    authorization::require_permission(&state.pool, &authenticated.role, "users:write").await?;
    let user =
        auth_service::restore_deleted_account(&state.pool, authenticated.id, user_id).await?;
    Ok(Json(ApiResponse::success(
        "User restored",
        user_response(&user)?,
    )))
}

/// Immediately and permanently deletes a pending-deletion account instead of
/// waiting for the scheduled purge. Receipt files on disk (object storage) are
/// NOT removed; only the database rows are.
#[utoipa::path(
    delete,
    path = "/api/v1/admin/users/{user_id}/purge",
    params(("user_id" = Uuid, Path, description = "User identifier")),
    responses(
        (status = 200, description = "User purged", body = ApiResponse<EmptyData>),
        (status = 403, description = "Permission denied; administrators cannot purge themselves or the last administrator"),
        (status = 404, description = "User not found")
    ),
    security(("sessionCookie" = []))
)]
pub async fn purge_user(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    Path(user_id): Path<Uuid>,
) -> Result<Json<ApiResponse<EmptyData>>, AppError> {
    authorization::require_permission(&state.pool, &authenticated.role, "users:write").await?;
    // Reuses the admin delete path so its guards (no self-purge, no purging
    // the last active administrator) hold. Receipt files on disk are not touched.
    if !admin_user_service::delete_user(&state.pool, user_id, authenticated.id).await? {
        return Err(AppError::NotFound);
    }
    Ok(Json(ApiResponse::success("User purged", EmptyData {})))
}

/// Maps a database user to its API response, formatting `created_at` as RFC 3339.
fn user_response(user: &User) -> Result<UserResponse, AppError> {
    let created_at = user
        .created_at
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|error| {
            tracing::error!(error = %error, "failed to format user creation timestamp");
            AppError::Internal
        })?;
    Ok(UserResponse {
        id: user.id,
        name: user.name.clone(),
        email: user.email.clone(),
        role: user.role.clone(),
        is_active: user.is_active,
        share_prices: user.share_prices,
        email_verified: user.email_verified_at.is_some(),
        created_at,
    })
}
