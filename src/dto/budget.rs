use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::dto::auth::ValidateRequest;
use crate::dto::validation::{
    add_error, complete_validation, deserialize_decimal_string,
    deserialize_optional_decimal_string, validate_color, validate_currency, validate_date,
    validate_decimal, validate_icon, validate_optional_text, validate_required_text,
};

/// Creates a named budget. Users may keep any number of budgets; names are
/// unique per user.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BudgetCreateRequest {
    #[serde(default)]
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_decimal_string")]
    #[schema(value_type = String)]
    pub spending_limit: String,
    #[serde(default)]
    #[schema(value_type = String)]
    pub currency: String,
}

/// Updates a named budget. Transactions keep their own stored amounts, so
/// changing these values never rewrites recorded spending.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BudgetUpdateRequest {
    #[serde(default)]
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_decimal_string")]
    #[schema(value_type = String)]
    pub spending_limit: String,
    #[serde(default)]
    #[schema(value_type = String)]
    pub currency: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CategoryCreateRequest {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub icon: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CategoryUpdateRequest {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub color: String,
    #[serde(default)]
    pub icon: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TransactionItemInput {
    #[serde(default)]
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_decimal_string")]
    #[schema(value_type = String)]
    pub quantity: String,
    #[serde(default, deserialize_with = "deserialize_decimal_string")]
    #[schema(value_type = String)]
    pub unit_price: String,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TransactionCreateRequest {
    #[serde(default)]
    pub budget_id: Option<Uuid>,
    #[serde(default)]
    pub budget_category_id: Option<Uuid>,
    #[serde(default)]
    pub merchant_name: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default, deserialize_with = "deserialize_optional_decimal_string")]
    #[schema(value_type = Option<String>)]
    pub amount: Option<String>,
    #[serde(default)]
    #[schema(value_type = String)]
    pub transaction_date: String,
    #[serde(default)]
    pub payment_method: String,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub items: Option<Vec<TransactionItemInput>>,
    /// Only used by receipt confirmation: set `true` to record the receipt
    /// even when a transaction with the same merchant, date, and amount
    /// already exists. Ignored by direct transaction creation.
    #[serde(default)]
    pub force: Option<bool>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TransactionUpdateRequest {
    #[serde(default)]
    pub budget_id: Option<Uuid>,
    #[serde(default)]
    pub budget_category_id: Option<Uuid>,
    #[serde(default)]
    pub merchant_name: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default, deserialize_with = "deserialize_optional_decimal_string")]
    #[schema(value_type = Option<String>)]
    pub amount: Option<String>,
    #[serde(default)]
    #[schema(value_type = String)]
    pub transaction_date: String,
    #[serde(default)]
    pub payment_method: String,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub items: Option<Vec<TransactionItemInput>>,
}

impl ValidateRequest for BudgetCreateRequest {
    /// Validates the named budget payload; the service layer additionally
    /// enforces unique budget names per user.
    fn validate_request(&self) -> Result<(), BTreeMap<String, Vec<String>>> {
        validate_budget(&self.name, &self.spending_limit, &self.currency)
    }
}

impl ValidateRequest for BudgetUpdateRequest {
    /// Validates the editable budget fields; renaming is allowed and the
    /// service layer keeps names unique per user.
    fn validate_request(&self) -> Result<(), BTreeMap<String, Vec<String>>> {
        validate_budget(&self.name, &self.spending_limit, &self.currency)
    }
}

/// Shared budget field validation: a bounded name, a non-negative two-decimal
/// spending limit, and a supported currency code.
fn validate_budget(
    name: &str,
    spending_limit: &str,
    currency: &str,
) -> Result<(), BTreeMap<String, Vec<String>>> {
    let mut errors = BTreeMap::new();
    validate_required_text("name", name, 100, &mut errors);
    validate_decimal(
        "spending_limit",
        spending_limit,
        Decimal::ZERO,
        None,
        2,
        &mut errors,
    );
    validate_currency("currency", currency, &mut errors);
    complete_validation(errors)
}

impl ValidateRequest for CategoryCreateRequest {
    /// Requires a name, hex color, and Lucide icon name; uniqueness within the
    /// user's account is enforced by the service layer.
    fn validate_request(&self) -> Result<(), BTreeMap<String, Vec<String>>> {
        validate_category(&self.name, &self.color, &self.icon)
    }
}

