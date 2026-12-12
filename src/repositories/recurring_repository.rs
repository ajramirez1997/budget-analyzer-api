use sqlx::PgPool;
use time::Date;
use uuid::Uuid;

use crate::{errors::AppError, models::budget::RecurringRule};

const RULE_COLUMNS: &str = "id, user_id, name, amount, merchant_name, payment_method, budget_id, \
     budget_category_id, cadence, weekday, day_of_month, yearly_month, yearly_day, start_date, \
     next_run_at, last_posted_date, is_active, needs_attention, created_at, updated_at";

/// Inserts a recurring rule; the caller computes and validates the first
/// occurrence date.
#[allow(clippy::too_many_arguments)]
pub async fn create(
    pool: &PgPool,
    user_id: Uuid,
    name: &str,
    amount: rust_decimal::Decimal,
    merchant_name: Option<&str>,
    payment_method: &str,
    budget_id: Uuid,
    budget_category_id: Uuid,
    cadence: &str,
    weekday: Option<i16>,
    day_of_month: Option<i16>,
    yearly_month: Option<i16>,
    yearly_day: Option<i16>,
    start_date: Date,
    next_run_at: Date,
) -> Result<RecurringRule, AppError> {
    sqlx::query_as::<_, RecurringRule>(super::const_sql(format!(
        "INSERT INTO recurring_rules \
         (id, user_id, name, amount, merchant_name, payment_method, budget_id, \
          budget_category_id, cadence, weekday, day_of_month, yearly_month, yearly_day, \
          start_date, next_run_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15) \
         RETURNING {RULE_COLUMNS}"
    )))
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(name)
    .bind(amount)
    .bind(merchant_name)
    .bind(payment_method)
    .bind(budget_id)
    .bind(budget_category_id)
    .bind(cadence)
    .bind(weekday)
    .bind(day_of_month)
    .bind(yearly_month)
    .bind(yearly_day)
    .bind(start_date)
    .bind(next_run_at)
    .fetch_one(pool)
    .await
    .map_err(AppError::from)
}

