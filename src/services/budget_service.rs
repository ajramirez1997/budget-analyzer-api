use std::{collections::HashMap, str::FromStr};

use rust_decimal::{Decimal, prelude::ToPrimitive};
use sqlx::PgPool;
use time::{Date, Duration, Month, OffsetDateTime};
use uuid::Uuid;

use crate::{
    dto::{
        budget::{
            BudgetCreateRequest, BudgetResponse, BudgetUpdateRequest, CategoryBreakdownResponse,
            DashboardData, DashboardSummary, MonthlySpendingResponse, TransactionResponse,
        },
        validation::{first_of_month, format_money},
    },
    errors::AppError,
    models::budget::Budget,
    repositories::{
        budget_repository, category_repository, transaction_repository,
        transaction_repository::SpendingBucket,
    },
    services::presenters,
};

/// Aggregates dashboard data for one selected budget: totals, category
/// breakdown, recent transactions, and utilization = expenses / spending limit
/// as a percentage with `normal`/`warning` (>=80)/`exceeded` (>100) status.
///
/// `budget_id` selects the budget; when omitted, the most recently created
/// budget is shown, and with no budgets at all every total reports zeros.
/// Every total is derived from transactions stored against the selected
/// budget, so editing the budget later never rewrites recorded spending.
pub async fn dashboard(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Option<Uuid>,
    range: Option<&str>,
) -> Result<DashboardData, AppError> {
    let budgets = budget_repository::list_for_user(pool, user_id).await?;
    let budget = match budget_id {
        Some(id) => budgets.iter().find(|budget| budget.id == id),
        None => budgets.first(),
    };
    let range = parse_range(range)?;

    let (
        spending_limit,
        total_expenses,
        expense_count,
        monthly_spending,
        category_breakdown,
        recent_transactions,
    ) = if let Some(budget) = budget {
        let today = OffsetDateTime::now_utc().date();
        // The spending budget is a monthly concept: the summary figures and
        // utilization count only the current calendar month's expenses, up to
        // the last day of the month so near-future dated expenses count too.
        let month_end = if today.month() == Month::December {
            Date::from_calendar_date(today.year() + 1, Month::January, 1)
                .expect("January 1 is always valid")
                - Duration::days(1)
        } else {
            Date::from_calendar_date(today.year(), today.month().next(), 1)
                .expect("first of month is valid")
                - Duration::days(1)
        };
        let month_total = transaction_repository::total_for_budget_between(
            pool,
            user_id,
            budget.id,
            first_of_month(today),
            month_end,
        )
        .await?;
        let (total_expenses, expense_count) = month_total;
        // The range window drives both charts; the default trajectory keeps
        // the budget's whole recorded history (zero-filled, 12-month cap).
        let (series, breakdown_window) = match range {
            DashboardRange::Trajectory => (
                transaction_repository::monthly_spending(pool, user_id, budget.id).await?,
                (None, None),
            ),
            DashboardRange::Year => {
                let start = Date::from_calendar_date(today.year(), Month::January, 1)
                    .expect("January 1 is always valid");
                (
                    transaction_repository::spending_series(
                        pool,
                        user_id,
                        budget.id,
                        start,
                        today,
                        SpendingBucket::Month,
                    )
                    .await?,
                    (Some(start), Some(today)),
                )
            }
            DashboardRange::SixMonths => {
                let start = month_back(today, 5);
                (
                    transaction_repository::spending_series(
                        pool,
                        user_id,
                        budget.id,
                        start,
                        today,
                        SpendingBucket::Month,
                    )
                    .await?,
                    (Some(start), Some(today)),
                )
            }
            DashboardRange::Week => {
                // The full calendar week (Monday through Sunday), with future
                // days projected at zero so the week reads as a whole.
                let start =
                    today - Duration::days(i64::from(today.weekday().number_days_from_monday()));
                let end = start + Duration::days(6);
                (
                    transaction_repository::spending_series(
                        pool,
                        user_id,
                        budget.id,
                        start,
                        end,
                        SpendingBucket::Day,
                    )
                    .await?,
                    (Some(start), Some(end)),
                )
            }
        };
        let monthly = series
            .into_iter()
            .map(|(period, total)| MonthlySpendingResponse {
                period,
                total: format_money(total),
            })
            .collect::<Vec<_>>();
        let breakdown = transaction_repository::category_breakdown(
            pool,
            user_id,
            budget.id,
            breakdown_window.0,
            breakdown_window.1,
        )
        .await?
        .into_iter()
        .map(|row| CategoryBreakdownResponse {
            id: row.id,
            name: row.name,
            color: row.color,
            icon: row.icon,
            total: format_money(row.total),
        })
        .collect::<Vec<_>>();
        let recent =
            transaction_repository::list_for_budget(pool, user_id, budget.id, Some(8)).await?;
        let categories = category_repository::list_for_user(pool, user_id).await?;
        let category_map = categories
            .into_iter()
            .map(|category| (category.id, category))
            .collect::<HashMap<_, _>>();
        let recent = recent
            .iter()
            .map(|transaction| {
                presenters::transaction_response(
                    transaction,
                    category_map.get(&transaction.budget_category_id),
                    Some(budget),
                    None,
                )
            })
            .collect::<Vec<TransactionResponse>>();
        (
            budget.spending_limit,
            total_expenses,
            expense_count,
            monthly,
            breakdown,
            recent,
        )
    } else {
        (
            Decimal::ZERO,
            Decimal::ZERO,
            0,
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
    };

    let remaining_budget = spending_limit - total_expenses;
    let average_expense = if expense_count > 0 {
        total_expenses / Decimal::from(expense_count)
    } else {
        Decimal::ZERO
    };
    let spending_limit_value = spending_limit.to_f64().unwrap_or(0.0);
    let total_expenses_value = total_expenses.to_f64().unwrap_or(0.0);
    let raw_utilization = if spending_limit_value > 0.0 {
        (total_expenses_value / spending_limit_value) * 100.0
    } else {
        0.0
    };
    let utilization = (raw_utilization * 10.0).round() / 10.0;
    let status = if raw_utilization > 100.0 {
        "exceeded"
    } else if raw_utilization >= 80.0 {
        "warning"
    } else {
        "normal"
    };

    let available_budgets = budgets
        .iter()
        .map(presenters::budget_response)
        .collect::<Vec<_>>();

    let categories = category_repository::list_active_for_user(pool, user_id)
        .await?
        .iter()
        .map(presenters::category_response)
        .collect::<Vec<_>>();

    Ok(DashboardData {
        budget: budget.map(presenters::budget_response),
        summary: DashboardSummary {
            spending_limit: format_money(spending_limit),
            total_expenses: format_money(total_expenses),
            remaining_budget: format_money(remaining_budget),
            average_expense: format_money(average_expense),
            utilization,
            status: status.to_owned(),
        },
        monthly_spending,
        category_breakdown,
        recent_transactions,
        categories,
        available_budgets,
    })
}

/// Creates a named budget, rejecting names the user has already used so the
/// budget selectors stay unambiguous.
pub async fn create_budget(
    pool: &PgPool,
    user_id: Uuid,
    payload: &BudgetCreateRequest,
) -> Result<BudgetResponse, AppError> {
    let name = payload.name.trim();
    let spending_limit = parse_decimal(&payload.spending_limit)?;
    let currency = payload.currency.trim();

    if budget_repository::find_by_name(pool, user_id, name)
        .await?
        .is_some()
    {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "name".to_owned(),
            vec!["You already have a budget with this name.".to_owned()],
        )])));
    }

    let budget = budget_repository::create(pool, user_id, name, spending_limit, currency).await?;
    Ok(presenters::budget_response(&budget))
}

