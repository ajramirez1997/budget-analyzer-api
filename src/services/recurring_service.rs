use std::collections::HashMap;

use rust_decimal::Decimal;
use sqlx::PgPool;
use time::{Date, Duration, Month, OffsetDateTime};
use uuid::Uuid;

use crate::{
    config::Settings,
    dto::validation::{format_date, format_money},
    errors::AppError,
    models::budget::{Budget, BudgetCategory, RecurringRule, ScheduledRule},
    repositories::{
        budget_repository, category_repository, recurring_repository, transaction_repository,
        transaction_repository::{NewTransaction, NewTransactionItem},
        user_repository,
    },
    services::{app_settings_service, email_service, presenters},
};

/// How many days before an occurrence the "coming up" reminder fires by
/// default. Admin-editable via the `reminder_lead_days` app setting.
const REMINDER_LEAD_DAYS: i64 = 5;

/// Reads the admin-configurable reminder lead time, falling back to the
/// default when the setting is absent or unreadable.
async fn reminder_lead_days(pool: &PgPool) -> i64 {
    app_settings_service::get_i64(pool, "reminder_lead_days")
        .await
        .unwrap_or(REMINDER_LEAD_DAYS)
}
/// How long a self-deleted account is kept for admin restore before the
/// scheduled purge removes it for good.
const ACCOUNT_DELETION_GRACE_DAYS: i64 = 60;
/// Safety cap so malformed cadence data can never loop forever.
const MAX_CATCH_UP_OCCURRENCES: u32 = 60;

/// Creates a recurring rule and computes its first occurrence on or after the
/// start date.
#[allow(clippy::too_many_arguments)]
pub async fn create_rule(
    pool: &PgPool,
    user_id: Uuid,
    name: &str,
    amount: Decimal,
    merchant_name: Option<&str>,
    payment_method: Option<&str>,
    budget_id: Uuid,
    budget_category_id: Uuid,
    cadence: &str,
    weekday: Option<i16>,
    day_of_month: Option<i16>,
    yearly_month: Option<i16>,
    yearly_day: Option<i16>,
    start_date: Date,
) -> Result<crate::dto::budget::RecurringResponse, AppError> {
    let budget = ensure_budget_usable(pool, user_id, budget_id).await?;
    ensure_category_usable(pool, user_id, budget_category_id).await?;
    let cadence = validate_cadence(cadence, weekday, day_of_month, yearly_month, yearly_day)?;

    let next_run_at = next_occurrence(&cadence, start_date);
    let rule = recurring_repository::create(
        pool,
        user_id,
        name.trim(),
        amount,
        squished(merchant_name),
        payment_method_for(payment_method),
        budget_id,
        budget_category_id,
        cadence.kind,
        cadence.weekday.map(|value| value as i16),
        cadence.day_of_month,
        cadence.yearly_month,
        cadence.yearly_day,
        start_date,
        next_run_at,
    )
    .await?;
    Ok(rule_response(&rule, Some(&budget)))
}

/// Lists the user's recurring rules, soonest occurrence first.
pub async fn list_rules(
    pool: &PgPool,
    user_id: Uuid,
) -> Result<Vec<crate::dto::budget::RecurringResponse>, AppError> {
    let rules = recurring_repository::list_for_user(pool, user_id).await?;
    let budgets = budget_repository::list_all_for_user(pool, user_id).await?;
    let budget_map: HashMap<Uuid, Budget> = budgets
        .into_iter()
        .map(|budget| (budget.id, budget))
        .collect();
    let categories = category_repository::list_for_user(pool, user_id).await?;
    let category_map: HashMap<Uuid, BudgetCategory> = categories
        .into_iter()
        .map(|category| (category.id, category))
        .collect();

    Ok(rules
        .iter()
        .map(|rule| {
            rule_response_with_category(
                rule,
                budget_map.get(&rule.budget_id),
                category_map.get(&rule.budget_category_id),
            )
        })
        .collect())
}

