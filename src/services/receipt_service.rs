use std::str::FromStr;

use rust_decimal::Decimal;
use sqlx::PgPool;
use time::OffsetDateTime;
use tokio;
use uuid::Uuid;

use crate::{
    dto::{
        budget::{
            MerchantResponse, ReceiptConfirmResponse, ReceiptDiscardResponse,
            ReceiptFormOptionsData, ReceiptItemResponse, ReceiptListQuery, ReceiptResponse,
            ReceiptUploadResponse, TransactionCreateRequest, TransactionItemInput,
        },
        common::PaginationMeta,
        validation::{format_money, parse_date},
    },
    errors::AppError,
    models::budget::Receipt,
    repositories::{
        budget_repository, category_repository, receipt_repository, transaction_repository,
    },
    services::{
        app_settings_service, ocr_service, presenters, storage_service, transaction_service,
    },
};

const ALLOWED_MIME_TYPES: &[&str] = &["image/jpeg", "image/png", "image/webp", "application/pdf"];
const MAX_FILE_SIZE: i64 = 10 * 1024 * 1024; // 10 MB

/// Receipts one user may upload per calendar month, so the upload endpoint
/// can't be abused as free file storage (or as an unbounded AI-call budget).
const RECEIPT_MONTHLY_QUOTA: i64 = 50;

/// Maximum allowed gap between the sum of line-item totals and the entered
/// receipt total before confirmation is rejected as inconsistent (0.50).
const LINE_ITEM_TOLERANCE: Decimal = Decimal::from_parts(50, 0, 0, false, 2);

/// Builds a single-field validation error (HTTP 422) carrying one message.
fn validation_error(field: &str, message: impl Into<String>) -> AppError {
    AppError::Validation(std::collections::BTreeMap::from([(
        field.to_owned(),
        vec![message.into()],
    )]))
}

/// Sniffs the real content type of an upload from its leading magic bytes.
///
/// The declared multipart content-type is client-controlled, so uploads are
/// also identified by their content: JPEG (`FF D8 FF`), PNG (`89 50 4E 47`),
/// WebP (`RIFF` + `WEBP`), or PDF (`%PDF`). Returns `None` for any other
/// content.
pub fn sniff_mime_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some("image/jpeg");
    }
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        return Some("image/png");
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && bytes[8..12] == *b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"%PDF") {
        return Some("application/pdf");
    }
    None
}

/// Validates an uploaded receipt before it is stored: the declared MIME type
/// must be allow-listed, the size bounded, and the actual file content (magic
/// bytes) must be recognizable and agree with the declared type. Never maps to
/// a 500 — every failure is a 422 validation error on the `file` field.
pub fn validate_uploaded_file(
    mime_type: &str,
    file_size: i64,
    file_data: &[u8],
) -> Result<(), AppError> {
    if !ALLOWED_MIME_TYPES.contains(&mime_type) {
        return Err(validation_error(
            "file",
            "File must be JPEG, PNG, WebP, or PDF",
        ));
    }
    if file_size > MAX_FILE_SIZE {
        return Err(validation_error("file", "File size must not exceed 10 MB"));
    }
    if file_size <= 0 {
        return Err(validation_error("file", "File cannot be empty"));
    }

    let sniffed = sniff_mime_type(file_data).ok_or_else(|| {
        validation_error(
            "file",
            "File content is not a recognizable JPEG, PNG, WebP, or PDF",
        )
    })?;
    if sniffed != mime_type {
        return Err(validation_error(
            "file",
            format!(
                "File content looks like {} but was declared as {}; please re-upload the original file",
                sniffed, mime_type
            ),
        ));
    }
    Ok(())
}

/// Generates a storage key for the uploaded file.
fn generate_storage_key(user_id: Uuid, original_filename: &str) -> String {
    let extension = original_filename
        .split('.')
        .next_back()
        .unwrap_or("bin")
        .to_lowercase();
    format!("receipts/{}/{}.{}", user_id, Uuid::new_v4(), extension)
}

