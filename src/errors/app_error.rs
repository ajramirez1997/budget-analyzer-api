use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use std::collections::BTreeMap;
use thiserror::Error;
use utoipa::ToSchema;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("request validation failed")]
    Validation(BTreeMap<String, Vec<String>>),
    #[error("authentication required")]
    Unauthenticated,
    #[error("access denied")]
    Forbidden,
    #[error("resource not found")]
    NotFound,
    #[error("resource conflict")]
    Conflict,
    #[error("rate limit exceeded")]
    RateLimited,
    #[error("request body too large")]
    PayloadTooLarge,
    #[error("service temporarily unavailable")]
    ServiceUnavailable,
    #[error("database operation failed")]
    Database(#[from] sqlx::Error),
    #[error("internal operation failed")]
    Internal,
}

/// Client-facing error envelope; `errors` holds per-field messages.
#[derive(Serialize, ToSchema)]
pub struct ErrorResponse {
    pub success: bool,
    pub message: &'static str,
    pub errors: BTreeMap<String, Vec<String>>,
}

impl IntoResponse for AppError {
    /// Converts a typed application error into a sanitized HTTP response.
    ///
    /// Maps each variant to a status code and a generic client-facing message:
    /// validation failures return `422` with the per-field error map, while
    /// database and internal failures are logged server-side and reduced to
    /// `500` with a generic message so SQL details and stack traces never
    /// reach the client. Unique-constraint violations surface as `409`.
    fn into_response(self) -> Response {
        let status = match &self {
            Self::Validation(_) => StatusCode::UNPROCESSABLE_ENTITY,
            Self::Unauthenticated => StatusCode::UNAUTHORIZED,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::NotFound => StatusCode::NOT_FOUND,
            Self::Conflict => StatusCode::CONFLICT,
            Self::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            Self::PayloadTooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Self::ServiceUnavailable => StatusCode::SERVICE_UNAVAILABLE,
            Self::Database(error) => {
                if let sqlx::Error::Database(database_error) = error
                    && database_error.is_unique_violation()
                {
                    return error_response(
                        StatusCode::CONFLICT,
                        "Resource already exists",
                        BTreeMap::new(),
                    );
                }
                tracing::error!(error = %error, "database operation failed");
                StatusCode::INTERNAL_SERVER_ERROR
            }
            Self::Internal => {
                tracing::error!("internal application error");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        };
        let (message, errors) = match self {
            Self::Validation(errors) => ("Validation failed", errors),
            Self::Unauthenticated => ("Authentication required", BTreeMap::new()),
            Self::Forbidden => ("Access denied", BTreeMap::new()),
            Self::NotFound => ("Resource not found", BTreeMap::new()),
            Self::Conflict => ("Resource already exists", BTreeMap::new()),
            Self::RateLimited => ("Too many requests", BTreeMap::new()),
            Self::PayloadTooLarge => ("Request body too large", BTreeMap::new()),
            Self::ServiceUnavailable => ("Service temporarily unavailable", BTreeMap::new()),
            Self::Database(_) | Self::Internal => ("An unexpected error occurred", BTreeMap::new()),
        };
        error_response(status, message, errors)
    }
}

/// Builds the JSON error envelope `{ success: false, message, errors }`.
fn error_response(
    status: StatusCode,
    message: &'static str,
    errors: BTreeMap<String, Vec<String>>,
) -> Response {
    (
        status,
        Json(ErrorResponse {
            success: false,
            message,
            errors,
        }),
    )
        .into_response()
}