/// Updates a rule; changes apply from the next occurrence onward, so the next
/// run is recomputed as the first occurrence on or after today.
#[allow(clippy::too_many_arguments)]
pub async fn update_rule(
    pool: &PgPool,
    user_id: Uuid,
    rule_id: Uuid,
    name: &str,
    amount: Decimal,
    merchant_name: Option<&str>,
    payment_method: Option<&str>,
    budget_id: Uuid,
    budget_category_id: Uuid,
    cadence: &str,
    weekday: Option<i16>,
    day_of_month: Option<i16>,
    yearly_month: Option<i16>,
    yearly_day: Option<i16>,
) -> Result<crate::dto::budget::RecurringResponse, AppError> {
    let existing = recurring_repository::find_owned(pool, user_id, rule_id)
        .await?
        .ok_or(AppError::NotFound)?;
    ensure_budget_usable(pool, user_id, budget_id).await?;
    ensure_category_usable(pool, user_id, budget_category_id).await?;
    let cadence = validate_cadence(cadence, weekday, day_of_month, yearly_month, yearly_day)?;

    // Posted history keeps its amounts; the new cadence starts from today.
    let last_posted = existing.last_posted_date.unwrap_or(existing.start_date);
    let next_run_at = if last_posted >= today() {
        next_occurrence(&cadence, last_posted + Duration::days(1))
    } else {
        next_occurrence(&cadence, today())
    };

    let updated = recurring_repository::update(
        pool,
        user_id,
        rule_id,
        name.trim(),
        amount,
        squished(merchant_name),
        payment_method_for(payment_method),
        budget_id,
        budget_category_id,
        cadence.kind,
        cadence.weekday.map(|value| value as i16),
        cadence.day_of_month,
        cadence.yearly_month,
        cadence.yearly_day,
        next_run_at,
    )
    .await?
    .ok_or(AppError::NotFound)?;
    let budget = ensure_budget_usable(pool, user_id, updated.budget_id).await?;
    Ok(rule_response_with_category(
        &updated,
        Some(&budget),
        category_repository::find_owned(pool, user_id, updated.budget_category_id)
            .await?
            .as_ref(),
    ))
}

/// Deletes a rule; posted transactions are never touched.
pub async fn delete_rule(pool: &PgPool, user_id: Uuid, rule_id: Uuid) -> Result<(), AppError> {
    recurring_repository::delete_owned(pool, user_id, rule_id).await?;
    Ok(())
}

/// Pauses or resumes a rule.
pub async fn set_active(
    pool: &PgPool,
    user_id: Uuid,
    rule_id: Uuid,
    is_active: bool,
) -> Result<(), AppError> {
    recurring_repository::set_active(pool, user_id, rule_id, is_active).await?;
    Ok(())
}