/// Uploads a receipt file and creates a pending receipt record, storing the
/// uploader's chosen budget and pre-fill details so the review form always
/// starts from them.
#[allow(clippy::too_many_arguments)]
pub async fn upload_receipt(
    pool: &PgPool,
    user_id: Uuid,
    original_filename: String,
    mime_type: String,
    file_size_bytes: i64,
    file_data: Vec<u8>,
    budget_id: Option<Uuid>,
    user_description: Option<String>,
    user_notes: Option<String>,
) -> Result<ReceiptUploadResponse, AppError> {
    validate_uploaded_file(&mime_type, file_size_bytes, &file_data)?;

    // Monthly quota: bounds storage growth and, transitively, AI extraction
    // calls (at most MAX_OCR_ATTEMPTS per receipt). The limit is admin-editable.
    let monthly_quota = app_settings_service::get_i64(pool, "receipt_monthly_quota")
        .await
        .unwrap_or(RECEIPT_MONTHLY_QUOTA);
    let uploaded_this_month = receipt_repository::count_uploaded_this_month(pool, user_id).await?;
    if uploaded_this_month >= monthly_quota {
        return Err(validation_error(
            "receipt",
            format!(
                "Monthly receipt limit reached ({}). Try again next month or delete receipts you no longer need.",
                monthly_quota
            ),
        ));
    }

    // The chosen budget must exist and belong to the uploader.
    if let Some(id) = budget_id {
        budget_repository::find_owned(pool, user_id, id)
            .await?
            .ok_or_else(|| validation_error("budget_id", "Budget not found"))?;
    }

    // Trim the pre-fill text; empty becomes None. Length limits mirror the
    // transaction validation so confirm can never trip on them.
    let user_description = user_description
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if user_description
        .as_deref()
        .is_some_and(|value| value.chars().count() > 255)
    {
        return Err(validation_error(
            "description",
            "Must be 255 characters or fewer",
        ));
    }
    let user_notes = user_notes
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    if user_notes
        .as_deref()
        .is_some_and(|value| value.chars().count() > 2000)
    {
        return Err(validation_error(
            "notes",
            "Must be 2000 characters or fewer",
        ));
    }

    let storage_key = generate_storage_key(user_id, &original_filename);

    // Store the file through the configured storage provider (local disk by
    // default; any S3-compatible bucket in production).
    storage_service::storage_provider()?
        .put(&storage_key, &file_data)
        .await?;

    let receipt = receipt_repository::create(
        pool,
        user_id,
        receipt_repository::NewReceipt {
            storage_key: &storage_key,
            original_filename: &original_filename,
            mime_type: &mime_type,
            file_size_bytes,
            budget_id,
            user_description: user_description.as_deref(),
            user_notes: user_notes.as_deref(),
        },
    )
    .await?;

    // Kick off OCR processing in the background so the upload returns immediately.
    // The receipt starts as 'pending'; process_receipt moves it to 'processing'.
    let pool = pool.clone();
    let receipt_id = receipt.id;
    tokio::spawn(async move {
        if let Err(e) = ocr_service::process_receipt(&pool, receipt_id, user_id).await {
            tracing::error!("OCR processing failed for receipt {}: {}", receipt_id, e);
        }
    });

    Ok(ReceiptUploadResponse {
        id: receipt.id,
        status: receipt.status.clone(),
        message: "Receipt uploaded successfully. Processing will begin shortly.".to_owned(),
    })
}

/// Maps the API's coarse status filter to the raw receipt statuses it covers.
///
/// The UI shows five pipeline stages rather than the raw per-row statuses:
/// "processing" groups queued and running OCR work, "review" groups extracted
/// data waiting for the user, and the rest map to their terminal state.
/// An empty returned slice means "no status filter".
fn status_filter_group(status: Option<&str>) -> Result<Vec<&'static str>, AppError> {
    let Some(status) = status else {
        return Ok(Vec::new());
    };
    match status {
        "processing" => Ok(vec!["pending", "processing"]),
        "review" => Ok(vec!["extracted", "reviewed"]),
        "confirmed" => Ok(vec!["confirmed"]),
        "discarded" => Ok(vec!["discarded"]),
        "failed" => Ok(vec!["failed"]),
        other => Err(validation_error(
            "status",
            format!(
                "Unknown status filter '{}'. Expected one of: processing, review, confirmed, discarded, failed",
                other
            ),
        )),
    }
}

