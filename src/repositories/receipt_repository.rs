use rust_decimal::Decimal;
use uuid::Uuid;

use crate::{
    errors::AppError,
    models::budget::{Receipt, ReceiptItem},
};

const RECEIPT_COLUMNS: &str = "id, user_id, storage_key, original_filename, mime_type, \
    file_size_bytes, ocr_raw_text, extracted_data, status, error_message, \
    ocr_attempts, ocr_last_attempt_at, budget_id, user_description, user_notes, \
    uploaded_at, processed_at, reviewed_at, created_at, updated_at";

const RECEIPT_ITEM_COLUMNS: &str =
    "id, receipt_id, name, quantity, unit_price, line_total, created_at";

/// Everything needed to insert a new receipt row.
pub struct NewReceipt<'a> {
    pub storage_key: &'a str,
    pub original_filename: &'a str,
    pub mime_type: &'a str,
    pub file_size_bytes: i64,
    /// The budget the uploader chose, if any.
    pub budget_id: Option<Uuid>,
    pub user_description: Option<&'a str>,
    pub user_notes: Option<&'a str>,
}

/// Creates a new receipt record in pending status, storing the uploader's
/// chosen budget and pre-fill details.
pub async fn create(
    pool: &sqlx::PgPool,
    user_id: Uuid,
    new: NewReceipt<'_>,
) -> Result<Receipt, AppError> {
    sqlx::query_as::<_, Receipt>(super::const_sql(format!(
        "INSERT INTO receipts \
         (id, user_id, storage_key, original_filename, mime_type, file_size_bytes, \
          status, budget_id, user_description, user_notes, uploaded_at) \
         VALUES ($1, $2, $3, $4, $5, $6, 'pending', $7, $8, $9, NOW()) \
         RETURNING {}",
        RECEIPT_COLUMNS
    )))
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(new.storage_key)
    .bind(new.original_filename)
    .bind(new.mime_type)
    .bind(new.file_size_bytes)
    .bind(new.budget_id)
    .bind(new.user_description)
    .bind(new.user_notes)
    .fetch_one(pool)
    .await
    .map_err(AppError::from)
}

/// Finds a receipt by ID, scoped to the user.
pub async fn find_owned(
    pool: &sqlx::PgPool,
    user_id: Uuid,
    id: Uuid,
) -> Result<Option<Receipt>, AppError> {
    sqlx::query_as::<_, Receipt>(super::const_sql(format!(
        "SELECT {} FROM receipts WHERE id = $1 AND user_id = $2",
        RECEIPT_COLUMNS
    )))
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Counts the receipts the user has uploaded since the start of the current
/// calendar month — the basis for the monthly upload quota.
pub async fn count_uploaded_this_month(
    pool: &sqlx::PgPool,
    user_id: Uuid,
) -> Result<i64, AppError> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM receipts \
         WHERE user_id = $1 AND uploaded_at >= date_trunc('month', NOW())",
    )
    .bind(user_id)
    .fetch_one(pool)
    .await
    .map_err(AppError::from)
}

/// Lists all receipts for a user, newest first, optionally filtered to a set
/// of statuses (empty slice = no status filter).
pub async fn list_for_user(
    pool: &sqlx::PgPool,
    user_id: Uuid,
    statuses: &[&str],
    limit: i64,
    offset: i64,
) -> Result<Vec<Receipt>, AppError> {
    let mut query = format!(
        "SELECT {} FROM receipts WHERE user_id = $1",
        RECEIPT_COLUMNS
    );
    let mut param_count = 1;

    if !statuses.is_empty() {
        param_count += 1;
        query.push_str(&format!(" AND status = ANY(${})", param_count));
    }

    param_count += 1;
    query.push_str(&format!(
        " ORDER BY uploaded_at DESC LIMIT ${}",
        param_count
    ));
    param_count += 1;
    query.push_str(&format!(" OFFSET ${}", param_count));

    let mut query_builder = sqlx::query_as::<_, Receipt>(sqlx::AssertSqlSafe(query)).bind(user_id);

    if !statuses.is_empty() {
        query_builder = query_builder.bind(statuses);
    }

    query_builder = query_builder.bind(limit).bind(offset);

    query_builder.fetch_all(pool).await.map_err(AppError::from)
}

/// Counts receipts for a user, optionally filtered to a set of statuses.
pub async fn count_for_user(
    pool: &sqlx::PgPool,
    user_id: Uuid,
    statuses: &[&str],
) -> Result<i64, AppError> {
    let mut query = "SELECT COUNT(*) FROM receipts WHERE user_id = $1".to_string();
    let mut param_count = 1;

    if !statuses.is_empty() {
        param_count += 1;
        query.push_str(&format!(" AND status = ANY(${})", param_count));
    }

    let mut query_builder = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(query)).bind(user_id);

    if !statuses.is_empty() {
        query_builder = query_builder.bind(statuses);
    }

    query_builder.fetch_one(pool).await.map_err(AppError::from)
}

