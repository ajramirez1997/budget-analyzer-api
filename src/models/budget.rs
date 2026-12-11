use rust_decimal::Decimal;
use sqlx::FromRow;
use time::{Date, OffsetDateTime};
use uuid::Uuid;

/// A named budget the user can create any number of. Transactions reference
/// the budget by id and store their own amount, so editing or renaming a
/// budget never rewrites recorded spending. Archived budgets are hidden from
/// selectors for 30 days before a cleanup job removes the empty ones.
#[derive(Debug, Clone, FromRow)]
pub struct Budget {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub spending_limit: Decimal,
    pub currency: String,
    pub archived_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

/// A recurring expense rule: posts a transaction automatically on schedule.
#[derive(Debug, Clone, FromRow)]
pub struct RecurringRule {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub amount: Decimal,
    pub merchant_name: Option<String>,
    pub payment_method: String,
    pub budget_id: Uuid,
    pub budget_category_id: Uuid,
    pub cadence: String,
    pub weekday: Option<i16>,
    pub day_of_month: Option<i16>,
    pub yearly_month: Option<i16>,
    pub yearly_day: Option<i16>,
    pub start_date: Date,
    pub next_run_at: Date,
    pub last_posted_date: Option<Date>,
    pub is_active: bool,
    pub needs_attention: bool,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

/// A rule row joined with its user, for the scheduler's reminders and posting.
#[derive(Debug, Clone, FromRow)]
pub struct ScheduledRule {
    #[sqlx(flatten)]
    pub rule: RecurringRule,
    pub user_email: String,
    pub user_name: String,
}

#[derive(Debug, Clone, FromRow)]
pub struct BudgetCategory {
    pub id: Uuid,
    pub user_id: Option<Uuid>,
    pub name: String,
    pub color: String,
    pub icon: String,
    pub is_default: bool,
    pub is_active: bool,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, FromRow)]
pub struct Merchant {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub normalized_name: String,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, FromRow)]
pub struct Transaction {
    pub id: Uuid,
    pub user_id: Uuid,
    pub budget_id: Uuid,
    pub budget_category_id: Uuid,
    pub merchant_id: Option<Uuid>,
    pub merchant_name: Option<String>,
    pub description: String,
    pub amount: Decimal,
    pub transaction_date: Date,
    pub payment_method: String,
    pub notes: Option<String>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, FromRow)]
pub struct TransactionItem {
    pub id: Uuid,
    pub transaction_id: Uuid,
    pub name: String,
    pub normalized_name: String,
    pub quantity: Decimal,
    pub unit_price: Decimal,
    pub line_total: Decimal,
    pub position: i32,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, FromRow)]
pub struct Receipt {
    pub id: Uuid,
    pub user_id: Uuid,
    pub storage_key: String,
    pub original_filename: String,
    pub mime_type: String,
    pub file_size_bytes: i64,
    pub ocr_raw_text: Option<String>,
    pub extracted_data: Option<serde_json::Value>,
    pub status: String,
    pub error_message: Option<String>,
    pub ocr_attempts: i32,
    pub ocr_last_attempt_at: Option<OffsetDateTime>,
    /// The budget the uploader chose; review always starts from it.
    pub budget_id: Option<Uuid>,
    /// The uploader's expense description — authoritative over OCR/AI values.
    pub user_description: Option<String>,
    /// The uploader's notes — authoritative over OCR/AI values.
    pub user_notes: Option<String>,
    pub uploaded_at: OffsetDateTime,
    pub processed_at: Option<OffsetDateTime>,
    pub reviewed_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, FromRow)]
pub struct ReceiptItem {
    pub id: Uuid,
    pub receipt_id: Uuid,
    pub name: String,
    pub quantity: Decimal,
    pub unit_price: Decimal,
    pub line_total: Decimal,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, FromRow)]
pub struct ReceiptTransaction {
    pub id: Uuid,
    pub receipt_id: Uuid,
    pub transaction_id: Uuid,
    pub created_at: OffsetDateTime,
}