/// Lists receipts for a user with pagination and optional status filter.
pub async fn list_receipts(
    pool: &PgPool,
    user_id: Uuid,
    query: ReceiptListQuery,
) -> Result<(Vec<ReceiptResponse>, PaginationMeta), AppError> {
    let page = query.page.unwrap_or(1);
    let page_size = query.page_size.unwrap_or(20);
    let offset = i64::from(page - 1) * i64::from(page_size);
    let limit = i64::from(page_size);

    let status_filter = status_filter_group(query.status.as_deref())?;

    let receipts =
        receipt_repository::list_for_user(pool, user_id, &status_filter, limit, offset).await?;
    let total_items = receipt_repository::count_for_user(pool, user_id, &status_filter).await?;
    let budget_names = resolve_budget_names(pool, &receipts).await?;

    let mut responses = Vec::with_capacity(receipts.len());
    for receipt in receipts {
        let items = if receipt.status == "extracted" || receipt.status == "confirmed" {
            Some(get_receipt_items(pool, receipt.id).await?)
        } else {
            None
        };

        let transaction_id = if receipt.status == "confirmed" {
            receipt_repository::find_transaction_for_receipt(pool, receipt.id).await?
        } else {
            None
        };

        let budget_name = receipt
            .budget_id
            .and_then(|id| budget_names.get(&id).cloned());
        responses.push(map_receipt_response(
            receipt,
            items,
            transaction_id,
            budget_name,
        ));
    }

    Ok((responses, PaginationMeta::new(page, page_size, total_items)))
}

/// Gets a single receipt with OCR results and items.
pub async fn get_receipt(
    pool: &PgPool,
    user_id: Uuid,
    receipt_id: Uuid,
) -> Result<ReceiptResponse, AppError> {
    let receipt = receipt_repository::find_owned(pool, user_id, receipt_id)
        .await?
        .ok_or(AppError::NotFound)?;

    let items = if receipt.status == "extracted" || receipt.status == "confirmed" {
        Some(get_receipt_items(pool, receipt.id).await?)
    } else {
        None
    };

    let transaction_id = if receipt.status == "confirmed" {
        receipt_repository::find_transaction_for_receipt(pool, receipt.id).await?
    } else {
        None
    };

    let budget_name = match receipt.budget_id {
        Some(id) => budget_repository::find_names_by_ids(pool, &[id])
            .await?
            .into_iter()
            .next()
            .map(|(_, name)| name),
        None => None,
    };

    Ok(map_receipt_response(
        receipt,
        items,
        transaction_id,
        budget_name,
    ))
}

