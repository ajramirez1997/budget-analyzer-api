use argon2::{
    Algorithm, Argon2, Params, Version,
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
};
use rand::rngs::OsRng;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::{
    errors::AppError,
    models::user::{AuthenticatedUser, User},
    repositories::{category_repository, user_repository},
};

/// How long a session stays valid; the cookie's `Max-Age` matches so the
/// browser and the database expire together.
pub const SESSION_TTL: Duration = Duration::minutes(30);

pub struct IssuedSession {
    pub user: User,
    pub session_id: Uuid,
    pub csrf_token: String,
}

/// Creates a new account with a hashed password, seeds the user's default
/// categories, and issues a fresh session.
pub async fn register(
    pool: &PgPool,
    name: &str,
    email: &str,
    password: &str,
) -> Result<IssuedSession, AppError> {
    let name = name.trim();
    let email = email.trim().to_ascii_lowercase();
    let password_hash = hash_password_for_token(password.to_owned()).await?;
    let user = user_repository::create_user(pool, &email, name, &password_hash).await?;
    category_repository::seed_default_categories(pool, user.id).await?;
    issue_session(pool, user).await
}

/// Verifies email/password, running a dummy hash for unknown emails to equalize
/// timing, and rejecting deactivated accounts; issues a new session on success.
pub async fn login(pool: &PgPool, email: &str, password: &str) -> Result<IssuedSession, AppError> {
    let user = user_repository::find_by_email(pool, &email.trim().to_ascii_lowercase()).await?;
    let password_is_valid = match &user {
        Some(user) => verify_password(password.to_owned(), user.password_hash.clone()).await?,
        None => {
            let _ = hash_password_for_token(password.to_owned()).await?;
            false
        }
    };
    if !password_is_valid {
        return Err(AppError::Unauthenticated);
    }

    let user = user.ok_or(AppError::Unauthenticated)?;
    if !user.is_active {
        return Err(AppError::Unauthenticated);
    }

    issue_session(pool, user).await
}

/// Returns the authenticated user's current record, or `Unauthenticated` if it no
/// longer exists.
pub async fn current_user(
    pool: &PgPool,
    authenticated: &AuthenticatedUser,
) -> Result<User, AppError> {
    user_repository::find_by_id(pool, authenticated.id)
        .await?
        .ok_or(AppError::Unauthenticated)
}

/// Updates the authenticated user's profile with a trimmed name and lowercased
/// email; the flag reports whether the email changed and needs re-verification.
pub async fn update_profile(
    pool: &PgPool,
    authenticated: &AuthenticatedUser,
    name: &str,
    email: &str,
) -> Result<Option<(User, bool)>, AppError> {
    user_repository::update_profile(
        pool,
        authenticated.id,
        name.trim(),
        &email.trim().to_ascii_lowercase(),
    )
    .await
}

/// Verifies the current password, then replaces it and revokes every existing
/// session, issuing a fresh one (sessions rotate on password change).
pub async fn change_password(
    pool: &PgPool,
    authenticated: &AuthenticatedUser,
    current_password: &str,
    new_password: &str,
) -> Result<IssuedSession, AppError> {
    let user = user_repository::find_by_id(pool, authenticated.id)
        .await?
        .ok_or(AppError::Unauthenticated)?;
    if !verify_password(current_password.to_owned(), user.password_hash.clone()).await? {
        return Err(AppError::Unauthenticated);
    }

    let password_hash = hash_password_for_token(new_password.to_owned()).await?;
    user_repository::change_password_and_revoke_sessions(pool, user.id, &password_hash).await?;
    issue_session(pool, user).await
}

/// Revokes (logs out) the session with the given id.
pub async fn revoke_session(pool: &PgPool, session_id: Uuid) -> Result<(), AppError> {
    user_repository::revoke_session(pool, session_id).await
}

/// Creates a new session for the user with a fresh CSRF token and a 7-day TTL.
async fn issue_session(pool: &PgPool, user: User) -> Result<IssuedSession, AppError> {
    let session_id = Uuid::new_v4();
    let csrf_token = Uuid::new_v4().simple().to_string();
    user_repository::create_session(
        pool,
        session_id,
        user.id,
        &csrf_token,
        OffsetDateTime::now_utc() + SESSION_TTL,
    )
    .await?;
    Ok(IssuedSession {
        user,
        session_id,
        csrf_token,
    })
}

/// Hashes a password with Argon2id and a random salt off the async runtime;
/// `Internal` on hashing or task failure.
pub(crate) async fn hash_password_for_token(password: String) -> Result<String, AppError> {
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::default())
            .hash_password(password.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(|_| AppError::Internal)
    })
    .await
    .map_err(|_| AppError::Internal)?
}

/// Verifies a password against an Argon2id hash off the async runtime.
async fn verify_password(password: String, password_hash: String) -> Result<bool, AppError> {
    tokio::task::spawn_blocking(move || {
        let parsed = PasswordHash::new(&password_hash).map_err(|_| AppError::Internal)?;
        Ok(
            Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::default())
                .verify_password(password.as_bytes(), &parsed)
                .is_ok(),
        )
    })
    .await
    .map_err(|_| AppError::Internal)?
}