impl ValidateRequest for CategoryUpdateRequest {
    /// Uses the same rules as creation; renames are checked for uniqueness in
    /// the service layer so archived categories are not disturbed.
    fn validate_request(&self) -> Result<(), BTreeMap<String, Vec<String>>> {
        validate_category(&self.name, &self.color, &self.icon)
    }
}

/// Shared category field validation: a bounded name, a hex color, and an icon
/// drawn from the server-side category catalog.
fn validate_category(
    name: &str,
    color: &str,
    icon: &str,
) -> Result<(), BTreeMap<String, Vec<String>>> {
    let mut errors = BTreeMap::new();
    validate_required_text("name", name, 100, &mut errors);
    validate_color("color", color, &mut errors);
    validate_icon("icon", icon, &mut errors);
    complete_validation(errors)
}

impl ValidateRequest for TransactionCreateRequest {
    /// Validates the shared transaction payload; either an amount or at least
    /// one item row must be present.
    fn validate_request(&self) -> Result<(), BTreeMap<String, Vec<String>>> {
        validate_transaction(TransactionValidation {
            budget_id: self.budget_id,
            budget_category_id: self.budget_category_id,
            merchant_name: self.merchant_name.as_deref(),
            description: &self.description,
            amount: self.amount.as_deref(),
            transaction_date: &self.transaction_date,
            payment_method: &self.payment_method,
            notes: self.notes.as_deref(),
            items: self.items.as_deref(),
        })
    }
}

impl ValidateRequest for TransactionUpdateRequest {
    /// Identical rules to creation; only present optional fields (`notes`,
    /// `items`) are written, so absent ones keep their stored values.
    fn validate_request(&self) -> Result<(), BTreeMap<String, Vec<String>>> {
        validate_transaction(TransactionValidation {
            budget_id: self.budget_id,
            budget_category_id: self.budget_category_id,
            merchant_name: self.merchant_name.as_deref(),
            description: &self.description,
            amount: self.amount.as_deref(),
            transaction_date: &self.transaction_date,
            payment_method: &self.payment_method,
            notes: self.notes.as_deref(),
            items: self.items.as_deref(),
        })
    }
}

struct TransactionValidation<'a> {
    budget_id: Option<Uuid>,
    budget_category_id: Option<Uuid>,
    merchant_name: Option<&'a str>,
    description: &'a str,
    amount: Option<&'a str>,
    transaction_date: &'a str,
    payment_method: &'a str,
    notes: Option<&'a str>,
    items: Option<&'a [TransactionItemInput]>,
}

/// Shared transaction validation.
///
/// Requires a budget and category, a bounded description/payment method, and
/// an amount only when no item rows are supplied (items then define the
/// amount server-side). Item rows are bounded to 100 and each row's name,
/// quantity, and unit price are validated individually under `items.N.*` keys
/// so the frontend can highlight the exact field.
fn validate_transaction(
    input: TransactionValidation<'_>,
) -> Result<(), BTreeMap<String, Vec<String>>> {
    let mut errors = BTreeMap::new();
    if input.budget_id.is_none() || input.budget_id == Some(Uuid::nil()) {
        add_error(&mut errors, "budget_id", "Must be provided");
    }
    if input.budget_category_id.is_none() || input.budget_category_id == Some(Uuid::nil()) {
        add_error(&mut errors, "budget_category_id", "Must be provided");
    }
    validate_optional_text("merchant_name", input.merchant_name, 255, &mut errors);
    validate_required_text("description", input.description, 255, &mut errors);
    validate_date("transaction_date", input.transaction_date, &mut errors);
    validate_required_text("payment_method", input.payment_method, 50, &mut errors);
    validate_optional_text("notes", input.notes, 2000, &mut errors);

    let items_empty = input.items.is_none_or(|items| items.is_empty());
    let amount_present = input.amount.is_some_and(|value| !value.trim().is_empty());
    if items_empty && !amount_present {
        add_error(&mut errors, "amount", "Must be provided");
    }
    if amount_present {
        validate_decimal(
            "amount",
            input.amount.expect("amount is present"),
            Decimal::new(1, 2),
            None,
            2,
            &mut errors,
        );
    }

    if let Some(items) = input.items {
        if items.len() > 100 {
            add_error(&mut errors, "items", "Must not contain more than 100 items");
        }
        for (index, item) in items.iter().enumerate() {
            let prefix = format!("items.{index}");
            validate_required_text(&format!("{prefix}.name"), &item.name, 255, &mut errors);
            validate_decimal(
                &format!("{prefix}.quantity"),
                &item.quantity,
                Decimal::ONE,
                Some(Decimal::from(10_000)),
                0,
                &mut errors,
            );
            validate_decimal(
                &format!("{prefix}.unit_price"),
                &item.unit_price,
                Decimal::new(1, 2),
                Some(Decimal::new(999_999_999, 2)),
                2,
                &mut errors,
            );
        }
    }

    complete_validation(errors)
}

