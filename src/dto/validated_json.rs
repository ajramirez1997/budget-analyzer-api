use axum::{
    Json,
    extract::{FromRequest, Request},
    response::IntoResponse,
};
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;

use crate::{dto::auth::ValidateRequest, errors::AppError};

/// JSON extractor that deserializes a strict DTO and runs its validation.
///
/// Decoding failures map to `422` with a `body` field error (or `413` for
/// oversized payloads), and any `validate_request` failures bubble up as the
/// DTO's per-field error map. Handlers take `ValidatedJson<T>` instead of
/// `Json<T>` so no unvalidated payload ever reaches business logic.
pub struct ValidatedJson<T>(pub T);

impl<S, T> FromRequest<S> for ValidatedJson<T>
where
    S: Send + Sync,
    T: DeserializeOwned + ValidateRequest,
{
    type Rejection = AppError;

    /// Decodes the JSON body, then runs the DTO's own validation before the
    /// value is handed to the handler.
    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(value) = Json::<T>::from_request(request, state)
            .await
            .map_err(|rejection| {
                if rejection.into_response().status() == axum::http::StatusCode::PAYLOAD_TOO_LARGE {
                    AppError::PayloadTooLarge
                } else {
                    AppError::Validation(BTreeMap::from([(
                        "body".to_owned(),
                        vec!["Invalid JSON request".to_owned()],
                    )]))
                }
            })?;

        value.validate_request().map_err(AppError::Validation)?;

        Ok(Self(value))
    }
}