/// Skips the current occurrence without posting anything.
pub async fn skip_occurrence(pool: &PgPool, user_id: Uuid, rule_id: Uuid) -> Result<(), AppError> {
    let rule = recurring_repository::find_owned(pool, user_id, rule_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let cadence = cadence_from_rule(&rule);
    let next = next_occurrence(&cadence, rule.next_run_at + Duration::days(1));
    recurring_repository::advance(pool, rule.id, next, rule.last_posted_date).await
}

/// Posts the current occurrence immediately (ahead of schedule).
pub async fn run_now(pool: &PgPool, user_id: Uuid, rule_id: Uuid) -> Result<(), AppError> {
    let rule = recurring_repository::find_owned(pool, user_id, rule_id)
        .await?
        .ok_or(AppError::NotFound)?;
    post_and_advance(pool, &rule).await?;
    Ok(())
}

/// Builds the notification-bell payload: rules due within the reminder
/// horizon and rules already overdue.
pub async fn upcoming(
    pool: &PgPool,
    user_id: Uuid,
) -> Result<crate::dto::budget::UpcomingRecurringData, AppError> {
    let today = OffsetDateTime::now_utc().date();
    let horizon = today + Duration::days(reminder_lead_days(pool).await);
    let rules = recurring_repository::find_upcoming(pool, user_id, horizon).await?;

    let budgets = budget_repository::list_all_for_user(pool, user_id).await?;
    let budget_map: HashMap<Uuid, Budget> = budgets
        .into_iter()
        .map(|budget| (budget.id, budget))
        .collect();
    let categories = category_repository::list_for_user(pool, user_id).await?;
    let category_map: HashMap<Uuid, BudgetCategory> = categories
        .into_iter()
        .map(|category| (category.id, category))
        .collect();

    let map_rule = |rule: &RecurringRule| {
        rule_response_with_category(
            rule,
            budget_map.get(&rule.budget_id),
            category_map.get(&rule.budget_category_id),
        )
    };

    let (overdue, upcoming) = rules
        .iter()
        .partition::<Vec<_>, _>(|rule| rule.next_run_at < today);

    Ok(crate::dto::budget::UpcomingRecurringData {
        upcoming: upcoming.iter().map(|rule| map_rule(rule)).collect(),
        overdue: overdue.iter().map(|rule| map_rule(rule)).collect(),
    })
}

/// Loads one owned rule mapped for the API, used after pause/skip/run-now.
pub async fn find_rule(
    pool: &PgPool,
    user_id: Uuid,
    rule_id: Uuid,
) -> Result<crate::dto::budget::RecurringResponse, AppError> {
    let rule = recurring_repository::find_owned(pool, user_id, rule_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let budget = budget_repository::find_owned(pool, user_id, rule.budget_id).await?;
    let category = category_repository::find_owned(pool, user_id, rule.budget_category_id).await?;
    Ok(rule_response_with_category(
        &rule,
        budget.as_ref(),
        category.as_ref(),
    ))
}

/// The scheduler step: posts every due occurrence (catching up in order,
/// capped), flags rules whose budget/category became unusable, generates
/// reminders, cleans up expired archived budgets, and purges accounts whose
/// deletion grace period has passed.
pub async fn process_due(
    pool: &PgPool,
    settings: &Settings,
    now: OffsetDateTime,
) -> Result<(), AppError> {
    let today = now.date();
    let due = recurring_repository::find_due(pool, today).await?;

    for scheduled in due {
        let ScheduledRule { rule, .. } = scheduled;
        // Catch up every missed occurrence in order, bounded by the safety cap.
        let mut current = rule.clone();
        let mut posted = 0;
        while current.next_run_at <= today && posted < MAX_CATCH_UP_OCCURRENCES {
            match post_and_advance(pool, &current).await {
                Ok(()) => {
                    posted += 1;
                    current.next_run_at = next_occurrence(
                        &cadence_from_rule(&current),
                        current.next_run_at + Duration::days(1),
                    );
                }
                Err(_) => {
                    recurring_repository::flag_needs_attention(pool, current.id).await?;
                    break;
                }
            }
        }
    }

    generate_reminders(pool, settings, today).await?;
    budget_repository::delete_expired_archived(pool, now - Duration::days(30)).await?;
    user_repository::purge_deleted_before(pool, now - Duration::days(ACCOUNT_DELETION_GRACE_DAYS))
        .await?;
    Ok(())
}

/// Posts one occurrence as an expense transaction and advances the rule.
///
/// Idempotency comes from the unique `(rule, occurrence, 'posted')` reminder
/// row: it is claimed first, so even a worker restart can never double-post
/// an occurrence. If posting fails the claim is released so a later pass can
/// retry.
async fn post_and_advance(pool: &PgPool, rule: &RecurringRule) -> Result<(), AppError> {
    let posted_date = rule.next_run_at;
    let claimed =
        recurring_repository::record_reminder(pool, rule.id, posted_date, "posted").await?;
    if !claimed {
        // Already posted for this occurrence; just move the schedule forward.
        let next = next_occurrence(&cadence_from_rule(rule), posted_date + Duration::days(1));
        return recurring_repository::advance(pool, rule.id, next, Some(posted_date)).await;
    }

    let post = async {
        let budget = budget_repository::find_owned(pool, rule.user_id, rule.budget_id)
            .await?
            .filter(|budget| budget.archived_at.is_none())
            .ok_or(AppError::NotFound)?;
        let category = category_repository::find_owned(pool, rule.user_id, rule.budget_category_id)
            .await?
            .filter(|category| category.is_active)
            .ok_or(AppError::NotFound)?;

        let new_transaction = NewTransaction {
            budget_id: budget.id,
            budget_category_id: category.id,
            merchant_name: rule.merchant_name.as_deref(),
            description: rule.name.trim(),
            amount: rule.amount,
            transaction_date: posted_date,
            payment_method: rule.payment_method.trim(),
            notes: Some("Recorded automatically from a recurring rule"),
        };
        // Automatic postings record one itemized row (name = rule, quantity 1,
        // unit price = the amount) so they read like manual purchases and feed
        // the item price history.
        let items = vec![NewTransactionItem {
            name: rule.name.trim().to_owned(),
            normalized_name: rule.name.trim().to_lowercase(),
            quantity: Decimal::ONE,
            unit_price: rule.amount,
            line_total: rule.amount,
        }];
        transaction_repository::create_transaction(pool, rule.user_id, &new_transaction, &items)
            .await?;
        let next = next_occurrence(&cadence_from_rule(rule), posted_date + Duration::days(1));
        recurring_repository::advance(pool, rule.id, next, Some(posted_date)).await?;
        Ok(())
    }
    .await;

    if post.is_err() {
        // Release the claim so the occurrence can be retried.
        recurring_repository::delete_reminder(pool, rule.id, posted_date, "posted").await?;
        return post;
    }

    Ok(())
}

/// Generates the 5-day and due-day reminders for every active rule and sends
/// the email the first time each is generated.
async fn generate_reminders(
    pool: &PgPool,
    settings: &Settings,
    today: Date,
) -> Result<(), AppError> {
    let horizon = today + Duration::days(reminder_lead_days(pool).await);
    let scheduled = recurring_repository::find_upcoming_all(pool, horizon).await?;

    for ScheduledRule {
        rule,
        user_email,
        user_name,
    } in scheduled
    {
        let days_until = (rule.next_run_at - today).whole_days();
        let kind = if days_until == 0 { "due" } else { "upcoming" };
        let is_new =
            recurring_repository::record_reminder(pool, rule.id, rule.next_run_at, kind).await?;

        if is_new {
            email_service::send_recurring_reminder(
                settings,
                &user_email,
                &user_name,
                &rule.name,
                &format_money(rule.amount),
                &rule.next_run_at,
                kind,
            )
            .await;
        }
    }

    Ok(())
}

/// Computes the first occurrence of a cadence on or after `on_or_after`.
fn next_occurrence(cadence: &Cadence, on_or_after: Date) -> Date {
    match cadence.kind {
        "weekly" => {
            let target = cadence.weekday.expect("validated weekly cadence");
            let mut candidate = on_or_after;
            while candidate.weekday().number_days_from_monday() != target {
                candidate += Duration::days(1);
            }
            candidate
        }
        "monthly" => {
            let target_day = cadence.day_of_month.expect("validated monthly cadence");
            let mut year = on_or_after.year();
            let mut month = on_or_after.month();
            loop {
                let day = (target_day as u8).min(days_in_month(year, month));
                let candidate =
                    Date::from_calendar_date(year, month, day).expect("clamped day is valid");
                if candidate >= on_or_after {
                    return candidate;
                }
                // Move to the next month.
                if month == Month::December {
                    year += 1;
                    month = Month::January;
                } else {
                    month = month.next();
                }
            }
        }
        "yearly" => {
            let target_month = cadence.yearly_month.expect("validated yearly cadence");
            let target_day = cadence.yearly_day.expect("validated yearly cadence");
            let mut year = on_or_after.year();
            loop {
                let month = Month::try_from(target_month as u8).expect("validated 1-12");
                let day = (target_day as u8).min(days_in_month(year, month));
                let candidate =
                    Date::from_calendar_date(year, month, day).expect("clamped day is valid");
                if candidate >= on_or_after {
                    return candidate;
                }
                year += 1;
            }
        }
        // Validated cadences never reach this arm.
        _ => on_or_after,
    }
}

fn days_in_month(year: i32, month: Month) -> u8 {
    let (next_year, next_month) = if month == Month::December {
        (year + 1, Month::January)
    } else {
        (year, month.next())
    };
    let first_of_next =
        Date::from_calendar_date(next_year, next_month, 1).expect("first of month is valid");
    (first_of_next - Duration::days(1)).day()
}

/// Parsed, validated cadence parameters. `weekday` is days from Monday (0-6).
#[derive(Debug, Clone, Copy)]
struct Cadence {
    kind: &'static str,
    weekday: Option<u8>,
    day_of_month: Option<i16>,
    yearly_month: Option<i16>,
    yearly_day: Option<i16>,
}

/// Validates the cadence name and its required parameters.
fn validate_cadence(
    cadence: &str,
    weekday: Option<i16>,
    day_of_month: Option<i16>,
    yearly_month: Option<i16>,
    yearly_day: Option<i16>,
) -> Result<Cadence, AppError> {
    let invalid = || {
        AppError::Validation(std::collections::BTreeMap::from([(
            "cadence".to_owned(),
            vec!["Must include the parameters for the selected cadence".to_owned()],
        )]))
    };

    match cadence.trim() {
        "weekly" => {
            let weekday = weekday.ok_or_else(invalid)?;
            if !(0..=6).contains(&weekday) {
                return Err(invalid());
            }
            Ok(Cadence {
                kind: "weekly",
                weekday: Some(u8::try_from(weekday).expect("checked 0-6")),
                day_of_month: None,
                yearly_month: None,
                yearly_day: None,
            })
        }
        "monthly" => {
            let day_of_month = day_of_month.ok_or_else(invalid)?;
            if !(1..=31).contains(&day_of_month) {
                return Err(invalid());
            }
            Ok(Cadence {
                kind: "monthly",
                weekday: None,
                day_of_month: Some(day_of_month),
                yearly_month: None,
                yearly_day: None,
            })
        }
        "yearly" => {
            let (yearly_month, yearly_day) = match (yearly_month, yearly_day) {
                (Some(month), Some(day)) => (month, day),
                _ => return Err(invalid()),
            };
            if !(1..=12).contains(&yearly_month) || !(1..=31).contains(&yearly_day) {
                return Err(invalid());
            }
            Ok(Cadence {
                kind: "yearly",
                weekday: None,
                day_of_month: None,
                yearly_month: Some(yearly_month),
                yearly_day: Some(yearly_day),
            })
        }
        _ => Err(invalid()),
    }
}

/// Rebuilds the parsed cadence from a stored rule.
fn cadence_from_rule(rule: &RecurringRule) -> Cadence {
    Cadence {
        kind: match rule.cadence.as_str() {
            "weekly" => "weekly",
            "yearly" => "yearly",
            _ => "monthly",
        },
        weekday: rule.weekday.map(|value| value as u8),
        day_of_month: rule.day_of_month,
        yearly_month: rule.yearly_month,
        yearly_day: rule.yearly_day,
    }
}

/// Validates that a budget is owned and usable (not archived).
async fn ensure_budget_usable(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
) -> Result<Budget, AppError> {
    let budget = budget_repository::find_owned(pool, user_id, budget_id)
        .await?
        .ok_or(AppError::NotFound)?;
    if budget.archived_at.is_some() {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "budget_id".to_owned(),
            vec!["This budget is archived".to_owned()],
        )])));
    }
    Ok(budget)
}