/// Updates an owned budget's name, limits, and currency; renaming keeps
/// transactions attached because they reference the budget's id. Another
/// budget with the same name is rejected.
pub async fn update_budget(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
    payload: &BudgetUpdateRequest,
) -> Result<BudgetResponse, AppError> {
    ensure_budget_owned(pool, user_id, budget_id).await?;
    let name = payload.name.trim();
    let spending_limit = parse_decimal(&payload.spending_limit)?;
    let currency = payload.currency.trim();

    if let Some(existing_name) = budget_repository::find_by_name(pool, user_id, name).await?
        && existing_name.id != budget_id
    {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "name".to_owned(),
            vec!["You already have a budget with this name.".to_owned()],
        )])));
    }

    let budget =
        budget_repository::update(pool, user_id, budget_id, name, spending_limit, currency)
            .await?
            .ok_or(AppError::NotFound)?;
    Ok(presenters::budget_response(&budget))
}

/// Lists every budget the user owns, including archived ones (Settings view).
pub async fn list_budgets(pool: &PgPool, user_id: Uuid) -> Result<Vec<BudgetResponse>, AppError> {
    Ok(budget_repository::list_all_for_user(pool, user_id)
        .await?
        .iter()
        .map(presenters::budget_response)
        .collect())
}

/// Deletes an owned budget, rejecting the deletion while it still has transactions.
pub async fn delete_budget(pool: &PgPool, user_id: Uuid, budget_id: Uuid) -> Result<(), AppError> {
    ensure_budget_owned(pool, user_id, budget_id).await?;
    if budget_repository::has_transactions(pool, budget_id).await? {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "budget".to_owned(),
            vec!["A budget with transactions cannot be deleted.".to_owned()],
        )])));
    }
    ensure_not_last_budget(pool, user_id).await?;
    budget_repository::delete_owned(pool, user_id, budget_id).await?;
    Ok(())
}

