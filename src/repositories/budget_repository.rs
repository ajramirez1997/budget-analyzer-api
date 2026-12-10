use rust_decimal::Decimal;
use sqlx::PgPool;
use uuid::Uuid;

use crate::{errors::AppError, models::budget::Budget};

const BUDGET_COLUMNS: &str = "id, user_id, name, spending_limit, currency, created_at, updated_at";

/// Returns the user's budgets, newest first, for selectors and the dashboard.
pub async fn list_for_user(pool: &PgPool, user_id: Uuid) -> Result<Vec<Budget>, AppError> {
    sqlx::query_as::<_, Budget>(&format!(
        "SELECT {BUDGET_COLUMNS} FROM budgets WHERE user_id = $1 \
         ORDER BY created_at DESC, name ASC"
    ))
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Fetches a budget by primary key without an ownership filter; callers must
/// verify ownership before exposing or mutating the result.
pub async fn find_by_id(pool: &PgPool, id: Uuid) -> Result<Option<Budget>, AppError> {
    sqlx::query_as::<_, Budget>(&format!(
        "SELECT {BUDGET_COLUMNS} FROM budgets WHERE id = $1"
    ))
    .bind(id)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Owner-scoped lookup: the WHERE clause includes `user_id`, so another user's
/// budget is never returned.
pub async fn find_owned(
    pool: &PgPool,
    user_id: Uuid,
    id: Uuid,
) -> Result<Option<Budget>, AppError> {
    sqlx::query_as::<_, Budget>(&format!(
        "SELECT {BUDGET_COLUMNS} FROM budgets WHERE id = $1 AND user_id = $2"
    ))
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Finds a budget by the user's own name; used to enforce unique budget names
/// per user.
pub async fn find_by_name(
    pool: &PgPool,
    user_id: Uuid,
    name: &str,
) -> Result<Option<Budget>, AppError> {
    sqlx::query_as::<_, Budget>(&format!(
        "SELECT {BUDGET_COLUMNS} FROM budgets WHERE user_id = $1 AND name = $2"
    ))
    .bind(user_id)
    .bind(name)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Inserts a new named budget and returns the stored row; callers enforce
/// unique budget names per user.
pub async fn create(
    pool: &PgPool,
    user_id: Uuid,
    name: &str,
    spending_limit: Decimal,
    currency: &str,
) -> Result<Budget, AppError> {
    sqlx::query_as::<_, Budget>(&format!(
        "INSERT INTO budgets (id, user_id, name, spending_limit, currency) \
         VALUES ($1, $2, $3, $4, $5) RETURNING {BUDGET_COLUMNS}"
    ))
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(name)
    .bind(spending_limit)
    .bind(currency)
    .fetch_one(pool)
    .await
    .map_err(AppError::from)
}

/// Updates the name, limit, and currency of a budget the user owns; returns
/// `None` when the budget does not exist or belongs to another user.
pub async fn update(
    pool: &PgPool,
    user_id: Uuid,
    id: Uuid,
    name: &str,
    spending_limit: Decimal,
    currency: &str,
) -> Result<Option<Budget>, AppError> {
    sqlx::query_as::<_, Budget>(&format!(
        "UPDATE budgets SET name = $3, spending_limit = $4, currency = $5, \
         updated_at = NOW() WHERE id = $1 AND user_id = $2 \
         RETURNING {BUDGET_COLUMNS}"
    ))
    .bind(id)
    .bind(user_id)
    .bind(name)
    .bind(spending_limit)
    .bind(currency)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Deletes a budget only when it belongs to the user; returns `true` if a row
/// was removed. Budgets with transactions are blocked at the service layer.
pub async fn delete_owned(pool: &PgPool, user_id: Uuid, id: Uuid) -> Result<bool, AppError> {
    let result = sqlx::query("DELETE FROM budgets WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user_id)
        .execute(pool)
        .await
        .map_err(AppError::from)?;
    Ok(result.rows_affected() > 0)
}

/// Reports whether a budget has any transactions, so a budget that is still
/// recording spending cannot be deleted.
pub async fn has_transactions(pool: &PgPool, budget_id: Uuid) -> Result<bool, AppError> {
    sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM transactions WHERE budget_id = $1)")
        .bind(budget_id)
        .fetch_one(pool)
        .await
        .map_err(AppError::from)
}
