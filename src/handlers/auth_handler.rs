use axum::{
    Extension, Json,
    extract::State,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use utoipa::ToSchema;

use crate::{
    dto::{
        ValidatedJson,
        auth::{
            ApiResponse, ChangePasswordRequest, EmailVerificationConfirmRequest, LoginRequest,
            PasswordResetConfirmRequest, PasswordResetRequest, ProfileUpdateData,
            ProfileUpdateRequest, RegisterRequest, UserResponse,
        },
    },
    errors::{AppError, ErrorResponse},
    middleware::authentication::session_cookie_name,
    models::user::{AuthenticatedUser, User},
    services::auth_service::SESSION_TTL,
    services::{auth_service, authorization, email_service, token_service},
    state::AppState,
};

#[derive(Serialize, ToSchema)]
pub struct LoginData {
    user: UserResponse,
    csrf_token: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    verification_email_sent: Option<bool>,
}

#[derive(Serialize, ToSchema)]
pub struct CurrentSessionData {
    user: UserResponse,
    csrf_token: String,
}

/// Shared empty success payload, re-exported so existing `auth_handler::EmptyData`
/// paths keep resolving after the local duplicate was unified with `dto::common`.
pub use crate::dto::common::EmptyData;

#[derive(Serialize, ToSchema)]
pub struct VerificationRequestData {
    sent: bool,
}

/// Creates a new account, issues a session cookie, and attempts a verification email.
#[utoipa::path(
    post,
    path = "/api/v1/auth/register",
    request_body = RegisterRequest,
    responses(
        (status = 201, description = "Account created and session issued", body = ApiResponse<LoginData>),
        (status = 409, description = "Email already registered"),
        (status = 422, description = "Request validation failed", body = ErrorResponse)
    )
)]
pub async fn register(
    State(state): State<AppState>,
    ValidatedJson(payload): ValidatedJson<RegisterRequest>,
) -> Result<Response, AppError> {
    let session = auth_service::register(
        &state.pool,
        &payload.name,
        &payload.email,
        &payload.password,
    )
    .await?;
    let verification_email_sent = if session.user.email_verified_at.is_none()
        && state.settings.smtp.is_some()
    {
        let token = token_service::issue(
            &state.pool,
            &session.user.email,
            token_service::TokenPurpose::EmailVerification,
        )
        .await?;
        if let Some(token) = token {
            match email_service::send_email_verification(
                &state.settings,
                &session.user.email,
                &token,
            )
            .await
            {
                Ok(()) => true,
                Err(error) => {
                    tracing::warn!(error = %error, "account created but verification email could not be sent");
                    false
                }
            }
        } else {
            false
        }
    } else {
        false
    };
    let cookie = session_cookie(
        session.session_id,
        state.settings.environment.is_production(),
        false,
    )?;
    let body = ApiResponse::success(
        "Account created",
        LoginData {
            user: user_response(&session.user)?,
            csrf_token: session.csrf_token,
            verification_email_sent: Some(verification_email_sent),
        },
    );
    Ok((
        StatusCode::CREATED,
        [(header::SET_COOKIE, cookie)],
        Json(body),
    )
        .into_response())
}

/// Verifies credentials and issues a session cookie with a CSRF token.
#[utoipa::path(
    post,
    path = "/api/v1/auth/login",
    request_body = LoginRequest,
    responses(
        (status = 200, description = "Authenticated session issued", body = ApiResponse<LoginData>),
        (status = 401, description = "Invalid credentials"),
        (status = 422, description = "Request validation failed", body = ErrorResponse)
    )
)]
pub async fn login(
    State(state): State<AppState>,
    ValidatedJson(payload): ValidatedJson<LoginRequest>,
) -> Result<Response, AppError> {
    let session = auth_service::login(&state.pool, &payload.email, &payload.password).await?;
    let cookie = session_cookie(
        session.session_id,
        state.settings.environment.is_production(),
        false,
    )?;
    let body = ApiResponse::success(
        "Authenticated",
        LoginData {
            user: user_response(&session.user)?,
            csrf_token: session.csrf_token,
            verification_email_sent: None,
        },
    );
    Ok((StatusCode::OK, [(header::SET_COOKIE, cookie)], Json(body)).into_response())
}

/// Returns the authenticated user's profile and current CSRF token.
#[utoipa::path(
    get,
    path = "/api/v1/auth/me",
    responses((status = 200, description = "Current authenticated user and CSRF token", body = ApiResponse<CurrentSessionData>))
)]
pub async fn current_user(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
) -> Result<Json<ApiResponse<CurrentSessionData>>, AppError> {
    let user = auth_service::current_user(&state.pool, &authenticated).await?;
    Ok(Json(ApiResponse::success(
        "Request completed successfully",
        CurrentSessionData {
            user: user_response(&user)?,
            csrf_token: authenticated.csrf_token,
        },
    )))
}