/// Archives an owned budget (soft delete): hidden from selectors for 30 days,
/// then removed by the cleanup job when it holds no transactions. The user's
/// last active budget cannot be archived, and active recurring rules pointing
/// at it are blocked first by the archive dialog.
pub async fn archive_budget(pool: &PgPool, user_id: Uuid, budget_id: Uuid) -> Result<(), AppError> {
    ensure_budget_owned(pool, user_id, budget_id).await?;
    ensure_not_last_budget(pool, user_id).await?;
    if budget_repository::has_transactions(pool, budget_id).await? {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "budget".to_owned(),
            vec![
                "This budget still has expenses. Move them to another budget or \
                 delete the expenses first."
                    .to_owned(),
            ],
        )])));
    }
    budget_repository::archive(pool, user_id, budget_id).await?;
    Ok(())
}

/// Moves every expense from one owned budget to another, then deletes the
/// emptied source budget.
pub async fn move_expenses_and_delete(
    pool: &PgPool,
    user_id: Uuid,
    from_budget_id: Uuid,
    to_budget_id: Uuid,
) -> Result<(), AppError> {
    if from_budget_id == to_budget_id {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "target_budget_id".to_owned(),
            vec!["Choose a different budget to move expenses into.".to_owned()],
        )])));
    }
    ensure_budget_owned(pool, user_id, from_budget_id).await?;
    let target = ensure_budget_owned(pool, user_id, to_budget_id).await?;
    if target.archived_at.is_some() {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "target_budget_id".to_owned(),
            vec!["The target budget is archived.".to_owned()],
        )])));
    }
    ensure_not_last_budget(pool, user_id).await?;

    budget_repository::move_transactions(pool, user_id, from_budget_id, to_budget_id).await?;
    budget_repository::delete_owned(pool, user_id, from_budget_id).await?;
    Ok(())
}

/// Restores an archived budget to active use.
pub async fn restore_budget(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
) -> Result<BudgetResponse, AppError> {
    ensure_budget_owned(pool, user_id, budget_id).await?;
    budget_repository::restore(pool, user_id, budget_id).await?;
    let budget = budget_repository::find_by_id(pool, budget_id)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok(presenters::budget_response(&budget))
}

/// Guards destructive budget actions: the user's last active budget must stay.
async fn ensure_not_last_budget(pool: &PgPool, user_id: Uuid) -> Result<(), AppError> {
    if budget_repository::count_active(pool, user_id).await? <= 1 {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "budget".to_owned(),
            vec!["You need at least one budget.".to_owned()],
        )])));
    }
    Ok(())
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

/// Parses a trimmed decimal amount string; `Internal` when invalid.
fn parse_decimal(value: &str) -> Result<Decimal, AppError> {
    Decimal::from_str(value.trim()).map_err(|_| AppError::Internal)
}

/// The chart windows offered on the dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DashboardRange {
    /// The budget's full recorded trajectory (zero-filled, 12-month cap).
    Trajectory,
    /// Months of the current calendar year, January through today.
    Year,
    /// The last six calendar months, including the current one.
    SixMonths,
    /// The current calendar week, Monday through today.
    Week,
}

/// Parses the dashboard `range` query parameter; unknown values are a client
/// error, and omission keeps the full trajectory.
fn parse_range(value: Option<&str>) -> Result<DashboardRange, AppError> {
    match value.map(str::trim) {
        None | Some("") | Some("all") => Ok(DashboardRange::Trajectory),
        Some("year") => Ok(DashboardRange::Year),
        Some("6m") => Ok(DashboardRange::SixMonths),
        Some("week") => Ok(DashboardRange::Week),
        Some(other) => Err(AppError::Validation(std::collections::BTreeMap::from([(
            "range".to_owned(),
            vec![format!("`{other}` is not a supported range")],
        )]))),
    }
}

/// Returns the first day of the month `months_back` months before `today`,
/// clamped into the calendar so day-of-month overflow is impossible.
fn month_back(today: Date, months_back: u32) -> Date {
    let month_index = i32::from(u8::from(today.month())) - 1;
    let total = today.year() * 12 + month_index - i32::try_from(months_back).unwrap_or(0);
    let year = total.div_euclid(12);
    let index = total.rem_euclid(12);
    let month =
        Month::try_from(u8::try_from(index).expect("index 0-11") + 1).expect("month index 1-12");
    Date::from_calendar_date(year, month, 1).expect("the first of any month is valid")
}