/// Confirms a receipt extraction and creates a transaction.
///
/// Uses the user-reviewed (and possibly corrected) values from `payload`
/// rather than the raw AI suggestion stored in `extracted_data`.
pub async fn confirm_receipt(
    pool: &PgPool,
    user_id: Uuid,
    receipt_id: Uuid,
    payload: &TransactionCreateRequest,
) -> Result<ReceiptConfirmResponse, AppError> {
    let receipt = receipt_repository::find_owned(pool, user_id, receipt_id)
        .await?
        .ok_or(AppError::NotFound)?;

    // "failed" receipts confirm through manual entry: every AI provider failed,
    // so the user reads the receipt themselves and types the values.
    if receipt.status != "extracted" && receipt.status != "failed" {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "receipt".to_owned(),
            vec!["Only receipts in 'extracted' or 'failed' status can be confirmed".to_owned()],
        )])));
    }

    // The normal path requires an extraction to exist; the manual path
    // (status "failed") starts from an empty form instead.
    if receipt.status == "extracted" && receipt.extracted_data.is_none() {
        return Err(AppError::Internal);
    }

    // Use user-selected budget and category from the payload
    let budget = payload.budget_id.ok_or_else(|| {
        AppError::Validation(std::collections::BTreeMap::from([(
            "budget".to_owned(),
            vec!["No active budget found. Please create a budget first.".to_owned()],
        )]))
    })?;
    let budget_category_id = payload.budget_category_id.ok_or_else(|| {
        AppError::Validation(std::collections::BTreeMap::from([(
            "category".to_owned(),
            vec!["No active category found.".to_owned()],
        )]))
    })?;

    // Build items from user-corrected payload, falling back to extracted data
    let items_data: Vec<TransactionItemInput> = match &payload.items {
        Some(items) => items
            .iter()
            .map(|item| TransactionItemInput {
                name: item.name.clone(),
                quantity: item.quantity.clone(),
                unit_price: item.unit_price.clone(),
            })
            .collect(),
        // Manual confirmation (status "failed") has no extraction to fall back
        // on — the stated amount alone defines the expense.
        None => receipt
            .extracted_data
            .as_ref()
            .and_then(|data| data.get("items"))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|item| TransactionItemInput {
                        name: item
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_owned(),
                        quantity: item
                            .get("quantity")
                            .and_then(|v| v.as_str())
                            .unwrap_or("1")
                            .to_owned(),
                        unit_price: item
                            .get("unit_price")
                            .and_then(|v| v.as_str())
                            .unwrap_or("0")
                            .to_owned(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
    };

    // Consistency checks: the reviewed values must form a positive total, and
    // item rows must agree with the entered total before anything is recorded.
    let confirmed_amount = resolve_confirmed_amount(&items_data, payload.amount.as_deref())?;

    // Duplicate guard: the same merchant, date, and amount may already have
    // been recorded (e.g. a double confirm). The user can override with
    // `force: true` in the confirm request.
    if !payload.force.unwrap_or(false) {
        let transaction_date = parse_date(payload.transaction_date.trim())
            .ok_or_else(|| validation_error("transaction_date", "Must be a valid date"))?;
        if let Some(existing_id) = transaction_repository::find_duplicate(
            pool,
            user_id,
            payload.merchant_name.as_deref(),
            transaction_date,
            confirmed_amount,
        )
        .await?
        {
            return Err(validation_error(
                "receipt",
                format!(
                    "You may have already recorded this receipt: transaction {} has the same \
                     merchant, date, and amount. Retry with force enabled to add it anyway.",
                    existing_id
                ),
            ));
        }
    }

    // Create transaction using user-corrected values
    let transaction = transaction_service::create(
        pool,
        user_id,
        &crate::dto::budget::TransactionCreateRequest {
            budget_id: Some(budget),
            budget_category_id: Some(budget_category_id),
            merchant_name: payload.merchant_name.clone(),
            description: payload.description.clone(),
            amount: payload.amount.clone(),
            transaction_date: payload.transaction_date.clone(),
            payment_method: payload.payment_method.clone(),
            notes: payload.notes.clone(),
            items: Some(items_data),
            // `force` only guards the receipt confirmation path above; the
            // nested transaction creation never bypasses its own checks.
            force: None,
        },
    )
    .await?;

    // Link receipt to transaction
    receipt_repository::link_transaction(pool, receipt_id, transaction.id).await?;

    // Update receipt status
    receipt_repository::confirm(pool, user_id, receipt_id).await?;

    Ok(ReceiptConfirmResponse {
        receipt_id,
        transaction_id: transaction.id,
        message: "Receipt confirmed and transaction created.".to_owned(),
    })
}

/// Resolves and validates the amount a confirmed receipt will record.
///
/// When item rows are present the transaction amount is their summed,
/// rounded line totals (mirroring `transaction_service::create`); otherwise
/// the explicit amount is used. Two checks are enforced so an inconsistent
/// review form is rejected with a 422 instead of being silently accepted:
///
/// * the effective amount must be greater than zero, and
/// * when both item rows and an explicit total are present they must agree
///   within [`LINE_ITEM_TOLERANCE`] (0.50).
///
/// Returns the amount that will be recorded on the transaction.
fn resolve_confirmed_amount(
    items: &[TransactionItemInput],
    amount: Option<&str>,
) -> Result<Decimal, AppError> {
    let stated_amount = amount
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(Decimal::from_str)
        .transpose()
        .map_err(|_| validation_error("amount", "Must be a valid number"))?;

    let items_total = transaction_service::items_total(items);
    let effective_amount = if items.is_empty() {
        stated_amount.ok_or_else(|| validation_error("amount", "Must be provided"))?
    } else {
        items_total
    };

    if effective_amount <= Decimal::ZERO {
        return Err(validation_error(
            "amount",
            "Receipt total must be greater than zero",
        ));
    }

    // Only comparable when the review form supplied both a total and item rows.
    if let (Some(stated), false) = (stated_amount, items.is_empty()) {
        let difference = (items_total - stated).abs();
        if difference > LINE_ITEM_TOLERANCE {
            return Err(validation_error(
                "amount",
                format!(
                    "Line items total {} but the entered total is {} (difference {}). \
                     Please review the receipt values before confirming.",
                    format_money(items_total),
                    format_money(stated),
                    format_money(difference),
                ),
            ));
        }
    }

    Ok(effective_amount)
}

/// Discards a receipt extraction.
pub async fn discard_receipt(
    pool: &PgPool,
    user_id: Uuid,
    receipt_id: Uuid,
) -> Result<ReceiptDiscardResponse, AppError> {
    let receipt = receipt_repository::find_owned(pool, user_id, receipt_id)
        .await?
        .ok_or(AppError::NotFound)?;

    if receipt.status == "confirmed" {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "receipt".to_owned(),
            vec!["Cannot discard a confirmed receipt".to_owned()],
        )])));
    }

    receipt_repository::discard(pool, user_id, receipt_id).await?;

    Ok(ReceiptDiscardResponse {
        receipt_id,
        status: "discarded".to_owned(),
        message: "Receipt discarded.".to_owned(),
    })
}

