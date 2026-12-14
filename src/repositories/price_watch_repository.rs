//! Read-only price-watch data queries.
//!
//! Item matching uses the stored `transaction_items.normalized_name` column
//! (whitespace-squashed + lowercased at write time, exactly what
//! `transaction_service::item_price_history` matches on). Merchant matching
//! across users applies the same normalization in SQL:
//! `lower(regexp_replace(t.merchant_name, '\s+', ' ', 'g'))` — the SQL twin of
//! `transaction_repository::squish(..).to_lowercase()`. Every query here is a
//! plain literal string with bound parameters.

use rust_decimal::Decimal;
use sqlx::FromRow;
use time::Date;
use uuid::Uuid;

use crate::errors::AppError;

/// One row of the user's per-item purchase statistics, grouped by normalized
/// item name and budget currency.
#[derive(Debug, Clone, FromRow)]
pub struct PriceWatchSummaryRow {
    pub name: String,
    pub display_name: String,
    pub currency: String,
    pub last_price: Decimal,
    pub avg_price: Decimal,
    pub min_price: Decimal,
    pub max_price: Decimal,
    pub purchase_count: i64,
    pub last_purchased_at: Date,
    pub merchants: Vec<String>,
}

/// One purchase of a specific item in the user's own history, oldest first.
#[derive(Debug, Clone, FromRow)]
pub struct PriceWatchPurchaseRow {
    pub transaction_date: Date,
    pub merchant_name: Option<String>,
    pub raw_item_name: String,
    pub currency: String,
    pub unit_price: Decimal,
    pub quantity: Decimal,
}

/// The requester's most recent unit price per normalized item, merchant, and
/// currency within the 60-day lookback window; `merchant_name` holds the
/// normalized merchant key and `display_*` the raw spellings.
#[derive(Debug, Clone, FromRow)]
pub struct RequesterPriceRow {
    pub name: String,
    pub merchant_name: String,
    pub display_name: String,
    pub display_merchant_name: String,
    pub currency: String,
    pub last_price: Decimal,
}

/// Anonymous community statistics for one normalized item, merchant, and
/// currency over the 30-day window. No user id is ever selected.
#[derive(Debug, Clone, FromRow)]
pub struct CommunityPriceRow {
    pub name: String,
    pub merchant_name: String,
    pub currency: String,
    pub avg_recent_price: Decimal,
    pub sample_count: i64,
    pub distinct_users: i64,
    pub last_seen_month: String,
}

