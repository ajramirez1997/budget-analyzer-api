use rust_decimal::Decimal;
use sqlx::{FromRow, PgPool, Postgres, Transaction as SqlxTransaction};
use time::Date;
use uuid::Uuid;

use crate::{
    errors::AppError,
    models::budget::{Merchant, Transaction, TransactionItem},
};

const TRANSACTION_COLUMNS: &str = "id, user_id, budget_id, budget_category_id, merchant_id, \
    merchant_name, description, amount, transaction_date, payment_method, notes, created_at, updated_at";

const ITEM_COLUMNS: &str = "id, transaction_id, name, normalized_name, quantity, unit_price, line_total, position, created_at, updated_at";

const MERCHANT_COLUMNS: &str = "id, user_id, name, normalized_name, created_at, updated_at";

pub struct NewTransactionItem {
    pub name: String,
    pub normalized_name: String,
    pub quantity: Decimal,
    pub unit_price: Decimal,
    pub line_total: Decimal,
}

pub struct NewTransaction<'a> {
    pub budget_id: Uuid,
    pub budget_category_id: Uuid,
    pub merchant_name: Option<&'a str>,
    pub description: &'a str,
    pub amount: Decimal,
    pub transaction_date: Date,
    pub payment_method: &'a str,
    pub notes: Option<&'a str>,
}

#[derive(Debug, Clone, FromRow)]
pub struct ItemPriceRow {
    pub unit_price: Decimal,
    pub transaction_date: Date,
    pub transaction_merchant_name: Option<String>,
    pub merchant_id: Option<Uuid>,
    pub merchant_name: Option<String>,
}

#[derive(Debug, Clone, FromRow)]
pub struct CategoryBreakdownRow {
    pub id: Uuid,
    pub name: String,
    pub color: String,
    pub icon: String,
    pub total: Decimal,
}

/// One transaction row for the CSV export, with its category name resolved.
#[derive(Debug, sqlx::FromRow)]
pub struct TransactionExportRow {
    pub transaction_date: Date,
    pub merchant_name: Option<String>,
    pub description: String,
    pub category_name: String,
    pub payment_method: String,
    pub amount: Decimal,
    pub notes: Option<String>,
}