/// Trims an optional merchant name, collapsing empty results to `None`.
fn squished(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Normalizes the payment method, defaulting to `Other` when omitted.
fn payment_method_for(value: Option<&str>) -> &str {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("Other")
}

/// Validates that a category is owned and active.
async fn ensure_category_usable(
    pool: &PgPool,
    user_id: Uuid,
    category_id: Uuid,
) -> Result<(), AppError> {
    let category = category_repository::find_owned(pool, user_id, category_id)
        .await?
        .ok_or(AppError::NotFound)?;
    if !category.is_active {
        return Err(AppError::Validation(std::collections::BTreeMap::from([(
            "budget_category_id".to_owned(),
            vec!["This category is archived".to_owned()],
        )])));
    }
    Ok(())
}

/// Maps a rule to its API response with the budget's currency attached.
fn rule_response(
    rule: &RecurringRule,
    budget: Option<&Budget>,
) -> crate::dto::budget::RecurringResponse {
    crate::dto::budget::RecurringResponse {
        id: rule.id,
        name: rule.name.clone(),
        amount: format_money(rule.amount),
        merchant_name: rule.merchant_name.clone(),
        payment_method: rule.payment_method.clone(),
        currency: budget
            .map(|budget| budget.currency.clone())
            .unwrap_or_else(|| "PHP".to_owned()),
        budget: budget.map(|budget| crate::dto::budget::BudgetSummary {
            id: budget.id,
            name: budget.name.clone(),
            currency: budget.currency.clone(),
        }),
        category: None,
        cadence: rule.cadence.clone(),
        weekday: rule.weekday,
        day_of_month: rule.day_of_month,
        yearly_month: rule.yearly_month,
        yearly_day: rule.yearly_day,
        next_run_at: format_date(rule.next_run_at),
        is_active: rule.is_active,
        needs_attention: rule.needs_attention,
    }
}

/// Maps a rule to its API response with both budget and category summaries.
fn rule_response_with_category(
    rule: &RecurringRule,
    budget: Option<&Budget>,
    category: Option<&crate::models::budget::BudgetCategory>,
) -> crate::dto::budget::RecurringResponse {
    let mut response = rule_response(rule, budget);
    response.category = category.map(presenters::category_summary);
    response
}

/// Today's date in UTC, the scheduler's reference point.
fn today() -> Date {
    OffsetDateTime::now_utc().date()
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    fn monthly(day: i16) -> Cadence {
        validate_cadence("monthly", None, Some(day), None, None).expect("valid monthly cadence")
    }

    fn weekly(weekday: i16) -> Cadence {
        validate_cadence("weekly", Some(weekday), None, None, None).expect("valid weekly cadence")
    }

    #[test]
    fn monthly_thirty_first_clamps_to_short_months() {
        let cadence = monthly(31);
        // The scheduled date itself is due the same day.
        assert_eq!(
            next_occurrence(&cadence, date!(2026 - 01 - 31)),
            date!(2026 - 01 - 31)
        );
        // February 2026 has 28 days, so the occurrence clamps to the 28th;
        // the following month returns to the real 31st.
        assert_eq!(
            next_occurrence(&cadence, date!(2026 - 02 - 01)),
            date!(2026 - 02 - 28)
        );
        assert_eq!(
            next_occurrence(&cadence, date!(2026 - 03 - 01)),
            date!(2026 - 03 - 31)
        );
    }

    #[test]
    fn monthly_thirty_first_never_drifts_after_clamping() {
        // Simulates the scheduler: every next run is computed from the
        // scheduled date, so clamped short months recover to the real day
        // instead of settling on the 28th/30th forever.
        let cadence = monthly(31);
        let mut current = date!(2026 - 01 - 31);
        let expected = [
            date!(2026 - 02 - 28),
            date!(2026 - 03 - 31),
            date!(2026 - 04 - 30),
        ];
        for expected_date in expected {
            current = next_occurrence(&cadence, current + Duration::days(1));
            assert_eq!(current, expected_date);
        }
    }

    #[test]
    fn yearly_feb_twenty_nine_clamps_to_feb_twenty_eight_off_years() {
        let cadence = validate_cadence("yearly", None, None, Some(2), Some(29))
            .expect("valid yearly cadence");
        // 2028 is a leap year; 2029-2031 are not, so the anniversary lands on
        // the 28th until the next leap year restores the 29th.
        assert_eq!(
            next_occurrence(&cadence, date!(2028 - 03 - 01)),
            date!(2029 - 02 - 28)
        );
        assert_eq!(
            next_occurrence(&cadence, date!(2031 - 03 - 01)),
            date!(2032 - 02 - 29)
        );
    }

    #[test]
    fn weekly_advances_to_the_next_matching_weekday() {
        let cadence = weekly(4); // Friday = 4 days from Monday
        // Wednesday hits Friday of the same week; Friday is same-day.
        assert_eq!(
            next_occurrence(&cadence, date!(2026 - 12 - 09)),
            date!(2026 - 12 - 11)
        );
        assert_eq!(
            next_occurrence(&cadence, date!(2026 - 12 - 11)),
            date!(2026 - 12 - 11)
        );
        // Saturday rolls to the following Friday.
        assert_eq!(
            next_occurrence(&cadence, date!(2026 - 12 - 12)),
            date!(2026 - 12 - 18)
        );
    }

    #[test]
    fn monthly_on_or_after_returns_same_day_when_it_matches() {
        let cadence = monthly(15);
        assert_eq!(
            next_occurrence(&cadence, date!(2026 - 12 - 15)),
            date!(2026 - 12 - 15)
        );
        assert_eq!(
            next_occurrence(&cadence, date!(2026 - 12 - 16)),
            date!(2027 - 01 - 15)
        );
    }

    #[test]
    fn validate_cadence_rejects_missing_or_invalid_parameters() {
        assert!(validate_cadence("monthly", None, None, None, None).is_err());
        assert!(validate_cadence("monthly", None, Some(32), None, None).is_err());
        assert!(validate_cadence("weekly", None, None, None, None).is_err());
        assert!(validate_cadence("weekly", Some(7), None, None, None).is_err());
        assert!(validate_cadence("yearly", None, None, Some(13), Some(1)).is_err());
        assert!(validate_cadence("daily", None, None, None, None).is_err());
    }
}
