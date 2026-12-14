use std::{
    collections::{BTreeMap, HashMap, HashSet},
    str::FromStr,
};

use rust_decimal::Decimal;
use sqlx::PgPool;
use time::Date;
use uuid::Uuid;

use crate::{
    dto::{
        budget::{
            ItemPriceHistoryData, ItemPriceResponse, MerchantResponse, TransactionCreateRequest,
            TransactionFormOptionsData, TransactionResponse, TransactionUpdateRequest,
        },
        common::PaginationMeta,
        validation::{format_date, format_money, parse_date},
    },
    errors::AppError,
    models::budget::{Budget, BudgetCategory, Transaction, TransactionItem},
    repositories::{
        budget_repository, category_repository, transaction_repository,
        transaction_repository::{NewTransaction, NewTransactionItem},
    },
    services::presenters,
};

/// Returns one page of the user's transactions with items, categories, and budgets
/// attached, plus pagination metadata.
pub async fn list(
    pool: &PgPool,
    user_id: Uuid,
    page: u32,
    page_size: u32,
) -> Result<(Vec<TransactionResponse>, PaginationMeta), AppError> {
    let offset = i64::from(page - 1) * i64::from(page_size);
    let (transactions, total_items) =
        transaction_repository::list_page(pool, user_id, i64::from(page_size), offset).await?;
    let ids = transactions
        .iter()
        .map(|transaction| transaction.id)
        .collect::<Vec<_>>();
    let mut items_by_transaction =
        group_items(transaction_repository::items_for_transactions(pool, &ids).await?);
    let categories = category_repository::list_for_user(pool, user_id).await?;
    let category_map = categories
        .into_iter()
        .map(|category| (category.id, category))
        .collect::<HashMap<_, _>>();
    let budgets = budget_repository::list_for_user(pool, user_id).await?;
    let budget_map = budgets
        .into_iter()
        .map(|budget| (budget.id, budget))
        .collect::<HashMap<_, _>>();

    let data = transactions
        .iter()
        .map(|transaction| {
            presenters::transaction_response(
                transaction,
                category_map.get(&transaction.budget_category_id),
                budget_map.get(&transaction.budget_id),
                items_by_transaction.remove(&transaction.id),
            )
        })
        .collect::<Vec<_>>();

    Ok((data, PaginationMeta::new(page, page_size, total_items)))
}

/// Returns an owned transaction with its category, budget, and item rows.
pub async fn get(
    pool: &PgPool,
    user_id: Uuid,
    transaction_id: Uuid,
) -> Result<TransactionResponse, AppError> {
    let transaction = ensure_transaction_owned(pool, user_id, transaction_id).await?;
    let category =
        category_repository::find_owned(pool, user_id, transaction.budget_category_id).await?;
    let budget = budget_repository::find_owned(pool, user_id, transaction.budget_id).await?;
    let items = transaction_repository::items_for_transaction(pool, transaction_id).await?;
    Ok(presenters::transaction_response(
        &transaction,
        category.as_ref(),
        budget.as_ref(),
        Some(items),
    ))
}

/// Collects transaction-form choices: the user's budgets, active categories, and
/// previously used merchants.
pub async fn form_options(
    pool: &PgPool,
    user_id: Uuid,
) -> Result<TransactionFormOptionsData, AppError> {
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
    Ok(TransactionFormOptionsData {
        budgets,
        categories,
        merchants,
    })
}

