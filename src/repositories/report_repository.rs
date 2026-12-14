//! Read-only aggregations for the Reports screen: spending totals over an
//! arbitrary date range, bucketed by day (short ranges) or calendar month
//! (longer ranges), plus top merchants.

use rust_decimal::Decimal;
use sqlx::PgPool;
use time::Date;
use uuid::Uuid;

use crate::errors::AppError;

/// One (bucket, category) spending total. `bucket` is `YYYY-MM-DD` or
/// `YYYY-MM` depending on the granularity.
#[derive(Debug, sqlx::FromRow)]
pub struct CategoryBucketTotal {
    pub bucket: String,
    pub category_id: Uuid,
    pub category_name: String,
    pub category_color: String,
    pub total: Decimal,
}

/// One grand total per bucket.
#[derive(Debug, sqlx::FromRow)]
pub struct BucketTotal {
    pub bucket: String,
    pub total: Decimal,
}

/// Per-category totals, bucketed by day.
pub async fn category_totals_daily(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
    from: Date,
    to: Date,
) -> Result<Vec<CategoryBucketTotal>, AppError> {
    sqlx::query_as::<_, CategoryBucketTotal>(
        "SELECT to_char(t.transaction_date, 'YYYY-MM-DD') AS bucket, \
                bc.id AS category_id, bc.name AS category_name, bc.color AS category_color, \
                SUM(t.amount) AS total \
         FROM transactions t \
         JOIN budget_categories bc ON bc.id = t.budget_category_id \
         WHERE t.user_id = $1 AND t.budget_id = $2 \
           AND t.transaction_date >= $3 AND t.transaction_date <= $4 \
         GROUP BY 1, bc.id, bc.name, bc.color \
         ORDER BY 1, bc.name",
    )
    .bind(user_id)
    .bind(budget_id)
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Per-category totals, bucketed by calendar month.
pub async fn category_totals_monthly(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
    from: Date,
    to: Date,
) -> Result<Vec<CategoryBucketTotal>, AppError> {
    sqlx::query_as::<_, CategoryBucketTotal>(
        "SELECT to_char(t.transaction_date, 'YYYY-MM') AS bucket, \
                bc.id AS category_id, bc.name AS category_name, bc.color AS category_color, \
                SUM(t.amount) AS total \
         FROM transactions t \
         JOIN budget_categories bc ON bc.id = t.budget_category_id \
         WHERE t.user_id = $1 AND t.budget_id = $2 \
           AND t.transaction_date >= $3 AND t.transaction_date <= $4 \
         GROUP BY 1, bc.id, bc.name, bc.color \
         ORDER BY 1, bc.name",
    )
    .bind(user_id)
    .bind(budget_id)
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Grand totals, bucketed by day.
pub async fn totals_daily(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
    from: Date,
    to: Date,
) -> Result<Vec<BucketTotal>, AppError> {
    sqlx::query_as::<_, BucketTotal>(
        "SELECT to_char(t.transaction_date, 'YYYY-MM-DD') AS bucket, SUM(t.amount) AS total \
         FROM transactions t \
         WHERE t.user_id = $1 AND t.budget_id = $2 \
           AND t.transaction_date >= $3 AND t.transaction_date <= $4 \
         GROUP BY 1 \
         ORDER BY 1",
    )
    .bind(user_id)
    .bind(budget_id)
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Grand totals, bucketed by calendar month.
pub async fn totals_monthly(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
    from: Date,
    to: Date,
) -> Result<Vec<BucketTotal>, AppError> {
    sqlx::query_as::<_, BucketTotal>(
        "SELECT to_char(t.transaction_date, 'YYYY-MM') AS bucket, SUM(t.amount) AS total \
         FROM transactions t \
         WHERE t.user_id = $1 AND t.budget_id = $2 \
           AND t.transaction_date >= $3 AND t.transaction_date <= $4 \
         GROUP BY 1 \
         ORDER BY 1",
    )
    .bind(user_id)
    .bind(budget_id)
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// One merchant's spending total inside the window.
#[derive(Debug, sqlx::FromRow)]
pub struct MerchantTotal {
    pub merchant_name: String,
    pub total: Decimal,
    pub transaction_count: i64,
    pub last_date: Date,
}

/// The top merchants by spending for one budget, highest total first.
pub async fn top_merchants(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
    from: Date,
    to: Date,
    limit: i64,
) -> Result<Vec<MerchantTotal>, AppError> {
    sqlx::query_as::<_, MerchantTotal>(
        "SELECT COALESCE(t.merchant_name, 'Unspecified') AS merchant_name, \
                SUM(t.amount) AS total, COUNT(*) AS transaction_count, \
                MAX(t.transaction_date) AS last_date \
         FROM transactions t \
         WHERE t.user_id = $1 AND t.budget_id = $2 \
           AND t.transaction_date >= $3 AND t.transaction_date <= $4 \
         GROUP BY 1 \
         ORDER BY total DESC \
         LIMIT $5",
    )
    .bind(user_id)
    .bind(budget_id)
    .bind(from)
    .bind(to)
    .bind(limit)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Returns the cached AI insights for one budget + month, if present.
pub async fn find_insights(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
    month: &str,
) -> Result<Option<serde_json::Value>, AppError> {
    sqlx::query_scalar::<_, serde_json::Value>(
        "SELECT insights FROM ai_insights \
         WHERE user_id = $1 AND budget_id = $2 AND month = $3",
    )
    .bind(user_id)
    .bind(budget_id)
    .bind(month)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Inserts or replaces the cached AI insights for one budget + month.
pub async fn upsert_insights(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
    month: &str,
    insights: &serde_json::Value,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO ai_insights (id, user_id, budget_id, month, insights) \
         VALUES ($1, $2, $3, $4, $5) \
         ON CONFLICT (user_id, budget_id, month) \
         DO UPDATE SET insights = EXCLUDED.insights, updated_at = NOW()",
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(budget_id)
    .bind(month)
    .bind(insights)
    .execute(pool)
    .await
    .map(|_| ())
    .map_err(AppError::from)
}