/// A named budget as returned by the API; money values are decimal strings.
/// `archived_at` is set when the budget was soft-deleted in Settings.
#[derive(Debug, Serialize, ToSchema)]
pub struct BudgetResponse {
    pub id: Uuid,
    pub name: String,
    pub spending_limit: String,
    pub currency: String,
    pub archived_at: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CategoryResponse {
    pub id: Uuid,
    pub name: String,
    pub color: String,
    pub icon: String,
    pub is_default: bool,
    pub is_active: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CategorySummary {
    pub id: Uuid,
    pub name: String,
    pub color: String,
    pub icon: String,
}

/// Budget reference embedded in transaction responses.
#[derive(Debug, Serialize, ToSchema)]
pub struct BudgetSummary {
    pub id: Uuid,
    pub name: String,
    pub currency: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MerchantResponse {
    pub id: Uuid,
    pub name: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TransactionItemResponse {
    pub id: Uuid,
    pub name: String,
    pub quantity: String,
    pub unit_price: String,
    pub line_total: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TransactionResponse {
    pub id: Uuid,
    pub budget_id: Uuid,
    pub budget_category_id: Uuid,
    pub merchant_name: Option<String>,
    pub description: String,
    pub amount: String,
    pub transaction_date: String,
    pub payment_method: String,
    pub notes: Option<String>,
    pub category: Option<CategorySummary>,
    pub budget: Option<BudgetSummary>,
    pub items: Option<Vec<TransactionItemResponse>>,
}

/// Selectable budgets (by name), active categories, and saved merchants for
/// the transaction form.
#[derive(Debug, Serialize, ToSchema)]
pub struct TransactionFormOptionsData {
    pub budgets: Vec<BudgetResponse>,
    pub categories: Vec<CategoryResponse>,
    pub merchants: Vec<MerchantResponse>,
}

/// Selectable budgets, active categories, and saved merchants for the
/// receipt review form.
#[derive(Debug, Serialize, ToSchema)]
pub struct ReceiptFormOptionsData {
    pub budgets: Vec<BudgetResponse>,
    pub categories: Vec<CategoryResponse>,
    pub merchants: Vec<MerchantResponse>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ItemPriceResponse {
    pub merchant_name: Option<String>,
    pub unit_price: String,
    pub transaction_date: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ItemPriceHistoryData {
    pub prices: Vec<ItemPriceResponse>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CategoryDeleteData {
    pub archived: bool,
}

/// The curated category icon catalog the picker renders and the API
/// validates against.
#[derive(Debug, Serialize, ToSchema)]
pub struct CategoryIconsData {
    pub icons: Vec<&'static str>,
}

/// Creates a recurring expense rule. The cadence's parameters are required
/// for the selected cadence and omitted for the others.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RecurringCreateRequest {
    #[serde(default)]
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_decimal_string")]
    #[schema(value_type = String)]
    pub amount: String,
    #[serde(default)]
    pub merchant_name: Option<String>,
    #[serde(default)]
    pub payment_method: Option<String>,
    #[serde(default)]
    pub budget_id: Option<Uuid>,
    #[serde(default)]
    pub budget_category_id: Option<Uuid>,
    #[serde(default)]
    pub cadence: String,
    #[serde(default)]
    pub weekday: Option<i16>,
    #[serde(default)]
    pub day_of_month: Option<i16>,
    #[serde(default)]
    pub yearly_month: Option<i16>,
    #[serde(default)]
    pub yearly_day: Option<i16>,
    #[serde(default)]
    #[schema(value_type = String)]
    pub start_date: String,
}

/// Updates a recurring rule; changes apply from the next occurrence onward.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RecurringUpdateRequest {
    #[serde(default)]
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_decimal_string")]
    #[schema(value_type = String)]
    pub amount: String,
    #[serde(default)]
    pub merchant_name: Option<String>,
    #[serde(default)]
    pub payment_method: Option<String>,
    #[serde(default)]
    pub budget_id: Option<Uuid>,
    #[serde(default)]
    pub budget_category_id: Option<Uuid>,
    #[serde(default)]
    pub cadence: String,
    #[serde(default)]
    pub weekday: Option<i16>,
    #[serde(default)]
    pub day_of_month: Option<i16>,
    #[serde(default)]
    pub yearly_month: Option<i16>,
    #[serde(default)]
    pub yearly_day: Option<i16>,
}

impl ValidateRequest for RecurringCreateRequest {
    /// Validates the shared rule fields; cadence-specific parameters are
    /// checked by the service (they depend on the cadence name).
    fn validate_request(&self) -> Result<(), BTreeMap<String, Vec<String>>> {
        validate_recurring(
            &self.name,
            &self.amount,
            self.budget_id,
            self.budget_category_id,
            &self.cadence,
            &self.start_date,
        )
    }
}

impl ValidateRequest for RecurringUpdateRequest {
    /// Same rules as creation; `start_date` is not updatable.
    fn validate_request(&self) -> Result<(), BTreeMap<String, Vec<String>>> {
        validate_recurring(
            &self.name,
            &self.amount,
            self.budget_id,
            self.budget_category_id,
            &self.cadence,
            "1970-01-01",
        )
    }
}

impl ValidateRequest for MoveExpensesRequest {
    /// Requires a target budget id different from the source.
    fn validate_request(&self) -> Result<(), BTreeMap<String, Vec<String>>> {
        let mut errors = BTreeMap::new();
        if self.target_budget_id.is_none() {
            add_error(&mut errors, "target_budget_id", "Must be provided");
        }
        complete_validation(errors)
    }
}

/// Shared recurring-rule field validation.
fn validate_recurring(
    name: &str,
    amount: &str,
    budget_id: Option<Uuid>,
    category_id: Option<Uuid>,
    cadence: &str,
    start_date: &str,
) -> Result<(), BTreeMap<String, Vec<String>>> {
    let mut errors = BTreeMap::new();
    validate_required_text("name", name, 100, &mut errors);
    validate_decimal(
        "amount",
        amount,
        Decimal::new(1, 2),
        Some(Decimal::new(999_999_999, 2)),
        2,
        &mut errors,
    );
    if budget_id.is_none() {
        add_error(&mut errors, "budget_id", "Must be provided");
    }
    if category_id.is_none() {
        add_error(&mut errors, "budget_category_id", "Must be provided");
    }
    if cadence.trim().is_empty() {
        add_error(&mut errors, "cadence", "Must be provided");
    }
    validate_date("start_date", start_date, &mut errors);
    complete_validation(errors)
}

/// A recurring rule as returned by the API. The currency comes from the
/// budget the rule posts into.
#[derive(Debug, Serialize, ToSchema)]
pub struct RecurringResponse {
    pub id: Uuid,
    pub name: String,
    pub amount: String,
    pub merchant_name: Option<String>,
    pub payment_method: String,
    pub currency: String,
    pub budget: Option<BudgetSummary>,
    pub category: Option<CategorySummary>,
    pub cadence: String,
    pub weekday: Option<i16>,
    pub day_of_month: Option<i16>,
    pub yearly_month: Option<i16>,
    pub yearly_day: Option<i16>,
    pub next_run_at: String,
    pub is_active: bool,
    pub needs_attention: bool,
}

/// Rules due within the reminder horizon, for the bell and dashboard strip.
#[derive(Debug, Serialize, ToSchema)]
pub struct UpcomingRecurringData {
    pub upcoming: Vec<RecurringResponse>,
    pub overdue: Vec<RecurringResponse>,
}

/// Moves a budget's expenses into the target budget (used before deleting it).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveExpensesRequest {
    #[serde(default)]
    pub target_budget_id: Option<Uuid>,
}

/// One bucket of a budget's recorded spending for the trend chart: a month
/// key (`YYYY-MM`) or day key (`YYYY-MM-DD`) depending on the chosen range.
#[derive(Debug, Serialize, ToSchema)]
pub struct MonthlySpendingResponse {
    pub period: String,
    pub total: String,
}

/// The dashboard's headline figures. `average_expense` is total expenses
/// divided by the number of transactions, so outliers stand out against the
/// typical purchase.
#[derive(Debug, Serialize, ToSchema)]
pub struct DashboardSummary {
    pub spending_limit: String,
    pub total_expenses: String,
    pub remaining_budget: String,
    pub average_expense: String,
    pub utilization: f64,
    pub status: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CategoryBreakdownResponse {
    pub id: Uuid,
    pub name: String,
    pub color: String,
    pub icon: String,
    pub total: String,
}

/// Dashboard payload for one selected budget. `available_budgets` drives the
/// budget picker; every total is derived from transactions stored against the
/// selected budget.
#[derive(Debug, Serialize, ToSchema)]
pub struct DashboardData {
    pub budget: Option<BudgetResponse>,
    pub summary: DashboardSummary,
    pub monthly_spending: Vec<MonthlySpendingResponse>,
    pub category_breakdown: Vec<CategoryBreakdownResponse>,
    pub recent_transactions: Vec<TransactionResponse>,
    pub categories: Vec<CategoryResponse>,
    pub available_budgets: Vec<BudgetResponse>,
}

#[derive(Debug, Deserialize)]
pub struct DashboardQuery {
    pub budget_id: Option<Uuid>,
    /// Chart window: `year`, `6m`, or `week`. Omitted returns the budget's
    /// full zero-filled trajectory (up to 12 months).
    pub range: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PaginationQuery {
    pub page: Option<u32>,
    pub page_size: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub struct ItemPriceHistoryQuery {
    pub name: Option<String>,
    pub exclude_transaction_id: Option<Uuid>,
}

/// Query parameters for listing receipts with pagination and status filter.
#[derive(Debug, Deserialize)]
pub struct ReceiptListQuery {
    pub page: Option<u32>,
    pub page_size: Option<u32>,
    /// Filter by pipeline stage: `processing` (queued or running OCR),
    /// `review` (extracted, waiting for the user), or a terminal state
    /// (`confirmed`, `discarded`, `failed`).
    pub status: Option<String>,
}

/// Response for a single receipt with OCR results and items.
#[derive(Debug, Serialize, ToSchema)]
pub struct ReceiptResponse {
    pub id: Uuid,
    pub original_filename: String,
    pub mime_type: String,
    pub file_size_bytes: i64,
    pub ocr_raw_text: Option<String>,
    pub extracted_data: Option<serde_json::Value>,
    pub status: String,
    pub error_message: Option<String>,
    /// The budget the uploader chose, with its resolved name for display.
    pub budget_id: Option<Uuid>,
    pub budget_name: Option<String>,
    /// The uploader's expense description and notes — always authoritative
    /// over OCR/AI-extracted values in the review form.
    pub user_description: Option<String>,
    pub user_notes: Option<String>,
    pub uploaded_at: String,
    pub processed_at: Option<String>,
    pub reviewed_at: Option<String>,
    pub items: Option<Vec<ReceiptItemResponse>>,
    pub transaction_id: Option<Uuid>,
}

/// Receipt item in the response.
#[derive(Debug, Serialize, ToSchema)]
pub struct ReceiptItemResponse {
    pub id: Uuid,
    pub name: String,
    pub quantity: String,
    pub unit_price: String,
    pub line_total: String,
}

/// Response for uploading a receipt.
#[derive(Debug, Serialize, ToSchema)]
pub struct ReceiptUploadResponse {
    pub id: Uuid,
    pub status: String,
    pub message: String,
}

/// Response for confirming a receipt (creates transaction).
#[derive(Debug, Serialize, ToSchema)]
pub struct ReceiptConfirmResponse {
    pub receipt_id: Uuid,
    pub transaction_id: Uuid,
    pub message: String,
}

/// Response for discarding a receipt.
#[derive(Debug, Serialize, ToSchema)]
pub struct ReceiptDiscardResponse {
    pub receipt_id: Uuid,
    pub status: String,
    pub message: String,
}

impl PaginationQuery {
    /// Applies the list endpoints' pagination defaults (page 1, 20 rows) and
    /// caps the page size at 100 so a single request cannot pull unbounded
    /// data.
    pub fn bounds(&self) -> Result<(u32, u32), BTreeMap<String, Vec<String>>> {
        let mut errors = BTreeMap::new();
        let page = self.page.unwrap_or(1);
        let page_size = self.page_size.unwrap_or(20);
        if page == 0 {
            add_error(&mut errors, "page", "Must be greater than 0");
        }
        if page_size == 0 || page_size > 100 {
            add_error(&mut errors, "page_size", "Must be between 1 and 100");
        }
        if errors.is_empty() {
            Ok((page, page_size))
        } else {
            Err(errors)
        }
    }
}