/// Updates the receipt with OCR results.
pub async fn update_with_ocr(
    pool: &sqlx::PgPool,
    id: Uuid,
    user_id: Uuid,
    ocr_raw_text: &str,
    extracted_data: &serde_json::Value,
) -> Result<Option<Receipt>, AppError> {
    sqlx::query_as::<_, Receipt>(super::const_sql(format!(
        "UPDATE receipts SET \
         ocr_raw_text = $3, \
         extracted_data = $4, \
         status = 'extracted', \
         processed_at = NOW(), \
         updated_at = NOW() \
         WHERE id = $1 AND user_id = $2 \
         RETURNING {}",
        RECEIPT_COLUMNS
    )))
    .bind(id)
    .bind(user_id)
    .bind(ocr_raw_text)
    .bind(extracted_data)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Updates the receipt status to reviewed/confirmed.
pub async fn confirm(pool: &sqlx::PgPool, user_id: Uuid, id: Uuid) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE receipts SET status = 'confirmed', reviewed_at = NOW(), updated_at = NOW() \
         WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(user_id)
    .execute(pool)
    .await
    .map_err(AppError::from)?;
    Ok(())
}

/// Marks a receipt as discarded (user rejected the extraction).
pub async fn discard(pool: &sqlx::PgPool, user_id: Uuid, id: Uuid) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE receipts SET status = 'discarded', updated_at = NOW() \
         WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(user_id)
    .execute(pool)
    .await
    .map_err(AppError::from)?;
    Ok(())
}

/// Marks a receipt as failed with an error message.
pub async fn mark_failed(
    pool: &sqlx::PgPool,
    id: Uuid,
    user_id: Uuid,
    error_message: &str,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE receipts SET status = 'failed', error_message = $3, updated_at = NOW() \
         WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(user_id)
    .bind(error_message)
    .execute(pool)
    .await
    .map_err(AppError::from)?;
    Ok(())
}

/// Increments the OCR attempt counter and records the attempt timestamp.
pub async fn increment_ocr_attempts(
    pool: &sqlx::PgPool,
    id: Uuid,
    user_id: Uuid,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE receipts SET \
         ocr_attempts = ocr_attempts + 1, \
         ocr_last_attempt_at = NOW(), \
         updated_at = NOW() \
         WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(user_id)
    .execute(pool)
    .await
    .map_err(AppError::from)?;
    Ok(())
}

/// Updates the receipt status.
pub async fn update_status(
    pool: &sqlx::PgPool,
    id: Uuid,
    user_id: Uuid,
    status: &str,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE receipts SET status = $3, updated_at = NOW() WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(user_id)
    .bind(status)
    .execute(pool)
    .await
    .map_err(AppError::from)?;
    Ok(())
}

/// Creates a receipt item.
pub async fn create_item(
    pool: &sqlx::PgPool,
    receipt_id: Uuid,
    name: &str,
    quantity: Decimal,
    unit_price: Decimal,
) -> Result<ReceiptItem, AppError> {
    let line_total = (quantity * unit_price).round_dp(2);
    sqlx::query_as::<_, ReceiptItem>(super::const_sql(format!(
        "INSERT INTO receipt_items (id, receipt_id, name, quantity, unit_price, line_total) \
         VALUES ($1, $2, $3, $4, $5, $6) RETURNING {}",
        RECEIPT_ITEM_COLUMNS
    )))
    .bind(Uuid::new_v4())
    .bind(receipt_id)
    .bind(name)
    .bind(quantity)
    .bind(unit_price)
    .bind(line_total)
    .fetch_one(pool)
    .await
    .map_err(AppError::from)
}

/// Finds all items for a receipt.
pub async fn find_items_by_receipt(
    pool: &sqlx::PgPool,
    receipt_id: Uuid,
) -> Result<Vec<ReceiptItem>, AppError> {
    sqlx::query_as::<_, ReceiptItem>(
        "SELECT id, receipt_id, name, quantity, unit_price, line_total, created_at \
         FROM receipt_items WHERE receipt_id = $1 ORDER BY created_at",
    )
    .bind(receipt_id)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Links a receipt to a transaction after user confirmation.
pub async fn link_transaction(
    pool: &sqlx::PgPool,
    receipt_id: Uuid,
    transaction_id: Uuid,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO receipt_transactions (id, receipt_id, transaction_id) \
         VALUES ($1, $2, $3) \
         ON CONFLICT (receipt_id, transaction_id) DO NOTHING",
    )
    .bind(Uuid::new_v4())
    .bind(receipt_id)
    .bind(transaction_id)
    .execute(pool)
    .await
    .map_err(AppError::from)?;
    Ok(())
}

/// Finds the transaction linked to a receipt.
pub async fn find_transaction_for_receipt(
    pool: &sqlx::PgPool,
    receipt_id: Uuid,
) -> Result<Option<Uuid>, AppError> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT transaction_id FROM receipt_transactions WHERE receipt_id = $1",
    )
    .bind(receipt_id)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Deletes a receipt owned by the user.
pub async fn delete(pool: &sqlx::PgPool, user_id: Uuid, id: Uuid) -> Result<bool, AppError> {
    let result = sqlx::query("DELETE FROM receipts WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user_id)
        .execute(pool)
        .await
        .map_err(AppError::from)?;
    Ok(result.rows_affected() > 0)
}
