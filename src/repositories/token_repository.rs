use sqlx::{PgPool, Postgres, Transaction};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::errors::AppError;

/// Stores a hashed auth token (e.g. password reset, email verification) in one
/// transaction: prunes expired tokens, drops the previous token for the same
/// user and purpose, then inserts the new one. Returns `false` when no user
/// matches the email, so no token is issued.
pub async fn create_token(
    pool: &PgPool,
    email: &str,
    purpose: &str,
    token_hash: &[u8],
    expires_at: OffsetDateTime,
) -> Result<bool, AppError> {
    let mut transaction: Transaction<'_, Postgres> = pool.begin().await?;
    sqlx::query("DELETE FROM auth_tokens WHERE expires_at <= NOW()")
        .execute(&mut *transaction)
        .await?;
    let user_id = sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE LOWER(email) = $1")
        .bind(email)
        .fetch_optional(&mut *transaction)
        .await?;
    let Some(user_id) = user_id else {
        transaction.commit().await?;
        return Ok(false);
    };

    sqlx::query("DELETE FROM auth_tokens WHERE user_id = $1 AND purpose = $2")
        .bind(user_id)
        .bind(purpose)
        .execute(&mut *transaction)
        .await?;
    sqlx::query(
        "INSERT INTO auth_tokens (id, user_id, purpose, token_hash, expires_at) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(purpose)
    .bind(token_hash)
    .bind(expires_at)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(true)
}

/// Consumes a valid password-reset token and sets the new password hash in one
/// transaction: the token must be unconsumed and unexpired, `FOR UPDATE` prevents
/// two concurrent uses, and all sessions are revoked so other devices log out.
pub async fn reset_password_with_token(
    pool: &PgPool,
    token_hash: &[u8],
    password_hash: &str,
) -> Result<bool, AppError> {
    let mut transaction: Transaction<'_, Postgres> = pool.begin().await?;
    let user_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT user_id FROM auth_tokens \
         WHERE purpose = 'password_reset' AND token_hash = $1 AND consumed_at IS NULL \
         AND expires_at > NOW() FOR UPDATE",
    )
    .bind(token_hash)
    .fetch_optional(&mut *transaction)
    .await?;
    let Some(user_id) = user_id else {
        transaction.commit().await?;
        return Ok(false);
    };
    sqlx::query("UPDATE users SET password_hash = $2, updated_at = NOW() WHERE id = $1")
        .bind(user_id)
        .bind(password_hash)
        .execute(&mut *transaction)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(user_id)
        .execute(&mut *transaction)
        .await?;
    sqlx::query("UPDATE auth_tokens SET consumed_at = NOW() WHERE token_hash = $1")
        .bind(token_hash)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(true)
}

/// Consumes a valid email-verification token and marks the user's email verified
/// in one transaction; `COALESCE` preserves an earlier verification time.
pub async fn verify_email_with_token(pool: &PgPool, token_hash: &[u8]) -> Result<bool, AppError> {
    let mut transaction: Transaction<'_, Postgres> = pool.begin().await?;
    let user_id = sqlx::query_scalar::<_, Uuid>(
        "SELECT user_id FROM auth_tokens \
         WHERE purpose = 'email_verification' AND token_hash = $1 AND consumed_at IS NULL \
         AND expires_at > NOW() FOR UPDATE",
    )
    .bind(token_hash)
    .fetch_optional(&mut *transaction)
    .await?;
    let Some(user_id) = user_id else {
        transaction.commit().await?;
        return Ok(false);
    };
    sqlx::query(
        "UPDATE users SET email_verified_at = COALESCE(email_verified_at, NOW()), updated_at = NOW() \
         WHERE id = $1",
    )
    .bind(user_id)
    .execute(&mut *transaction)
    .await?;
    sqlx::query("UPDATE auth_tokens SET consumed_at = NOW() WHERE token_hash = $1")
        .bind(token_hash)
        .execute(&mut *transaction)
        .await?;
    transaction.commit().await?;
    Ok(true)
}