/// Aggregates the user's full purchase history per normalized item name and
/// budget currency, with the most recent raw spellings and distinct merchants.
pub async fn summary_rows(
    pool: &sqlx::PgPool,
    user_id: Uuid,
) -> Result<Vec<PriceWatchSummaryRow>, AppError> {
    sqlx::query_as::<_, PriceWatchSummaryRow>(
        "SELECT ti.normalized_name AS name, \
         (ARRAY_AGG(ti.name ORDER BY t.transaction_date DESC, ti.created_at DESC, ti.id DESC))[1] AS display_name, \
         b.currency AS currency, \
         (ARRAY_AGG(ti.unit_price ORDER BY t.transaction_date DESC, ti.created_at DESC, ti.id DESC))[1] AS last_price, \
         AVG(ti.unit_price) AS avg_price, \
         MIN(ti.unit_price) AS min_price, \
         MAX(ti.unit_price) AS max_price, \
         COUNT(*) AS purchase_count, \
         MAX(t.transaction_date) AS last_purchased_at, \
         COALESCE(ARRAY_AGG(DISTINCT t.merchant_name) FILTER (WHERE btrim(t.merchant_name) <> ''), '{}'::text[]) AS merchants \
         FROM transaction_items ti \
         JOIN transactions t ON t.id = ti.transaction_id \
         JOIN budgets b ON b.id = t.budget_id \
         WHERE t.user_id = $1 \
         GROUP BY ti.normalized_name, b.currency \
         ORDER BY last_purchased_at DESC, name ASC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Lists every purchase of one normalized item, oldest first, so the caller
/// renders the per-item time series.
pub async fn item_purchases(
    pool: &sqlx::PgPool,
    user_id: Uuid,
    normalized_name: &str,
) -> Result<Vec<PriceWatchPurchaseRow>, AppError> {
    sqlx::query_as::<_, PriceWatchPurchaseRow>(
        "SELECT t.transaction_date, \
         t.merchant_name, \
         ti.name AS raw_item_name, \
         b.currency AS currency, \
         ti.unit_price, \
         ti.quantity \
         FROM transaction_items ti \
         JOIN transactions t ON t.id = ti.transaction_id \
         JOIN budgets b ON b.id = t.budget_id \
         WHERE t.user_id = $1 AND ti.normalized_name = $2 \
         ORDER BY t.transaction_date ASC, ti.created_at ASC, ti.id ASC",
    )
    .bind(user_id)
    .bind(normalized_name)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Returns the requester's last unit price per normalized item, merchant, and
/// currency bought within the last 60 days at a named merchant.
pub async fn requester_recent_prices(
    pool: &sqlx::PgPool,
    user_id: Uuid,
) -> Result<Vec<RequesterPriceRow>, AppError> {
    sqlx::query_as::<_, RequesterPriceRow>(
        "SELECT DISTINCT ON (ti.normalized_name, lower(regexp_replace(t.merchant_name, '\\s+', ' ', 'g')), b.currency) \
         ti.normalized_name AS name, \
         lower(regexp_replace(t.merchant_name, '\\s+', ' ', 'g')) AS merchant_name, \
         ti.name AS display_name, \
         t.merchant_name AS display_merchant_name, \
         b.currency AS currency, \
         ti.unit_price AS last_price \
         FROM transaction_items ti \
         JOIN transactions t ON t.id = ti.transaction_id \
         JOIN budgets b ON b.id = t.budget_id \
         WHERE t.user_id = $1 \
         AND t.transaction_date >= CURRENT_DATE - INTERVAL '60 days' \
         AND t.merchant_name IS NOT NULL \
         AND btrim(t.merchant_name) <> '' \
         ORDER BY ti.normalized_name ASC, \
         lower(regexp_replace(t.merchant_name, '\\s+', ' ', 'g')) ASC, \
         b.currency ASC, \
         t.transaction_date DESC, ti.created_at DESC, ti.id DESC",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Aggregates other users' purchases of items at merchants within the last 30
/// days, restricted to users who share prices. Groups below two purchases from
/// two different shoppers are dropped; no user id is selected.
pub async fn community_recent_prices(
    pool: &sqlx::PgPool,
    requester_id: Uuid,
) -> Result<Vec<CommunityPriceRow>, AppError> {
    sqlx::query_as::<_, CommunityPriceRow>(
        "SELECT ti.normalized_name AS name, \
         lower(regexp_replace(t.merchant_name, '\\s+', ' ', 'g')) AS merchant_name, \
         b.currency AS currency, \
         AVG(ti.unit_price) AS avg_recent_price, \
         COUNT(*) AS sample_count, \
         COUNT(DISTINCT t.user_id) AS distinct_users, \
         MAX(to_char(t.transaction_date, 'YYYY-MM')) AS last_seen_month \
         FROM transaction_items ti \
         JOIN transactions t ON t.id = ti.transaction_id \
         JOIN budgets b ON b.id = t.budget_id \
         JOIN users u ON u.id = t.user_id \
         WHERE u.share_prices = TRUE \
         AND u.id <> $1 \
         AND t.transaction_date >= CURRENT_DATE - INTERVAL '30 days' \
         AND t.merchant_name IS NOT NULL \
         AND btrim(t.merchant_name) <> '' \
         GROUP BY ti.normalized_name, lower(regexp_replace(t.merchant_name, '\\s+', ' ', 'g')), b.currency \
         HAVING COUNT(*) >= 2 AND COUNT(DISTINCT t.user_id) >= 2",
    )
    .bind(requester_id)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Returns the currency of the user's most recent budget, used as the display
/// currency when an item has no recorded purchases yet.
pub async fn latest_budget_currency(
    pool: &sqlx::PgPool,
    user_id: Uuid,
) -> Result<Option<String>, AppError> {
    sqlx::query_scalar::<_, String>(
        "SELECT b.currency FROM budgets b \
         WHERE b.user_id = $1 \
         ORDER BY b.created_at DESC, b.id DESC \
         LIMIT 1",
    )
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}