/// Lists the user's recurring rules, soonest occurrence first.
pub async fn list_for_user(pool: &PgPool, user_id: Uuid) -> Result<Vec<RecurringRule>, AppError> {
    sqlx::query_as::<_, RecurringRule>(super::const_sql(format!(
        "SELECT {RULE_COLUMNS} FROM recurring_rules WHERE user_id = $1 \
         ORDER BY is_active DESC, next_run_at ASC, name ASC"
    )))
    .bind(user_id)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Owner-scoped lookup for one rule.
pub async fn find_owned(
    pool: &PgPool,
    user_id: Uuid,
    id: Uuid,
) -> Result<Option<RecurringRule>, AppError> {
    sqlx::query_as::<_, RecurringRule>(super::const_sql(format!(
        "SELECT {RULE_COLUMNS} FROM recurring_rules WHERE id = $1 AND user_id = $2"
    )))
    .bind(id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Updates a rule's editable fields; the caller recomputes the next
/// occurrence so edits apply from the next occurrence onward.
#[allow(clippy::too_many_arguments)]
pub async fn update(
    pool: &PgPool,
    user_id: Uuid,
    id: Uuid,
    name: &str,
    amount: rust_decimal::Decimal,
    merchant_name: Option<&str>,
    payment_method: &str,
    budget_id: Uuid,
    budget_category_id: Uuid,
    cadence: &str,
    weekday: Option<i16>,
    day_of_month: Option<i16>,
    yearly_month: Option<i16>,
    yearly_day: Option<i16>,
    next_run_at: Date,
) -> Result<Option<RecurringRule>, AppError> {
    sqlx::query_as::<_, RecurringRule>(super::const_sql(format!(
        "UPDATE recurring_rules SET name = $3, amount = $4, merchant_name = $5, \
         payment_method = $6, budget_id = $7, budget_category_id = $8, cadence = $9, \
         weekday = $10, day_of_month = $11, yearly_month = $12, yearly_day = $13, \
         next_run_at = $14, needs_attention = FALSE, updated_at = NOW() \
         WHERE id = $1 AND user_id = $2 RETURNING {RULE_COLUMNS}"
    )))
    .bind(id)
    .bind(user_id)
    .bind(name)
    .bind(amount)
    .bind(merchant_name)
    .bind(payment_method)
    .bind(budget_id)
    .bind(budget_category_id)
    .bind(cadence)
    .bind(weekday)
    .bind(day_of_month)
    .bind(yearly_month)
    .bind(yearly_day)
    .bind(next_run_at)
    .fetch_optional(pool)
    .await
    .map_err(AppError::from)
}

/// Deletes a rule; posted transactions are never touched.
pub async fn delete_owned(pool: &PgPool, user_id: Uuid, id: Uuid) -> Result<bool, AppError> {
    let result = sqlx::query("DELETE FROM recurring_rules WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user_id)
        .execute(pool)
        .await
        .map_err(AppError::from)?;
    Ok(result.rows_affected() > 0)
}

/// Sets a rule's active flag (pause/resume).
pub async fn set_active(
    pool: &PgPool,
    user_id: Uuid,
    id: Uuid,
    is_active: bool,
) -> Result<bool, AppError> {
    let result = sqlx::query(
        "UPDATE recurring_rules SET is_active = $3, updated_at = NOW() \
         WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(user_id)
    .bind(is_active)
    .execute(pool)
    .await
    .map_err(AppError::from)?;
    Ok(result.rows_affected() > 0)
}

/// Advances a rule after posting or skipping an occurrence, recording the
/// posted date; called inside the same transaction as the posted transaction
/// so a crash can never double-post.
pub async fn advance(
    pool: &PgPool,
    rule_id: Uuid,
    next_run_at: Date,
    last_posted_date: Option<Date>,
) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE recurring_rules SET next_run_at = $2, last_posted_date = $3, \
         needs_attention = FALSE, updated_at = NOW() WHERE id = $1",
    )
    .bind(rule_id)
    .bind(next_run_at)
    .bind(last_posted_date)
    .execute(pool)
    .await
    .map_err(AppError::from)?;
    Ok(())
}

/// Flags a rule that could not post (archived budget, archived category).
pub async fn flag_needs_attention(pool: &PgPool, rule_id: Uuid) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE recurring_rules SET needs_attention = TRUE, updated_at = NOW() WHERE id = $1",
    )
    .bind(rule_id)
    .execute(pool)
    .await
    .map_err(AppError::from)?;
    Ok(())
}

/// Loads every active, healthy rule whose occurrence is due on or before
/// `today`, joined with the owner's email and name for reminders.
pub async fn find_due(
    pool: &PgPool,
    today: Date,
) -> Result<Vec<crate::models::budget::ScheduledRule>, AppError> {
    sqlx::query_as::<_, crate::models::budget::ScheduledRule>(
        "SELECT r.id, r.user_id, r.name, r.amount, r.merchant_name, r.payment_method, \
         r.budget_id, r.budget_category_id, r.cadence, r.weekday, r.day_of_month, \
         r.yearly_month, r.yearly_day, r.start_date, r.next_run_at, r.last_posted_date, \
         r.is_active, r.needs_attention, r.created_at, r.updated_at, \
         u.email AS user_email, u.name AS user_name \
         FROM recurring_rules r JOIN users u ON u.id = r.user_id \
         WHERE r.is_active AND NOT r.needs_attention AND r.next_run_at <= $1 \
         ORDER BY r.next_run_at ASC",
    )
    .bind(today)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Loads the user's rules due within the horizon (upcoming + overdue), for
/// the notification bell and dashboard strip.
pub async fn find_upcoming(
    pool: &PgPool,
    user_id: Uuid,
    horizon: Date,
) -> Result<Vec<RecurringRule>, AppError> {
    sqlx::query_as::<_, RecurringRule>(super::const_sql(format!(
        "SELECT {RULE_COLUMNS} FROM recurring_rules \
         WHERE user_id = $1 AND is_active AND NOT needs_attention \
         AND next_run_at <= $2 ORDER BY next_run_at ASC"
    )))
    .bind(user_id)
    .bind(horizon)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Loads every active, healthy rule with an occurrence on or before the
/// horizon across all users, joined with the owner for reminders.
pub async fn find_upcoming_all(
    pool: &PgPool,
    horizon: Date,
) -> Result<Vec<crate::models::budget::ScheduledRule>, AppError> {
    sqlx::query_as::<_, crate::models::budget::ScheduledRule>(
        "SELECT r.id, r.user_id, r.name, r.amount, r.merchant_name, r.payment_method, \
         r.budget_id, r.budget_category_id, r.cadence, r.weekday, r.day_of_month, \
         r.yearly_month, r.yearly_day, r.start_date, r.next_run_at, r.last_posted_date, \
         r.is_active, r.needs_attention, r.created_at, r.updated_at, \
         u.email AS user_email, u.name AS user_name \
         FROM recurring_rules r JOIN users u ON u.id = r.user_id \
         WHERE r.is_active AND NOT r.needs_attention AND r.next_run_at <= $1 \
         ORDER BY r.next_run_at ASC",
    )
    .bind(horizon)
    .fetch_all(pool)
    .await
    .map_err(AppError::from)
}

/// Records that a reminder of a kind was sent for a rule's occurrence;
/// returns `false` when one was already sent, so emails never repeat.
pub async fn record_reminder(
    pool: &PgPool,
    rule_id: Uuid,
    occurrence_date: Date,
    kind: &str,
) -> Result<bool, AppError> {
    let result = sqlx::query(
        "INSERT INTO recurring_reminders (id, rule_id, occurrence_date, kind) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (rule_id, occurrence_date, kind) DO NOTHING",
    )
    .bind(Uuid::new_v4())
    .bind(rule_id)
    .bind(occurrence_date)
    .bind(kind)
    .execute(pool)
    .await
    .map_err(AppError::from)?;
    Ok(result.rows_affected() > 0)
}

/// Deletes a reminder claim; used to release the posted-occurrence claim when
/// posting fails so a later pass can retry.
pub async fn delete_reminder(
    pool: &PgPool,
    rule_id: Uuid,
    occurrence_date: Date,
    kind: &str,
) -> Result<(), AppError> {
    sqlx::query(
        "DELETE FROM recurring_reminders \
         WHERE rule_id = $1 AND occurrence_date = $2 AND kind = $3",
    )
    .bind(rule_id)
    .bind(occurrence_date)
    .bind(kind)
    .execute(pool)
    .await
    .map_err(AppError::from)?;
    Ok(())
}

/// Reports whether any rule (active or paused) references a category, so the
/// category can refuse archiving while a rule depends on it.
pub async fn count_for_category(pool: &PgPool, category_id: Uuid) -> Result<i64, AppError> {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM recurring_rules WHERE budget_category_id = $1",
    )
    .bind(category_id)
    .fetch_one(pool)
    .await
    .map_err(AppError::from)
}
