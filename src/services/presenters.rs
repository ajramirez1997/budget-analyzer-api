use time::OffsetDateTime;

use crate::{
    dto::{
        budget::{
            BudgetResponse, BudgetSummary, CategoryResponse, CategorySummary,
            TransactionItemResponse, TransactionResponse,
        },
        validation::{format_date, format_money, format_quantity},
    },
    models::budget::{Budget, BudgetCategory, Transaction, TransactionItem},
};

/// Maps a budget to its API response with formatted money values.
pub fn budget_response(budget: &Budget) -> BudgetResponse {
    BudgetResponse {
        id: budget.id,
        name: budget.name.clone(),
        spending_limit: format_money(budget.spending_limit),
        currency: budget.currency.clone(),
        archived_at: budget.archived_at.map(format_timestamp),
    }
}

/// Renders a timestamp as an ISO string for API responses.
fn format_timestamp(value: OffsetDateTime) -> String {
    value
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

/// Maps a budget to the summary embedded in transaction responses.
pub fn budget_summary(budget: &Budget) -> BudgetSummary {
    BudgetSummary {
        id: budget.id,
        name: budget.name.clone(),
        currency: budget.currency.clone(),
    }
}

/// Maps a category to its API response, including the default and active flags.
pub fn category_response(category: &BudgetCategory) -> CategoryResponse {
    CategoryResponse {
        id: category.id,
        name: category.name.clone(),
        color: category.color.clone(),
        icon: category.icon.clone(),
        is_default: category.is_default,
        is_active: category.is_active,
    }
}

/// Maps a category to the summary embedded in transaction responses.
pub fn category_summary(category: &BudgetCategory) -> CategorySummary {
    CategorySummary {
        id: category.id,
        name: category.name.clone(),
        color: category.color.clone(),
        icon: category.icon.clone(),
    }
}

/// Maps a transaction item to its API response with formatted quantity and money
/// values.
pub fn item_response(item: &TransactionItem) -> TransactionItemResponse {
    TransactionItemResponse {
        id: item.id,
        name: item.name.clone(),
        quantity: format_quantity(item.quantity),
        unit_price: format_money(item.unit_price),
        line_total: format_money(item.line_total),
    }
}

/// Maps a transaction to its API response, attaching category, budget, and item
/// rows when provided.
pub fn transaction_response(
    transaction: &Transaction,
    category: Option<&BudgetCategory>,
    budget: Option<&Budget>,
    items: Option<Vec<TransactionItem>>,
) -> TransactionResponse {
    TransactionResponse {
        id: transaction.id,
        budget_id: transaction.budget_id,
        budget_category_id: transaction.budget_category_id,
        merchant_name: transaction.merchant_name.clone(),
        description: transaction.description.clone(),
        amount: format_money(transaction.amount),
        transaction_date: format_date(transaction.transaction_date),
        payment_method: transaction.payment_method.clone(),
        notes: transaction.notes.clone(),
        category: category.map(category_summary),
        budget: budget.map(budget_summary),
        items: items.map(|items| items.iter().map(item_response).collect()),
    }
}