/// Updates the authenticated user's name or email, re-verifying a changed email.
#[utoipa::path(
    patch,
    path = "/api/v1/auth/me",
    request_body = ProfileUpdateRequest,
    responses(
        (status = 200, description = "Profile updated", body = ApiResponse<ProfileUpdateData>),
        (status = 409, description = "Email address already in use"),
        (status = 422, description = "Request validation failed", body = ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
pub async fn update_profile(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    ValidatedJson(payload): ValidatedJson<ProfileUpdateRequest>,
) -> Result<Json<ApiResponse<ProfileUpdateData>>, AppError> {
    let (user, email_changed) = auth_service::update_profile(
        &state.pool,
        &authenticated,
        &payload.name,
        &payload.email,
        payload.share_prices,
    )
    .await?
    .ok_or(AppError::Unauthenticated)?;

    let verification_email_sent = if email_changed && state.settings.smtp.is_some() {
        let token = token_service::issue(
            &state.pool,
            &user.email,
            token_service::TokenPurpose::EmailVerification,
        )
        .await?;
        if let Some(token) = token {
            match email_service::send_email_verification(&state.settings, &user.email, &token).await
            {
                Ok(()) => true,
                Err(error) => {
                    tracing::warn!(error = %error, "profile updated but verification email could not be sent");
                    false
                }
            }
        } else {
            false
        }
    } else {
        false
    };

    Ok(Json(ApiResponse::success(
        "Profile updated",
        ProfileUpdateData {
            user: user_response(&user)?,
            verification_email_sent,
        },
    )))
}

/// Marks the authenticated account as pending deletion: the account locks
/// immediately (every session is revoked), the email is freed for fresh
/// registration, and all data is retained for the 60-day grace period until
/// an admin restores it or the scheduled purge removes it.
#[utoipa::path(
    delete,
    path = "/api/v1/auth/me",
    responses(
        (status = 200, description = "Account scheduled for deletion; all sessions revoked", body = ApiResponse<EmptyData>),
        (status = 401, description = "Authentication required"),
        (status = 422, description = "Account is already deleted", body = ErrorResponse)
    ),
    security(("sessionCookie" = []))
)]
pub async fn delete_own_account(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
) -> Result<Json<ApiResponse<EmptyData>>, AppError> {
    auth_service::delete_own_account(&state.pool, authenticated.id).await?;
    Ok(Json(ApiResponse::success(
        "Account scheduled for deletion",
        EmptyData {},
    )))
}

/// Revokes the current session and clears the session cookie.
#[utoipa::path(
    post,
    path = "/api/v1/auth/logout",
    responses((status = 200, description = "Session revoked", body = ApiResponse<EmptyData>))
)]
pub async fn logout(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
) -> Result<Response, AppError> {
    auth_service::revoke_session(&state.pool, authenticated.session_id).await?;
    let cookie = clear_session_cookie(state.settings.environment.is_production())?;
    let body = ApiResponse::success("Signed out", EmptyData {});
    Ok((StatusCode::OK, [(header::SET_COOKIE, cookie)], Json(body)).into_response())
}

/// Changes the password and revokes every other active session.
#[utoipa::path(
    post,
    path = "/api/v1/auth/password/change",
    request_body = ChangePasswordRequest,
    responses(
        (status = 200, description = "Password changed; other sessions revoked", body = ApiResponse<LoginData>),
        (status = 401, description = "Current password is incorrect"),
        (status = 422, description = "Request validation failed", body = ErrorResponse)
    )
)]
pub async fn change_password(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
    ValidatedJson(payload): ValidatedJson<ChangePasswordRequest>,
) -> Result<Response, AppError> {
    let session = auth_service::change_password(
        &state.pool,
        &authenticated,
        &payload.current_password,
        &payload.new_password,
    )
    .await?;
    let cookie = session_cookie(
        session.session_id,
        state.settings.environment.is_production(),
        false,
    )?;
    let body = ApiResponse::success(
        "Password changed",
        LoginData {
            user: user_response(&session.user)?,
            csrf_token: session.csrf_token,
            verification_email_sent: None,
        },
    );
    Ok((StatusCode::OK, [(header::SET_COOKIE, cookie)], Json(body)).into_response())
}

/// Resets the password with an emailed token and revokes active sessions.
#[utoipa::path(
    post,
    path = "/api/v1/auth/password-reset/confirm",
    request_body = PasswordResetConfirmRequest,
    responses(
        (status = 200, description = "Password reset; active sessions revoked", body = ApiResponse<EmptyData>),
        (status = 401, description = "Reset token is invalid or expired"),
        (status = 422, description = "Request validation failed", body = ErrorResponse)
    )
)]
pub async fn confirm_password_reset(
    State(state): State<AppState>,
    ValidatedJson(payload): ValidatedJson<PasswordResetConfirmRequest>,
) -> Result<Json<ApiResponse<EmptyData>>, AppError> {
    token_service::consume_password_reset(&state.pool, &payload.token, &payload.new_password)
        .await?;
    Ok(Json(ApiResponse::success("Password reset", EmptyData {})))
}