/// Creates a transaction in an owned budget using an active category. The
/// budget and amount are stored on the row itself, so later budget edits never
/// rewrite recorded spending. When item rows are present the amount is derived
/// from their rounded line totals; otherwise the explicit amount is used.
pub async fn create(
    pool: &PgPool,
    user_id: Uuid,
    payload: &TransactionCreateRequest,
) -> Result<TransactionResponse, AppError> {
    let budget_id = payload.budget_id.ok_or(AppError::Internal)?;
    let category_id = payload.budget_category_id.ok_or(AppError::Internal)?;
    let budget = ensure_budget_owned(pool, user_id, budget_id).await?;
    let category = ensure_active_category(pool, user_id, category_id).await?;
    let transaction_date = required_date(&payload.transaction_date)?;

    let (items, items_total) = build_items(payload.items.as_deref().unwrap_or(&[]));
    let amount = if items.is_empty() {
        required_amount(payload.amount.as_deref())?
    } else {
        items_total
    };

    let new_transaction = NewTransaction {
        budget_id,
        budget_category_id: category_id,
        merchant_name: normalized_optional(payload.merchant_name.as_deref()),
        description: payload.description.trim(),
        amount,
        transaction_date,
        payment_method: payload.payment_method.trim(),
        notes: normalized_optional(payload.notes.as_deref()),
    };
    let created =
        transaction_repository::create_transaction(pool, user_id, &new_transaction, &items).await?;
    let created_items = transaction_repository::items_for_transaction(pool, created.id).await?;
    Ok(presenters::transaction_response(
        &created,
        Some(&category),
        Some(&budget),
        Some(created_items),
    ))
}

/// Updates an owned transaction under the same item-amount rules as creation;
/// item rows are replaced only when the request includes them, and `notes` is
/// only overwritten when present in the request.
pub async fn update(
    pool: &PgPool,
    user_id: Uuid,
    transaction_id: Uuid,
    payload: &TransactionUpdateRequest,
) -> Result<TransactionResponse, AppError> {
    let existing = ensure_transaction_owned(pool, user_id, transaction_id).await?;
    let budget_id = payload.budget_id.ok_or(AppError::Internal)?;
    let category_id = payload.budget_category_id.ok_or(AppError::Internal)?;
    let budget = ensure_budget_owned(pool, user_id, budget_id).await?;
    let category = ensure_active_category(pool, user_id, category_id).await?;
    let transaction_date = required_date(&payload.transaction_date)?;

    let built_items = payload.items.as_ref().map(|items| build_items(items));
    let amount = match &built_items {
        Some((items, items_total)) if !items.is_empty() => *items_total,
        _ => required_amount(payload.amount.as_deref())?,
    };

    // Laravel updates only the fields present in the request, so an omitted
    // note keeps the stored value while an explicit empty note clears it.
    let notes: Option<&str> = match payload.notes.as_deref() {
        Some(value) => normalized_optional(Some(value)),
        None => existing.notes.as_deref(),
    };

    let new_transaction = NewTransaction {
        budget_id,
        budget_category_id: category_id,
        merchant_name: normalized_optional(payload.merchant_name.as_deref()),
        description: payload.description.trim(),
        amount,
        transaction_date,
        payment_method: payload.payment_method.trim(),
        notes,
    };
    let items_slice = built_items.as_ref().map(|(items, _)| items.as_slice());
    let updated = transaction_repository::update_transaction(
        pool,
        user_id,
        transaction_id,
        &new_transaction,
        items_slice,
    )
    .await?
    .ok_or(AppError::NotFound)?;
    let updated_items = transaction_repository::items_for_transaction(pool, transaction_id).await?;
    Ok(presenters::transaction_response(
        &updated,
        Some(&category),
        Some(&budget),
        Some(updated_items),
    ))
}

/// Deletes an owned transaction and its item rows.
pub async fn delete(pool: &PgPool, user_id: Uuid, transaction_id: Uuid) -> Result<(), AppError> {
    ensure_transaction_owned(pool, user_id, transaction_id).await?;
    transaction_repository::delete_owned(pool, user_id, transaction_id).await?;
    Ok(())
}