/// Gets the file path for downloading a receipt.
/// Loads the receipt file bytes plus its display filename and MIME type.
pub async fn get_receipt_file(
    pool: &PgPool,
    user_id: Uuid,
    receipt_id: Uuid,
) -> Result<(Vec<u8>, String, String), AppError> {
    let receipt = receipt_repository::find_owned(pool, user_id, receipt_id)
        .await?
        .ok_or(AppError::NotFound)?;

    let file_data = storage_service::storage_provider()?
        .get(&receipt.storage_key)
        .await?;

    Ok((file_data, receipt.original_filename, receipt.mime_type))
}

/// Helper to get receipt items.
async fn get_receipt_items(
    pool: &PgPool,
    receipt_id: Uuid,
) -> Result<Vec<ReceiptItemResponse>, AppError> {
    let items = receipt_repository::find_items_by_receipt(pool, receipt_id).await?;
    Ok(items
        .into_iter()
        .map(|item| ReceiptItemResponse {
            id: item.id,
            name: item.name,
            quantity: format_quantity(item.quantity),
            unit_price: format_money(item.unit_price),
            line_total: format_money(item.line_total),
        })
        .collect())
}

/// Maps a receipt model to its response DTO.
fn map_receipt_response(
    receipt: Receipt,
    items: Option<Vec<ReceiptItemResponse>>,
    transaction_id: Option<Uuid>,
    budget_name: Option<String>,
) -> ReceiptResponse {
    ReceiptResponse {
        id: receipt.id,
        original_filename: receipt.original_filename,
        mime_type: receipt.mime_type,
        file_size_bytes: receipt.file_size_bytes,
        ocr_raw_text: receipt.ocr_raw_text,
        extracted_data: receipt.extracted_data,
        status: receipt.status,
        error_message: receipt.error_message,
        budget_id: receipt.budget_id,
        budget_name,
        user_description: receipt.user_description,
        user_notes: receipt.user_notes,
        uploaded_at: format_timestamp(receipt.uploaded_at),
        processed_at: receipt.processed_at.map(format_timestamp),
        reviewed_at: receipt.reviewed_at.map(format_timestamp),
        items,
        transaction_id,
    }
}

/// Resolves the budget names for a batch of receipts in one query.
async fn resolve_budget_names(
    pool: &PgPool,
    receipts: &[Receipt],
) -> Result<std::collections::HashMap<Uuid, String>, AppError> {
    let ids: Vec<Uuid> = receipts.iter().filter_map(|r| r.budget_id).collect();
    if ids.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let pairs = budget_repository::find_names_by_ids(pool, &ids).await?;
    Ok(pairs.into_iter().collect())
}