/// Accepts a reset request and emails a token without revealing whether the account exists.
#[utoipa::path(
    post,
    path = "/api/v1/auth/password-reset/request",
    request_body = PasswordResetRequest,
    responses(
        (status = 202, description = "Password reset request accepted", body = ApiResponse<EmptyData>),
        (status = 422, description = "Request validation failed", body = ErrorResponse),
        (status = 503, description = "Email delivery is unavailable")
    )
)]
pub async fn request_password_reset(
    State(state): State<AppState>,
    ValidatedJson(payload): ValidatedJson<PasswordResetRequest>,
) -> Result<(StatusCode, Json<ApiResponse<EmptyData>>), AppError> {
    if state.settings.smtp.is_none() {
        return Err(AppError::ServiceUnavailable);
    }

    if let Some(token) = token_service::issue(
        &state.pool,
        &payload.email,
        token_service::TokenPurpose::PasswordReset,
    )
    .await?
    {
        let settings = state.settings.clone();
        let email = payload.email.trim().to_ascii_lowercase();
        tokio::spawn(async move {
            if let Err(error) = email_service::send_password_reset(&settings, &email, &token).await
            {
                tracing::warn!(error = %error, "password reset email could not be sent");
            }
        });
    }

    Ok((
        StatusCode::ACCEPTED,
        Json(ApiResponse::success(
            "If an account exists, a password reset email will be sent",
            EmptyData {},
        )),
    ))
}

/// Marks an email address as verified using the emailed token.
#[utoipa::path(
    post,
    path = "/api/v1/auth/email-verification/confirm",
    request_body = EmailVerificationConfirmRequest,
    responses(
        (status = 200, description = "Email address verified", body = ApiResponse<EmptyData>),
        (status = 401, description = "Verification token is invalid or expired"),
        (status = 422, description = "Request validation failed", body = ErrorResponse)
    )
)]
pub async fn confirm_email_verification(
    State(state): State<AppState>,
    ValidatedJson(payload): ValidatedJson<EmailVerificationConfirmRequest>,
) -> Result<Json<ApiResponse<EmptyData>>, AppError> {
    token_service::consume_email_verification(&state.pool, &payload.token).await?;
    Ok(Json(ApiResponse::success(
        "Email address verified",
        EmptyData {},
    )))
}

/// Sends a verification email to the authenticated user's unverified address.
#[utoipa::path(
    post,
    path = "/api/v1/auth/email-verification/request",
    responses(
        (status = 200, description = "Verification request completed", body = ApiResponse<VerificationRequestData>),
        (status = 401, description = "Authentication required"),
        (status = 503, description = "Email delivery is unavailable")
    ),
    security(("sessionCookie" = []))
)]
pub async fn request_email_verification(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
) -> Result<Json<ApiResponse<VerificationRequestData>>, AppError> {
    let user = auth_service::current_user(&state.pool, &authenticated).await?;
    if user.email_verified_at.is_some() {
        return Ok(Json(ApiResponse::success(
            "Email already verified",
            VerificationRequestData { sent: false },
        )));
    }
    if state.settings.smtp.is_none() {
        return Err(AppError::ServiceUnavailable);
    }

    let Some(token) = token_service::issue(
        &state.pool,
        &user.email,
        token_service::TokenPurpose::EmailVerification,
    )
    .await?
    else {
        return Err(AppError::Unauthenticated);
    };
    email_service::send_email_verification(&state.settings, &user.email, &token).await?;

    Ok(Json(ApiResponse::success(
        "Verification email sent",
        VerificationRequestData { sent: true },
    )))
}

/// Confirms the caller holds an administrator role.
#[utoipa::path(
    get,
    path = "/api/v1/admin/ping",
    responses(
        (status = 200, description = "Administrator access confirmed", body = ApiResponse<EmptyData>),
        (status = 403, description = "Administrator role required")
    )
)]
pub async fn admin_ping(
    State(state): State<AppState>,
    Extension(authenticated): Extension<AuthenticatedUser>,
) -> Result<Json<ApiResponse<EmptyData>>, AppError> {
    authorization::require_permission(&state.pool, &authenticated.role, "users:read").await?;
    Ok(Json(ApiResponse::success(
        "Administrator access confirmed",
        EmptyData {},
    )))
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

/// Builds the `Set-Cookie` header value for a session; with `clear`, it sets `Max-Age=0`.
///
/// The cookie's `Max-Age` mirrors `SESSION_TTL`, so the browser drops the
/// session at the same moment the database row expires.
fn session_cookie(
    session_id: uuid::Uuid,
    secure: bool,
    clear: bool,
) -> Result<HeaderValue, AppError> {
    let name = session_cookie_name(secure);
    let secure_attribute = if secure { "; Secure" } else { "" };
    let age = if clear {
        0
    } else {
        SESSION_TTL.whole_seconds()
    };
    HeaderValue::from_str(&format!(
        "{name}={session_id}; Path=/; HttpOnly; SameSite=Lax; Max-Age={age}{secure_attribute}"
    ))
    .map_err(|_| AppError::Internal)
}

/// Builds a `Set-Cookie` header that expires the session cookie immediately.
fn clear_session_cookie(secure: bool) -> Result<HeaderValue, AppError> {
    session_cookie(uuid::Uuid::nil(), secure, true)
}
