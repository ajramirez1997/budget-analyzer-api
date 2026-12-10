use axum::{
    extract::{ConnectInfo, Request, State},
    middleware::Next,
    response::{IntoResponse, Response},
};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use crate::{errors::AppError, state::AppState};

/// Rate-limits authentication and other sensitive requests per client IP.
///
/// Applied to the public auth routes (register, login, password reset,
/// email confirmation) and to the authenticated API routes. The limiter is
/// keyed on the remote address from `ConnectInfo` and falls back to the
/// loopback address when the connection info is unavailable, so requests
/// without socket metadata are never wrongly throttled. Exceeding the
/// configured per-minute budget returns `429 Too Many Requests`.
pub async fn limit_authentication(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let ip = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(address)| address.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));

    if state.auth_rate_limiter.check_key(&ip).is_err() {
        return AppError::RateLimited.into_response();
    }

    next.run(request).await
}