/// Formats a timestamp as ISO string.
fn format_timestamp(value: OffsetDateTime) -> String {
    value
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

/// Formats a quantity as string.
fn format_quantity(value: Decimal) -> String {
    format!("{}", value.normalize())
}

/// Deletes a receipt and its file (only if not linked to a transaction).
pub async fn delete_receipt(
    pool: &PgPool,
    user_id: Uuid,
    receipt_id: Uuid,
) -> Result<(), AppError> {
    let receipt = receipt_repository::find_owned(pool, user_id, receipt_id)
        .await?
        .ok_or(AppError::NotFound)?;

    // Check if linked to a transaction
    let linked_transaction =
        receipt_repository::find_transaction_for_receipt(pool, receipt_id).await?;
    if linked_transaction.is_some() {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "receipt".to_owned(),
            vec!["Cannot delete receipt linked to a transaction".to_owned()],
        )])));
    }

    // Delete file from storage (idempotent across providers)
    storage_service::storage_provider()?
        .delete(&receipt.storage_key)
        .await?;

    // Delete from database
    receipt_repository::delete(pool, user_id, receipt_id).await?;

    Ok(())
}

/// Returns budgets, active categories, and saved merchants for the receipt
/// review form.
pub async fn receipt_form_options(
    pool: &PgPool,
    user_id: Uuid,
) -> Result<ReceiptFormOptionsData, AppError> {
    let budgets = budget_repository::list_for_user(pool, user_id)
        .await?
        .iter()
        .map(presenters::budget_response)
        .collect();
    let categories = category_repository::list_active_for_user(pool, user_id)
        .await?
        .iter()
        .map(presenters::category_response)
        .collect();
    let merchants = transaction_repository::list_merchants(pool, user_id)
        .await?
        .into_iter()
        .map(|merchant| MerchantResponse {
            id: merchant.id,
            name: merchant.name,
        })
        .collect();
    Ok(ReceiptFormOptionsData {
        budgets,
        categories,
        merchants,
    })
}

