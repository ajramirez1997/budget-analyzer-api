use axum::{
    extract::{Request, State},
    middleware::Next,
    response::{IntoResponse, Response},
};
use uuid::Uuid;

use crate::{errors::AppError, repositories::user_repository, state::AppState};

/// Authenticates the request via the `api_session` cookie and enforces CSRF.
///
/// Resolves the session UUID from the cookie, loads the active session joined
/// with its (active) user, and rejects anything else with `401`. For
/// state-changing methods (POST/PUT/PATCH/DELETE) the `X-CSRF-Token` header
/// must equal the session's stored CSRF token, otherwise the request is
/// rejected with `403`. The resolved user is inserted into request extensions
/// for the handlers to extract.
pub async fn authenticate(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let cookie_name = session_cookie_name(state.settings.environment.is_production());
    let session_id = request
        .headers()
        .get(axum::http::header::COOKIE)
        .and_then(|header| header.to_str().ok())
        .and_then(|cookies| cookie_value(cookies, cookie_name))
        .and_then(|value| Uuid::parse_str(value).ok());

    let Some(session_id) = session_id else {
        return AppError::Unauthenticated.into_response();
    };
    let authenticated = match user_repository::find_active_session(&state.pool, session_id).await {
        Ok(Some(user)) => user,
        Ok(None) => return AppError::Unauthenticated.into_response(),
        Err(error) => return error.into_response(),
    };

    if matches!(
        *request.method(),
        axum::http::Method::POST
            | axum::http::Method::PUT
            | axum::http::Method::PATCH
            | axum::http::Method::DELETE
    ) {
        let supplied_token = request
            .headers()
            .get("x-csrf-token")
            .and_then(|header| header.to_str().ok());
        if supplied_token != Some(authenticated.csrf_token.as_str()) {
            return AppError::Forbidden.into_response();
        }
    }

    request.extensions_mut().insert(authenticated);
    next.run(request).await
}

/// Returns the session cookie name for the environment.
///
/// Production uses the `__Host-` prefixed name (which browsers refuse to send
/// over insecure transports or from subdomains); every other environment uses
/// the plain `api_session` name.
pub fn session_cookie_name(secure: bool) -> &'static str {
    if secure {
        "__Host-api_session"
    } else {
        "api_session"
    }
}

/// Extracts a single cookie's value from a raw `Cookie` header string.
///
/// Splits on `;`, trims whitespace, and matches the exact cookie name,
/// returning the first match.
pub fn cookie_value<'a>(cookies: &'a str, name: &str) -> Option<&'a str> {
    cookies.split(';').find_map(|cookie| {
        let (key, value) = cookie.trim().split_once('=')?;
        (key == name).then_some(value)
    })
}
