use sqlx::PgPool;
use uuid::Uuid;

use crate::{errors::AppError, models::budget::BudgetCategory};

pub const DEFAULT_CATEGORIES: [(&str, &str, &str); 12] = [
    ("Food & Groceries", "#F59E0B", "shopping-basket"),
    ("Transportation", "#3B82F6", "bus"),
    ("Housing & Rent", "#8B5CF6", "house"),
    ("Utilities", "#06B6D4", "zap"),
    ("Healthcare", "#EF4444", "heart-pulse"),
    ("Shopping", "#EC4899", "shopping-bag"),
    ("Entertainment", "#A855F7", "ticket"),
    ("Education", "#6366F1", "graduation-cap"),
    ("Insurance", "#14B8A6", "shield-check"),
    ("Savings", "#10B981", "piggy-bank"),
    ("Debt & Loans", "#F97316", "landmark"),
    ("Others", "#64748B", "tag"),
];

const CATEGORY_COLUMNS: &str =
    "id, user_id, name, color, icon, is_default, is_active, created_at, updated_at";

/// Returns every category the user owns, including archived ones, ordered by name.
pub async fn list_for_user(pool: &PgPool, user_id: Uuid) -> Result<Vec<BudgetCategory>, AppError> {
    sqlx::query_as::<_, BudgetCategory>(super::const_sql(format!(
        "SELECT {CATEGORY_COLUMNS} FROM budget_categories WHERE user_id = $1 ORDER BY name"
    )))
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Returns only the user's active categories; archived (`is_active = FALSE`) ones
/// are hidden but kept so historical transactions still resolve.
pub async fn list_active_for_user(
    pool: &PgPool,
    user_id: Uuid,
) -> Result<Vec<BudgetCategory>, AppError> {
    sqlx::query_as::<_, BudgetCategory>(super::const_sql(format!(
        "SELECT {CATEGORY_COLUMNS} FROM budget_categories \
         WHERE user_id = $1 AND is_active = TRUE ORDER BY name"
    )))
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Fetches a category by primary key without an ownership filter; callers must
/// verify ownership before exposing or mutating the result.
pub async fn find_by_id(pool: &PgPool, id: Uuid) -> Result<Option<BudgetCategory>, AppError> {
    sqlx::query_as::<_, BudgetCategory>(super::const_sql(format!(
        "SELECT {CATEGORY_COLUMNS} FROM budget_categories WHERE id = $1"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Owner-scoped lookup: the WHERE clause includes `user_id`, so another user's
/// category is never returned.
pub async fn find_owned(
    pool: &PgPool,
    user_id: Uuid,
    id: Uuid,
) -> Result<Option<BudgetCategory>, AppError> {
    sqlx::query_as::<_, BudgetCategory>(super::const_sql(format!(
        "SELECT {CATEGORY_COLUMNS} FROM budget_categories WHERE id = $1 AND user_id = $2"
    )))
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Owner-scoped lookup that additionally requires an active category, so archived
/// categories cannot be selected or edited.
pub async fn find_owned_active(
    pool: &PgPool,
    user_id: Uuid,
    id: Uuid,
) -> Result<Option<BudgetCategory>, AppError> {
    sqlx::query_as::<_, BudgetCategory>(super::const_sql(format!(
        "SELECT {CATEGORY_COLUMNS} FROM budget_categories \
         WHERE id = $1 AND user_id = $2 AND is_active = TRUE"
    )))
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Creates a user-defined category, always stored as non-default and active.
pub async fn create(
    pool: &PgPool,
    user_id: Uuid,
    name: &str,
    color: &str,
    icon: &str,
) -> Result<BudgetCategory, AppError> {
    sqlx::query_as::<_, BudgetCategory>(super::const_sql(format!(
        "INSERT INTO budget_categories (id, user_id, name, color, icon, is_default, is_active) \
         VALUES ($1, $2, $3, $4, $5, FALSE, TRUE) RETURNING {CATEGORY_COLUMNS}"
    )))
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(name)
    .bind(color)
    .bind(icon)
    .fetch_one(pool)
    .await
    .map_err(AppError::from)
}

/// Updates name, color and icon for a category the user owns; returns `None`
/// when the category does not exist or belongs to another user.
pub async fn update(
    pool: &PgPool,
    user_id: Uuid,
    id: Uuid,
    name: &str,
    color: &str,
    icon: &str,
) -> Result<Option<BudgetCategory>, AppError> {
    sqlx::query_as::<_, BudgetCategory>(super::const_sql(format!(
        "UPDATE budget_categories SET name = $3, color = $4, icon = $5, updated_at = NOW() \
         WHERE id = $1 AND user_id = $2 RETURNING {CATEGORY_COLUMNS}"
    )))
    .bind(id)
    .bind(user_id)
    .bind(name)
    .bind(color)
    .bind(icon)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Hard-deletes a category the user owns; callers must check `has_transactions`
/// first and archive instead so historical transactions keep a valid category.
pub async fn delete_owned(pool: &PgPool, user_id: Uuid, id: Uuid) -> Result<bool, AppError> {
    let result = sqlx::query("DELETE FROM budget_categories WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user_id)
        .execute(pool)
        .await
        .map_err(AppError::from)?;
    Ok(result.rows_affected() > 0)
}

/// Soft-deletes by setting `is_active = FALSE`, keeping the row so past
/// transactions still resolve their category.
pub async fn archive_owned(pool: &PgPool, user_id: Uuid, id: Uuid) -> Result<bool, AppError> {
    let result = sqlx::query(
        "UPDATE budget_categories SET is_active = FALSE, updated_at = NOW() \
         WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(user_id)
    .execute(pool)
    .await
    .map_err(AppError::from)?;
    Ok(result.rows_affected() > 0)
}

/// Checks whether the user already has a category with this name, excluding the
/// given id so an update doesn't collide with itself.
pub async fn name_exists(
    pool: &PgPool,
    user_id: Uuid,
    name: &str,
    exclude_id: Option<Uuid>,
) -> Result<bool, AppError> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM budget_categories \
         WHERE user_id = $1 AND name = $2 AND ($3::uuid IS NULL OR id <> $3))",
    )
    .bind(user_id)
    .bind(name)
    .bind(exclude_id)
    .fetch_one(pool)
    .await
    .map_err(AppError::from)
}

/// Reports whether a category is referenced by any transaction, which decides
/// between archiving (yes) and deleting (no).
pub async fn has_transactions(pool: &PgPool, category_id: Uuid) -> Result<bool, AppError> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM transactions WHERE budget_category_id = $1)",
    )
    .bind(category_id)
    .fetch_one(pool)
    .await
    .map_err(AppError::from)
}

/// Upserts the built-in default categories for a user, refreshing their colors
/// and icons and reactivating previously archived ones.
pub async fn seed_default_categories(pool: &PgPool, user_id: Uuid) -> Result<(), AppError> {
    for (name, color, icon) in DEFAULT_CATEGORIES {
        sqlx::query(
            "INSERT INTO budget_categories (id, user_id, name, color, icon, is_default, is_active) \
             VALUES ($1, $2, $3, $4, $5, FALSE, TRUE) \
             ON CONFLICT (user_id, name) DO UPDATE SET color = EXCLUDED.color, \
             icon = EXCLUDED.icon, is_default = FALSE, is_active = TRUE, updated_at = NOW()",
        )
        .bind(Uuid::new_v4())
        .bind(user_id)
        .bind(name)
        .bind(color)
        .bind(icon)
        .execute(pool)
        .await
        .map_err(AppError::from)?;
    }
    Ok(())
}