/// Triggers (or re-triggers) OCR processing for a receipt. Used by the
/// "Try again" action after a failed extraction.
pub async fn process_receipt(
    pool: &PgPool,
    user_id: Uuid,
    receipt_id: Uuid,
) -> Result<(), AppError> {
    ocr_service::process_receipt(pool, receipt_id, user_id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_decimal_macros::dec;

    fn item(name: &str, quantity: &str, unit_price: &str) -> TransactionItemInput {
        TransactionItemInput {
            name: name.to_owned(),
            quantity: quantity.to_owned(),
            unit_price: unit_price.to_owned(),
        }
    }

    #[test]
    fn sniff_detects_magic_bytes() {
        // JPEG: FF D8 FF
        assert_eq!(
            sniff_mime_type(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00]),
            Some("image/jpeg")
        );
        // PNG: 89 50 4E 47
        assert_eq!(
            sniff_mime_type(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A]),
            Some("image/png")
        );
        // PDF: %PDF
        assert_eq!(
            sniff_mime_type(b"%PDF-1.7 trailing"),
            Some("application/pdf")
        );
    }

    #[test]
    fn sniff_rejects_unknown_or_truncated_content() {
        assert_eq!(sniff_mime_type(b"GIF89a"), None);
        assert_eq!(sniff_mime_type(b"MZ\x90\x00"), None); // Windows executable
        assert_eq!(sniff_mime_type(&[]), None); // empty upload
        assert_eq!(sniff_mime_type(&[0xFF]), None); // truncated JPEG
        assert_eq!(sniff_mime_type(&[0xFF, 0xD8]), None); // still truncated
    }

    #[test]
    fn uploaded_file_accepts_matching_content() {
        let jpeg = [0xFFu8, 0xD8, 0xFF, 0xE0];
        let png = [0x89u8, b'P', b'N', b'G'];
        let pdf = b"%PDF-1.4".to_vec();
        assert!(validate_uploaded_file("image/jpeg", 4, &jpeg).is_ok());
        assert!(validate_uploaded_file("image/png", 4, &png).is_ok());
        assert!(validate_uploaded_file("application/pdf", 8, &pdf).is_ok());
    }

    #[test]
    fn uploaded_file_rejects_content_that_disagrees_with_declared_type() {
        let jpeg = [0xFFu8, 0xD8, 0xFF, 0xE0];
        // Declared PNG, actually JPEG (content-type spoofing).
        let error = validate_uploaded_file("image/png", 4, &jpeg).unwrap_err();
        assert!(matches!(error, AppError::Validation(_)));
        // Executable bytes masquerading as a PDF.
        assert!(validate_uploaded_file("application/pdf", 4, b"MZ\x90\x00").is_err());
    }

    #[test]
    fn uploaded_file_rejects_disallowed_or_empty_oversize() {
        let jpeg = [0xFFu8, 0xD8, 0xFF, 0xE0];
        // Unlisted declared type.
        assert!(validate_uploaded_file("text/plain", 4, &jpeg).is_err());
        // Empty and oversize uploads.
        assert!(validate_uploaded_file("image/jpeg", 0, &jpeg).is_err());
        assert!(validate_uploaded_file("image/jpeg", MAX_FILE_SIZE + 1, &jpeg).is_err());
    }

    #[test]
    fn confirmed_amount_accepts_items_and_total_within_tolerance() {
        let items = vec![item("Milk", "2", "3.50"), item("Bread", "1", "14.00")];
        // 21.00 items vs 21.00 total.
        assert_eq!(
            resolve_confirmed_amount(&items, Some("21.00")).unwrap(),
            dec!(21.00)
        );
        // 0.30 apart — inside the 0.50 tolerance.
        assert_eq!(
            resolve_confirmed_amount(&items, Some("21.30")).unwrap(),
            dec!(21.00)
        );
        // Exactly at the tolerance boundary is accepted.
        assert_eq!(
            resolve_confirmed_amount(&items, Some("21.50")).unwrap(),
            dec!(21.00)
        );
    }

    #[test]
    fn confirmed_amount_rejects_line_item_mismatch_beyond_tolerance() {
        let items = vec![item("Milk", "2", "3.50"), item("Bread", "1", "14.00")];
        // 0.51 apart — just past the tolerance.
        let error = resolve_confirmed_amount(&items, Some("21.51")).unwrap_err();
        let AppError::Validation(errors) = &error else {
            panic!("expected validation error, got {error:?}");
        };
        let messages = &errors["amount"];
        assert!(messages[0].contains("Line items total 21.00"));
        assert!(messages[0].contains("21.51"));

        // OCR misread the items badly (4.00 apart).
        assert!(resolve_confirmed_amount(&items, Some("25.00")).is_err());
    }

    #[test]
    fn confirmed_amount_uses_items_sum_when_no_total_is_entered() {
        let items = vec![item("Coffee", "3", "4.25")];
        assert_eq!(resolve_confirmed_amount(&items, None).unwrap(), dec!(12.75));
    }

    #[test]
    fn confirmed_amount_uses_stated_total_when_items_are_empty() {
        assert_eq!(
            resolve_confirmed_amount(&[], Some("12.34")).unwrap(),
            dec!(12.34)
        );
        // Missing total with no items is a validation error, not a 500.
        assert!(resolve_confirmed_amount(&[], None).is_err());
    }

    #[test]
    fn confirmed_amount_requires_positive_total() {
        // Extracted (untrusted) fallback items can carry zero prices.
        let zero_items = vec![item("Mystery item", "1", "0")];
        assert!(resolve_confirmed_amount(&zero_items, Some("0.00")).is_err());
        assert!(resolve_confirmed_amount(&zero_items, None).is_err());
        assert!(resolve_confirmed_amount(&[], Some("0.01")).is_ok());
    }

    #[test]
    fn sniff_detects_webp() {
        // WebP: "RIFF" header, "WEBP" at offset 8.
        let mut webp = Vec::new();
        webp.extend_from_slice(b"RIFF");
        webp.extend_from_slice(&[0x24, 0x08, 0x00, 0x00]);
        webp.extend_from_slice(b"WEBP");
        webp.extend_from_slice(b"VP8 \x00\x00\x00\x00");
        assert_eq!(sniff_mime_type(&webp), Some("image/webp"));
        // A truncated WebP (missing the RIFF size + WEBP tag) is rejected.
        assert_eq!(sniff_mime_type(b"RIFF\x24\x08\x00"), None);
    }
}