/// Looks up prior unit prices for an item name (matched after whitespace squashing
/// and lowercasing), one entry per merchant, sorted by price ascending; the current
/// transaction can be excluded.
pub async fn item_price_history(
    pool: &PgPool,
    user_id: Uuid,
    name: &str,
    exclude_transaction_id: Option<Uuid>,
) -> Result<ItemPriceHistoryData, AppError> {
    let normalized_name = transaction_repository::squish(name).to_lowercase();
    if normalized_name.is_empty() {
        return Err(AppError::Validation(BTreeMap::from([(
            "name".to_owned(),
            vec!["Must be provided".to_owned()],
        )])));
    }

    let rows = transaction_repository::item_price_history(
        pool,
        user_id,
        &normalized_name,
        exclude_transaction_id,
    )
    .await?;
    let mut seen = HashSet::new();
    let mut prices = Vec::new();
    for row in rows {
        let key = row
            .merchant_id
            .map(|merchant_id| format!("merchant-{merchant_id}"))
            .unwrap_or_else(|| "no-merchant".to_owned());
        if !seen.insert(key) {
            continue;
        }
        prices.push((
            row.unit_price,
            ItemPriceResponse {
                merchant_name: row.merchant_name.or(row.transaction_merchant_name),
                unit_price: format_money(row.unit_price),
                transaction_date: format_date(row.transaction_date),
            },
        ));
    }
    prices.sort_by_key(|left| left.0);
    Ok(ItemPriceHistoryData {
        prices: prices.into_iter().map(|(_, price)| price).collect(),
    })
}

/// Loads the budget or `NotFound`, and returns `Forbidden` when it belongs to
/// another user.
async fn ensure_budget_owned(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
) -> Result<Budget, AppError> {
    let budget = budget_repository::find_by_id(pool, budget_id)
        .await?
        .ok_or(AppError::NotFound)?;
    if budget.user_id != user_id {
        return Err(AppError::Forbidden);
    }
    Ok(budget)
}

/// Loads an owned, still-active category; missing or archived ones produce a field
/// validation error.
async fn ensure_active_category(
    pool: &PgPool,
    user_id: Uuid,
    category_id: Uuid,
) -> Result<BudgetCategory, AppError> {
    category_repository::find_owned_active(pool, user_id, category_id)
        .await?
        .ok_or_else(|| {
            AppError::Validation(BTreeMap::from([(
                "budget_category_id".to_owned(),
                vec!["The selected category is invalid.".to_owned()],
            )]))
        })
}

/// Loads the transaction or `NotFound`, and returns `Forbidden` when it belongs to
/// another user.
async fn ensure_transaction_owned(
    pool: &PgPool,
    user_id: Uuid,
    transaction_id: Uuid,
) -> Result<Transaction, AppError> {
    let transaction = transaction_repository::find_by_id(pool, transaction_id)
        .await?
        .ok_or(AppError::NotFound)?;
    if transaction.user_id != user_id {
        return Err(AppError::Forbidden);
    }
    Ok(transaction)
}

/// Parses a required transaction date; `Internal` when missing or malformed.
fn required_date(value: &str) -> Result<Date, AppError> {
    parse_date(value.trim()).ok_or(AppError::Internal)
}

/// Parses a required amount; `Internal` when absent or malformed.
fn required_amount(value: Option<&str>) -> Result<Decimal, AppError> {
    parse_optional_amount(value)?.ok_or(AppError::Internal)
}

/// Parses an optional amount string, mapping missing/empty input to `None` and
/// invalid input to `Internal`.
fn parse_optional_amount(value: Option<&str>) -> Result<Option<Decimal>, AppError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    Decimal::from_str(trimmed)
        .map(Some)
        .map_err(|_| AppError::Internal)
}

/// Builds item rows with whitespace-squashed names and per-line totals, returning
/// the items plus their sum used as the transaction amount (Laravel parity
/// rounding).
fn build_items(
    inputs: &[crate::dto::budget::TransactionItemInput],
) -> (Vec<NewTransactionItem>, Decimal) {
    let mut items = Vec::with_capacity(inputs.len());
    let mut total_cents = 0_i64;
    for input in inputs {
        let name = transaction_repository::squish(&input.name);
        let normalized_name = name.to_lowercase();
        let quantity = Decimal::from_str(input.quantity.trim()).unwrap_or(Decimal::ZERO);
        let unit_price = Decimal::from_str(input.unit_price.trim()).unwrap_or(Decimal::ZERO);
        let line_total_cents = line_total_cents(&input.quantity, &input.unit_price);
        total_cents += line_total_cents;
        items.push(NewTransactionItem {
            name,
            normalized_name,
            quantity,
            unit_price,
            line_total: Decimal::new(line_total_cents, 2),
        });
    }
    (items, Decimal::new(total_cents, 2))
}

