use axum::{
    extract::{Request, State},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::{errors::AppError, state::AppState};

/// Rejects requests that carry a cross-origin `Origin` header.
///
/// Browsers send `Origin` on cross-site and credentialed requests; if present
/// it must exactly match one of the configured CORS origins, otherwise the
/// request is rejected with `403`. Requests without an `Origin` header
/// (same-origin navigation, server-to-server calls) pass through, which keeps
/// non-browser clients working while blocking CSRF-style cross-site posts.
pub async fn verify_origin(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let origin = request.headers().get(axum::http::header::ORIGIN);
    if let Some(origin) = origin
        && !state.settings.cors_origins.contains(origin)
    {
        return AppError::Forbidden.into_response();
    }

    next.run(request).await
}