/// Every transaction for the CSV export, optionally restricted to a date
/// window (`from`/`to` inclusive), oldest first.
pub async fn list_for_export(
    pool: &PgPool,
    user_id: Uuid,
    from: Option<Date>,
    to: Option<Date>,
) -> Result<Vec<TransactionExportRow>, AppError> {
    sqlx::query_as::<_, TransactionExportRow>(
        "SELECT t.transaction_date, t.merchant_name, t.description, \
                bc.name AS category_name, t.payment_method, t.amount, t.notes \
         FROM transactions t \
         JOIN budget_categories bc ON bc.id = t.budget_category_id \
         WHERE t.user_id = $1 \
         AND ($2::date IS NULL OR t.transaction_date >= $2) \
         AND ($3::date IS NULL OR t.transaction_date <= $3) \
         ORDER BY t.transaction_date, t.created_at",
    )
    .bind(user_id)
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Returns one page of the user's transactions (newest first) together with the
/// total count, running the list and count queries concurrently.
pub async fn list_page(
    pool: &PgPool,
    user_id: Uuid,
    limit: i64,
    offset: i64,
) -> Result<(Vec<Transaction>, i64), AppError> {
    let list_sql = format!(
        "SELECT {TRANSACTION_COLUMNS} FROM transactions WHERE user_id = $1 \
         ORDER BY transaction_date DESC, created_at DESC, id DESC LIMIT $2 OFFSET $3"
    );
    let count_sql = "SELECT COUNT(*) FROM transactions WHERE user_id = $1";
    let (transactions, total_items) = tokio::try_join!(
        sqlx::query_as::<_, Transaction>(sqlx::AssertSqlSafe(list_sql))
            .bind(user_id)
            .bind(limit)
            .bind(offset)
            .fetch_all(pool),
        sqlx::query_scalar::<_, i64>(count_sql)
            .bind(user_id)
            .fetch_one(pool),
    )?;
    Ok((transactions, total_items))
}

/// Lists the transactions recorded in a budget, newest first, optionally limited.
pub async fn list_for_budget(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
    limit: Option<i64>,
) -> Result<Vec<Transaction>, AppError> {
    sqlx::query_as::<_, Transaction>(super::const_sql(format!(
        "SELECT {TRANSACTION_COLUMNS} FROM transactions \
         WHERE user_id = $1 AND budget_id = $2 \
         ORDER BY transaction_date DESC, created_at DESC, id DESC LIMIT $3"
    )))
    .bind(user_id)
    .bind(budget_id)
    .bind(limit.unwrap_or(i64::MAX))
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Fetches a transaction by primary key without an ownership filter; callers must
/// verify ownership before exposing or mutating the result.
pub async fn find_by_id(pool: &PgPool, id: Uuid) -> Result<Option<Transaction>, AppError> {
    sqlx::query_as::<_, Transaction>(super::const_sql(format!(
        "SELECT {TRANSACTION_COLUMNS} FROM transactions WHERE id = $1"
    )))
    .bind(id)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Looks for the user's most recent transaction with the same merchant
/// (case-insensitive on the trimmed name), date, and amount — the duplicate
/// guard for receipt confirmation. Merchant matching treats `None` and empty
/// strings as equivalent so unnamed-merchant receipts are still compared.
pub async fn find_duplicate(
    pool: &PgPool,
    user_id: Uuid,
    merchant_name: Option<&str>,
    transaction_date: Date,
    amount: Decimal,
) -> Result<Option<Uuid>, AppError> {
    let normalized_merchant = merchant_name
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_lowercase)
        .unwrap_or_default();
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM transactions \
         WHERE user_id = $1 \
           AND transaction_date = $2 \
           AND amount = $3 \
           AND COALESCE(lower(trim(merchant_name)), '') = $4 \
         ORDER BY created_at DESC, id DESC \
         LIMIT 1",
    )
    .bind(user_id)
    .bind(transaction_date)
    .bind(amount)
    .bind(normalized_merchant)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Owner-scoped lookup: the WHERE clause includes `user_id`, so another user's
/// transaction is never returned.
pub async fn find_owned(
    pool: &PgPool,
    user_id: Uuid,
    id: Uuid,
) -> Result<Option<Transaction>, AppError> {
    sqlx::query_as::<_, Transaction>(super::const_sql(format!(
        "SELECT {TRANSACTION_COLUMNS} FROM transactions WHERE id = $1 AND user_id = $2"
    )))
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Loads the line items for many transactions in display order, grouped per
/// transaction; an empty id list short-circuits without hitting the database.
pub async fn items_for_transactions(
    pool: &PgPool,
    transaction_ids: &[Uuid],
) -> Result<Vec<TransactionItem>, AppError> {
    if transaction_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as::<_, TransactionItem>(super::const_sql(format!(
        "SELECT {ITEM_COLUMNS} FROM transaction_items \
         WHERE transaction_id = ANY($1) \
         ORDER BY transaction_id ASC, position ASC, created_at ASC, id ASC"
    )))
    .bind(transaction_ids)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Loads a single transaction's line items ordered by their position.
pub async fn items_for_transaction(
    pool: &PgPool,
    transaction_id: Uuid,
) -> Result<Vec<TransactionItem>, AppError> {
    sqlx::query_as::<_, TransactionItem>(super::const_sql(format!(
        "SELECT {ITEM_COLUMNS} FROM transaction_items \
         WHERE transaction_id = $1 ORDER BY position ASC, created_at ASC, id ASC"
    )))
    .bind(transaction_id)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Lists the user's reusable merchants, ordered by name.
pub async fn list_merchants(pool: &PgPool, user_id: Uuid) -> Result<Vec<Merchant>, AppError> {
    sqlx::query_as::<_, Merchant>(super::const_sql(format!(
        "SELECT {MERCHANT_COLUMNS} FROM merchants WHERE user_id = $1 ORDER BY name"
    )))
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Returns up to 100 recent unit prices recorded for an item name across the
/// user's transactions, optionally excluding the transaction being edited.
pub async fn item_price_history(
    pool: &PgPool,
    user_id: Uuid,
    normalized_name: &str,
    exclude_transaction_id: Option<Uuid>,
) -> Result<Vec<ItemPriceRow>, AppError> {
    sqlx::query_as::<_, ItemPriceRow>(
        "SELECT transaction_items.unit_price, transactions.transaction_date, \
         transactions.merchant_name AS transaction_merchant_name, \
         merchants.id AS merchant_id, merchants.name AS merchant_name \
         FROM transaction_items \
         JOIN transactions ON transactions.id = transaction_items.transaction_id \
         LEFT JOIN merchants ON merchants.id = transactions.merchant_id \
         WHERE transactions.user_id = $1 \
         AND transaction_items.normalized_name = $2 \
         AND ($3::uuid IS NULL OR transactions.id <> $3) \
         ORDER BY transactions.transaction_date DESC, transaction_items.created_at DESC, \
         transaction_items.id DESC LIMIT 100",
    )
    .bind(user_id)
    .bind(normalized_name)
    .bind(exclude_transaction_id)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Sums a budget's transaction amounts and counts them within an inclusive
/// date window, treating a window without spend as `(0, 0)`. The dashboard
/// passes the current calendar month because the spending budget is a monthly
/// concept.
pub async fn total_for_budget_between(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
    from: Date,
    to: Date,
) -> Result<(Decimal, i64), AppError> {
    let row = sqlx::query_as::<_, (Decimal, i64)>(
        "SELECT COALESCE(SUM(amount), 0), COUNT(*) FROM transactions \
         WHERE user_id = $1 AND budget_id = $2 \
         AND transaction_date >= $3 AND transaction_date <= $4",
    )
    .bind(user_id)
    .bind(budget_id)
    .bind(from)
    .bind(to)
    .fetch_one(pool)
    .await
    .map_err(AppError::from)?;
    Ok(row)
}

/// Aggregates spend per category for a budget, optionally restricted to a
/// date window (`from`/`to` inclusive) for the range-filtered charts. Both
/// transactions and categories are filtered on `user_id` so no foreign data
/// leaks into the breakdown.
pub async fn category_breakdown(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
    from: Option<Date>,
    to: Option<Date>,
) -> Result<Vec<CategoryBreakdownRow>, AppError> {
    sqlx::query_as::<_, CategoryBreakdownRow>(
        "SELECT budget_categories.id, budget_categories.name, budget_categories.color, \
         budget_categories.icon, SUM(transactions.amount) AS total \
         FROM transactions \
         JOIN budget_categories ON budget_categories.id = transactions.budget_category_id \
         WHERE transactions.user_id = $1 AND transactions.budget_id = $2 \
         AND budget_categories.user_id = $1 \
         AND ($3::date IS NULL OR transactions.transaction_date >= $3) \
         AND ($4::date IS NULL OR transactions.transaction_date <= $4) \
         GROUP BY budget_categories.id, budget_categories.name, budget_categories.color, \
         budget_categories.icon ORDER BY total DESC",
    )
    .bind(user_id)
    .bind(budget_id)
    .bind(from)
    .bind(to)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Aggregates a budget's spending per calendar month for the default
/// trajectory chart: every month between the budget's first and last
/// transaction is present (zero-filled, so quiet months show as 0), oldest
/// first, capped at the most recent 12 months.
pub async fn monthly_spending(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
) -> Result<Vec<(String, Decimal)>, AppError> {
    sqlx::query_as::<_, (String, Decimal)>(
        "WITH bounds AS ( \
           SELECT date_trunc('month', MIN(transaction_date)) AS start_month, \
                  date_trunc('month', MAX(transaction_date)) AS end_month \
           FROM transactions WHERE user_id = $1 AND budget_id = $2 \
         ), \
         months AS ( \
           SELECT generate_series(start_month, end_month, interval '1 month') AS month \
           FROM bounds \
         ) \
         SELECT to_char(months.month, 'YYYY-MM') AS month, COALESCE(SUM(t.amount), 0) AS total \
         FROM months \
         LEFT JOIN transactions t \
           ON t.user_id = $1 AND t.budget_id = $2 \
          AND date_trunc('month', t.transaction_date) = months.month \
         GROUP BY months.month \
         ORDER BY months.month DESC \
         LIMIT 12",
    )
    .bind(user_id)
    .bind(budget_id)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
    .map(|rows| rows.into_iter().rev().collect())
}

/// Chart bucket granularity: calendar months or single days.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpendingBucket {
    Month,
    Day,
}

/// Sums a budget's spending over the fixed `[start, end]` window in the given
/// bucket granularity, zero-filling every bucket in the window so gaps read as
/// no spending. Both filters include `user_id` so no foreign data leaks in.
pub async fn spending_series(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
    start: Date,
    end: Date,
    bucket: SpendingBucket,
) -> Result<Vec<(String, Decimal)>, AppError> {
    match bucket {
        SpendingBucket::Month => {
            sqlx::query_as::<_, (String, Decimal)>(
                "WITH buckets AS ( \
                   SELECT generate_series($3::date, $4::date, interval '1 month') AS bucket \
                 ) \
                 SELECT to_char(bucket, 'YYYY-MM') AS period, COALESCE(SUM(t.amount), 0) AS total \
                 FROM buckets \
                 LEFT JOIN transactions t \
                   ON t.user_id = $1 AND t.budget_id = $2 \
                  AND date_trunc('month', t.transaction_date) = bucket \
                 GROUP BY bucket ORDER BY bucket ASC",
            )
            .bind(user_id)
            .bind(budget_id)
            .bind(start)
            .bind(end)
            .fetch_all(pool)
            .await
            .map_err(AppError::from)
        }
        SpendingBucket::Day => {
            sqlx::query_as::<_, (String, Decimal)>(
                "WITH buckets AS ( \
                   SELECT generate_series($3::date, $4::date, interval '1 day') AS bucket \
                 ) \
                 SELECT to_char(bucket, 'YYYY-MM-DD') AS period, COALESCE(SUM(t.amount), 0) AS total \
                 FROM buckets \
                 LEFT JOIN transactions t \
                   ON t.user_id = $1 AND t.budget_id = $2 \
                  AND t.transaction_date = bucket \
                 GROUP BY bucket ORDER BY bucket ASC",
            )
            .bind(user_id)
            .bind(budget_id)
            .bind(start)
            .bind(end)
            .fetch_all(pool)
            .await
            .map_err(AppError::from)
        }
    }
}

/// Creates a transaction with its line items in one database transaction,
/// resolving or reusing the merchant case-insensitively.
pub async fn create_transaction(
    pool: &PgPool,
    user_id: Uuid,
    payload: &NewTransaction<'_>,
    items: &[NewTransactionItem],
) -> Result<Transaction, AppError> {
    let mut transaction = pool.begin().await?;
    let merchant = resolve_merchant(&mut transaction, user_id, payload.merchant_name).await?;
    let created = sqlx::query_as::<_, Transaction>(super::const_sql(format!(
        "INSERT INTO transactions \
         (id, user_id, budget_id, budget_category_id, merchant_id, merchant_name, \
         description, amount, transaction_date, payment_method, notes) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
         RETURNING {TRANSACTION_COLUMNS}"
    )))
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(payload.budget_id)
    .bind(payload.budget_category_id)
    .bind(merchant.as_ref().map(|merchant| merchant.id))
    .bind(merchant.as_ref().map(|merchant| merchant.name.as_str()))
    .bind(payload.description)
    .bind(payload.amount)
    .bind(payload.transaction_date)
    .bind(payload.payment_method)
    .bind(payload.notes)
    .fetch_one(&mut *transaction)
    .await?;
    insert_items(&mut transaction, created.id, items).await?;
    transaction.commit().await?;
    Ok(created)
}

/// Updates a transaction the user owns under a row lock (`FOR UPDATE`); when
/// items are supplied the old items are replaced wholesale and the caller must
/// pass the recalculated amount. Returns `None` if not found or not owned.
pub async fn update_transaction(
    pool: &PgPool,
    user_id: Uuid,
    id: Uuid,
    payload: &NewTransaction<'_>,
    items: Option<&[NewTransactionItem]>,
) -> Result<Option<Transaction>, AppError> {
    let mut transaction = pool.begin().await?;
    let existing = sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM transactions WHERE id = $1 AND user_id = $2 FOR UPDATE",
    )
    .bind(id)
    .bind(user_id)
    .fetch_optional(&mut *transaction)
    .await?;
    if existing.is_none() {
        transaction.commit().await?;
        return Ok(None);
    }

    let merchant = resolve_merchant(&mut transaction, user_id, payload.merchant_name).await?;
    let updated = sqlx::query_as::<_, Transaction>(super::const_sql(format!(
        "UPDATE transactions SET budget_id = $3, budget_category_id = $4, merchant_id = $5, \
         merchant_name = $6, description = $7, amount = $8, transaction_date = $9, \
         payment_method = $10, notes = $11, updated_at = NOW() \
         WHERE id = $1 AND user_id = $2 RETURNING {TRANSACTION_COLUMNS}"
    )))
    .bind(id)
    .bind(user_id)
    .bind(payload.budget_id)
    .bind(payload.budget_category_id)
    .bind(merchant.as_ref().map(|merchant| merchant.id))
    .bind(merchant.as_ref().map(|merchant| merchant.name.as_str()))
    .bind(payload.description)
    .bind(payload.amount)
    .bind(payload.transaction_date)
    .bind(payload.payment_method)
    .bind(payload.notes)
    .fetch_one(&mut *transaction)
    .await?;

    if let Some(items) = items {
        sqlx::query("DELETE FROM transaction_items WHERE transaction_id = $1")
            .bind(id)
            .execute(&mut *transaction)
            .await?;
        insert_items(&mut transaction, id, items).await?;
    }

    transaction.commit().await?;
    Ok(Some(updated))
}

/// Deletes a transaction only when it belongs to the user; returns `true` if a row was removed.
pub async fn delete_owned(pool: &PgPool, user_id: Uuid, id: Uuid) -> Result<bool, AppError> {
    let result = sqlx::query("DELETE FROM transactions WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user_id)
        .execute(pool)
        .await
        .map_err(AppError::from)?;
    Ok(result.rows_affected() > 0)
}

/// Finds or creates the user's merchant for a normalized name (lowercased
/// squished text) so "Aldi" and " aldi " share one row, bumping `updated_at` on
/// reuse. Blank or missing names resolve to no merchant.
async fn resolve_merchant(
    transaction: &mut SqlxTransaction<'_, Postgres>,
    user_id: Uuid,
    merchant_name: Option<&str>,
) -> Result<Option<Merchant>, AppError> {
    let Some(merchant_name) = merchant_name else {
        return Ok(None);
    };
    let name = squish(merchant_name);
    if name.is_empty() {
        return Ok(None);
    }
    let normalized_name = name.to_lowercase();
    sqlx::query_as::<_, Merchant>(super::const_sql(format!(
        "INSERT INTO merchants (id, user_id, name, normalized_name) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (user_id, normalized_name) DO UPDATE SET updated_at = NOW() \
         RETURNING {MERCHANT_COLUMNS}"
    )))
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(&name)
    .bind(&normalized_name)
    .fetch_one(&mut **transaction)
    .await
    .map(Some)
    .map_err(AppError::from)
}

/// Inserts line items with sequential `position` values inside the caller's transaction.
async fn insert_items(
    transaction: &mut SqlxTransaction<'_, Postgres>,
    transaction_id: Uuid,
    items: &[NewTransactionItem],
) -> Result<(), AppError> {
    for (position, item) in items.iter().enumerate() {
        sqlx::query(
            "INSERT INTO transaction_items \
             (id, transaction_id, name, normalized_name, quantity, unit_price, line_total, position) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(Uuid::new_v4())
        .bind(transaction_id)
        .bind(&item.name)
        .bind(&item.normalized_name)
        .bind(item.quantity)
        .bind(item.unit_price)
        .bind(item.line_total)
        .bind(position as i32)
        .execute(&mut **transaction)
        .await?;
    }
    Ok(())
}

/// Collapses runs of whitespace into single spaces, trimming the ends.
pub fn squish(value: &str) -> String {
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}