/// Sums the rounded line totals for item inputs — exactly the amount a
/// transaction created from these rows would record. Shared with the receipt
/// confirmation consistency check so both paths use one rounding rule.
pub fn items_total(inputs: &[crate::dto::budget::TransactionItemInput]) -> Decimal {
    build_items(inputs).1
}

/// Computes quantity x unit price in integer cents with half-up rounding, avoiding
/// float drift (Laravel parity).
fn line_total_cents(quantity: &str, unit_price: &str) -> i64 {
    let quantity_milliunits = scaled_integer(quantity, 3);
    let unit_price_cents = scaled_integer(unit_price, 2);
    (quantity_milliunits * unit_price_cents + 500) / 1000
}

/// Parses a decimal string into an integer scaled by `decimal_places`; unparsable
/// parts count as zero.
fn scaled_integer(value: &str, decimal_places: u32) -> i64 {
    let trimmed = value.trim();
    let (whole, fraction) = trimmed.split_once('.').unwrap_or((trimmed, ""));
    let whole = whole.parse::<i64>().unwrap_or(0);
    let mut fraction = fraction
        .chars()
        .take(decimal_places as usize)
        .collect::<String>();
    while fraction.len() < decimal_places as usize {
        fraction.push('0');
    }
    let fraction = fraction.parse::<i64>().unwrap_or(0);
    whole * 10_i64.pow(decimal_places) + fraction
}

/// Trims an optional string and collapses empty results to `None`.
fn normalized_optional(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Groups item rows by their transaction id for bulk response building.
fn group_items(items: Vec<TransactionItem>) -> HashMap<Uuid, Vec<TransactionItem>> {
    let mut grouped = HashMap::new();
    for item in items {
        grouped
            .entry(item.transaction_id)
            .or_insert_with(Vec::new)
            .push(item);
    }
    grouped
}

/// Builds the transactions CSV export: one row per transaction, RFC 4180
/// quoting, oldest first. Returns the CSV body and a download filename.
pub async fn export_csv(
    pool: &PgPool,
    user_id: Uuid,
    from: Option<Date>,
    to: Option<Date>,
) -> Result<(String, String), AppError> {
    if let (Some(from), Some(to)) = (from, to)
        && from > to
    {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "from".to_owned(),
            vec!["Must be on or before the end date".to_owned()],
        )])));
    }

    let rows = transaction_repository::list_for_export(pool, user_id, from, to).await?;

    let mut csv =
        String::from("Date,Merchant,Description,Category,Payment Method,Amount,Notes\r\n");
    for row in &rows {
        csv.push_str(&csv_field(&format_date(row.transaction_date)));
        csv.push(',');
        csv.push_str(&csv_field(row.merchant_name.as_deref().unwrap_or("")));
        csv.push(',');
        csv.push_str(&csv_field(&row.description));
        csv.push(',');
        csv.push_str(&csv_field(&row.category_name));
        csv.push(',');
        csv.push_str(&csv_field(&row.payment_method));
        csv.push(',');
        csv.push_str(&row.amount.to_string());
        csv.push(',');
        csv.push_str(&csv_field(row.notes.as_deref().unwrap_or("")));
        csv.push_str("\r\n");
    }

    let filename = match (from, to) {
        (Some(from), Some(to)) => format!("transactions-{from}-to-{to}.csv"),
        (Some(from), None) => format!("transactions-from-{from}.csv"),
        (None, Some(to)) => format!("transactions-until-{to}.csv"),
        (None, None) => "transactions.csv".to_owned(),
    };

    Ok((csv, filename))
}

/// Quotes one CSV field per RFC 4180: fields containing commas, quotes, or
/// line breaks are wrapped in quotes and embedded quotes are doubled.
fn csv_field(value: &str) -> String {
    if value.contains(',') || value.contains('"') || value.contains('\n') || value.contains('\r') {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}
