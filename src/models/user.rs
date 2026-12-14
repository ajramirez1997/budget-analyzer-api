use sqlx::{FromRow, Row, postgres::PgRow};
use time::OffsetDateTime;
use uuid::Uuid;

/// Persisted account record, including the Argon2id password hash which must
/// never be serialized into an API response.
#[derive(Debug, Clone)]
pub struct User {
    pub id: Uuid,
    pub name: String,
    pub email: String,
    pub password_hash: String,
    pub role: String,
    pub is_active: bool,
    /// Community price sharing is anonymous and on by default; users opt out
    /// from their profile so their purchases stop feeding nearby-deal stats.
    pub share_prices: bool,
    pub email_verified_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    /// When self-service deletion was requested; `None` for live accounts.
    /// Pending-deletion accounts stay in the table for the grace period so an
    /// admin can restore them before the scheduled purge.
    pub deleted_at: Option<OffsetDateTime>,
    /// The original email retained during the deletion grace period while
    /// `email` holds an anonymized placeholder that frees the address for
    /// fresh registration.
    pub deleted_email: Option<String>,
}

impl<'row> FromRow<'row, PgRow> for User {
    /// Maps a `users` row by column name, keeping the struct independent of
    /// `SELECT *` column ordering.
    fn from_row(row: &'row PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            email: row.try_get("email")?,
            password_hash: row.try_get("password_hash")?,
            role: row.try_get("role")?,
            is_active: row.try_get("is_active")?,
            share_prices: row.try_get("share_prices")?,
            email_verified_at: row.try_get("email_verified_at")?,
            created_at: row.try_get("created_at")?,
            deleted_at: row.try_get("deleted_at")?,
            deleted_email: row.try_get("deleted_email")?,
        })
    }
}

/// Session-scoped identity resolved by the authentication middleware.
///
/// Carries the session id (so it can be revoked or rotated) and the CSRF
/// token that state-changing requests must present.
#[derive(Debug, Clone)]
pub struct AuthenticatedUser {
    pub session_id: Uuid,
    pub id: Uuid,
    pub email: String,
    pub role: String,
    pub csrf_token: String,
}
