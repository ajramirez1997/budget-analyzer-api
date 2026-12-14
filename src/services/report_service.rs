//! Aggregates spending history for the Reports screen: totals per category
//! and in total over an arbitrary date range, plus top merchants. Read-only.
//!
//! Bucket granularity adapts to the range: daily for spans up to 45 days
//! (covers all weekly and single-month periods), calendar months beyond.

use std::collections::BTreeMap;

use sqlx::PgPool;
use time::{Date, Duration, Month, OffsetDateTime};
use uuid::Uuid;

use crate::{
    dto::{
        report::{
            AiInsight, AiInsightsData, CategoryBucketReport, MerchantReport, ReportData,
            TopMerchantsData,
        },
        validation::format_money,
    },
    errors::AppError,
    models::budget::Budget,
    repositories::{budget_repository, report_repository},
    services::ocr_service,
};

/// Ranges up to this many days are bucketed by day; longer ones by month.
const DAILY_BUCKET_MAX_DAYS: i64 = 45;

/// Builds the Reports payload for one budget over an inclusive date range.
pub async fn spending_report(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
    from: Date,
    to: Date,
) -> Result<ReportData, AppError> {
    budget_repository::find_owned(pool, user_id, budget_id)
        .await?
        .ok_or_else(|| {
            AppError::Validation(std::collections::BTreeMap::from([(
                "budget_id".to_owned(),
                vec!["Budget not found".to_owned()],
            )]))
        })?;

    let daily = (to - from).whole_days() < DAILY_BUCKET_MAX_DAYS;

    let (category_rows, total_rows, buckets) = if daily {
        let buckets = day_buckets(from, to);
        let (categories, totals) = tokio::try_join!(
            report_repository::category_totals_daily(pool, user_id, budget_id, from, to),
            report_repository::totals_daily(pool, user_id, budget_id, from, to)
        )?;
        (categories, totals, buckets)
    } else {
        let buckets = month_buckets(from, to);
        let (categories, totals) = tokio::try_join!(
            report_repository::category_totals_monthly(pool, user_id, budget_id, from, to),
            report_repository::totals_monthly(pool, user_id, budget_id, from, to)
        )?;
        (categories, totals, buckets)
    };

    let mut total_by_bucket: BTreeMap<String, String> = BTreeMap::new();
    for row in total_rows {
        total_by_bucket.insert(row.bucket, format_money(row.total));
    }
    // Buckets with no spending still appear, so charts show gaps as zero.
    for bucket in &buckets {
        total_by_bucket
            .entry(bucket.clone())
            .or_insert_with(|| format_money(rust_decimal::Decimal::ZERO));
    }

    let mut category_map: BTreeMap<Uuid, CategoryBucketReport> = BTreeMap::new();
    for row in category_rows {
        let entry = category_map
            .entry(row.category_id)
            .or_insert_with(|| CategoryBucketReport {
                id: row.category_id,
                name: row.category_name,
                color: row.category_color,
                by_bucket: BTreeMap::new(),
            });
        entry.by_bucket.insert(row.bucket, format_money(row.total));
    }

    Ok(ReportData {
        granularity: if daily { "daily" } else { "monthly" }.to_owned(),
        buckets,
        total_by_bucket,
        categories: category_map.into_values().collect(),
    })
}

/// The top merchants by spending for the covered range.
pub async fn top_merchants(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
    from: Date,
    to: Date,
) -> Result<TopMerchantsData, AppError> {
    budget_repository::find_owned(pool, user_id, budget_id)
        .await?
        .ok_or_else(|| {
            AppError::Validation(std::collections::BTreeMap::from([(
                "budget_id".to_owned(),
                vec!["Budget not found".to_owned()],
            )]))
        })?;

    let rows = report_repository::top_merchants(pool, user_id, budget_id, from, to, 10).await?;

    let merchants = rows
        .into_iter()
        .map(|row| MerchantReport {
            merchant_name: row.merchant_name,
            total: format_money(row.total),
            transaction_count: row.transaction_count,
            last_date: row.last_date.to_string(),
        })
        .collect();

    Ok(TopMerchantsData { merchants })
}

/// Every day in the inclusive range as `YYYY-MM-DD` (short ranges only).
fn day_buckets(from: Date, to: Date) -> Vec<String> {
    let mut buckets = Vec::new();
    let mut current = from;
    while current <= to {
        buckets.push(current.to_string());
        current += Duration::days(1);
    }
    buckets
}

/// Every calendar month touching the inclusive range as `YYYY-MM`.
fn month_buckets(from: Date, to: Date) -> Vec<String> {
    let mut buckets = Vec::new();
    let mut year = from.year();
    let mut month = from.month();
    loop {
        buckets.push(format!("{year:04}-{:02}", u8::from(month)));
        let first_of_month = Date::from_calendar_date(year, month, 1).expect("valid first");
        if first_of_month >= to {
            break;
        }
        if month == Month::December {
            year += 1;
            month = Month::January;
        } else {
            month = month.next();
        }
    }
    buckets
}

/// Month key for the AI insights cache (`YYYY-MM`, UTC).
fn current_month_key() -> String {
    let today = OffsetDateTime::now_utc().date();
    format!("{:04}-{:02}", today.year(), u8::from(today.month()))
}

/// The AI analyst persona for the insights generation.
const INSIGHTS_SYSTEM_PROMPT: &str = "You are a personal finance analyst. You receive an anonymous \
    monthly spending summary as JSON. Reply with ONLY a JSON object of the form \
    {\"insights\": [{\"title\": string, \"body\": string, \"severity\": \"info\"|\"warning\"|\"critical\"}]} \
    with 3 to 5 insights. Rules: base every statement strictly on the provided numbers; compare months \
    when the summary allows; mention budget utilization when a limit is present; keep each body to one or \
    two short sentences; use severity \"warning\" or \"critical\" only for clear overspending or spikes; \
    never invent data that is not in the summary.";

fn insights_error(message: impl Into<String>) -> AppError {
    AppError::Validation(std::collections::BTreeMap::from([(
        "ai".to_owned(),
        vec![message.into()],
    )]))
}

/// Extracts and validates the insights array from the model's reply.
fn parse_insights(content: &str) -> Result<Vec<AiInsight>, AppError> {
    let start = content
        .find('{')
        .ok_or_else(|| insights_error("no JSON object found"))?;
    let end = content
        .rfind('}')
        .ok_or_else(|| insights_error("no JSON object found"))?;
    if end < start {
        return Err(insights_error("malformed JSON object"));
    }
    let parsed: serde_json::Value = serde_json::from_str(&content[start..=end])
        .map_err(|_| insights_error("invalid JSON in model reply"))?;

    let mut insights = Vec::new();
    if let Some(items) = parsed.get("insights").and_then(|v| v.as_array()) {
        for item in items {
            let title = item
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_owned();
            let body = item
                .get("body")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_owned();
            if title.is_empty() || body.is_empty() {
                continue;
            }
            let severity = item
                .get("severity")
                .and_then(|v| v.as_str())
                .unwrap_or("info")
                .to_lowercase();
            let severity = match severity.as_str() {
                "warning" => "warning".to_owned(),
                "critical" => "critical".to_owned(),
                _ => "info".to_owned(),
            };
            insights.push(AiInsight {
                title,
                body,
                severity,
            });
            if insights.len() == 5 {
                break;
            }
        }
    }

    if insights.is_empty() {
        return Err(insights_error("model returned no usable insights"));
    }
    Ok(insights)
}

/// Generates AI insights for one budget: assembles the aggregate summary
/// (numbers only Ã¢â‚¬â€ no merchant names, notes, or item names), asks the
/// configured AI failover chain, validates the reply, and caches the result
/// for the current month.
pub async fn generate_ai_insights(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
    force: bool,
) -> Result<AiInsightsData, AppError> {
    let budget: Budget = budget_repository::find_owned(pool, user_id, budget_id)
        .await?
        .ok_or_else(|| {
            AppError::Validation(std::collections::BTreeMap::from([(
                "budget_id".to_owned(),
                vec!["Budget not found".to_owned()],
            )]))
        })?;

    let month = current_month_key();

    // Cache hit: serve the stored insights for this month unless forced.
    if !force
        && let Some(cached) =
            report_repository::find_insights(pool, user_id, budget_id, &month).await?
        && let Ok(insights) = serde_json::from_value::<Vec<AiInsight>>(cached)
        && !insights.is_empty()
    {
        return Ok(AiInsightsData {
            insights,
            month,
            cached: true,
        });
    }

    // Aggregate summary: numbers only. Last three calendar months.
    let from = first_of_month_n_back(3);
    let months_list = month_buckets(from, OffsetDateTime::now_utc().date());
    let total_rows = report_repository::totals_monthly(
        pool,
        user_id,
        budget_id,
        from,
        OffsetDateTime::now_utc().date(),
    )
    .await?;
    let category_rows = report_repository::category_totals_monthly(
        pool,
        user_id,
        budget_id,
        from,
        OffsetDateTime::now_utc().date(),
    )
    .await?;
    let merchant_rows = report_repository::top_merchants(
        pool,
        user_id,
        budget_id,
        from,
        OffsetDateTime::now_utc().date(),
        3,
    )
    .await?;

    let mut total_by_month = BTreeMap::new();
    for row in total_rows {
        total_by_month.insert(row.bucket, format_money(row.total));
    }
    for month in &months_list {
        total_by_month
            .entry(month.clone())
            .or_insert_with(|| format_money(rust_decimal::Decimal::ZERO));
    }

    let last_month = months_list.last().cloned().unwrap_or_default();
    let mut category_totals_last_month = BTreeMap::new();
    for row in &category_rows {
        if row.bucket == last_month {
            category_totals_last_month.insert(row.category_name.clone(), format_money(row.total));
        }
    }

    let spending_limit = budget.spending_limit.normalize().to_string();
    let utilization = if budget.spending_limit.is_zero() {
        None
    } else {
        let current_total: rust_decimal::Decimal = total_by_month
            .get(&last_month)
            .and_then(|value| value.parse().ok())
            .unwrap_or(rust_decimal::Decimal::ZERO);
        Some(
            (current_total / budget.spending_limit * rust_decimal::Decimal::from(100))
                .round_dp(1)
                .to_string(),
        )
    };

    let summary = serde_json::json!({
        "budget": {
            "name": budget.name,
            "currency": budget.currency,
            "monthly_spending_limit": spending_limit,
            "utilization_percent_this_month": utilization,
        },
        "months": months_list,
        "total_by_month": total_by_month,
        "category_totals_last_month": category_totals_last_month,
        "top_merchants_last_month": merchant_rows
            .iter()
            .map(|row| serde_json::json!({
                "merchant_name": row.merchant_name,
                "total": format_money(row.total),
                "transaction_count": row.transaction_count,
            }))
            .collect::<Vec<_>>(),
    });

    let user_prompt = format!(
        "Generate spending insights from this summary:\n\n{}",
        serde_json::to_string_pretty(&summary).unwrap_or_else(|_| "{}".to_owned())
    );
    let content = ocr_service::complete_with_failover(INSIGHTS_SYSTEM_PROMPT, &user_prompt).await?;
    let insights = parse_insights(&content)?;

    let stored = serde_json::to_value(&insights).unwrap_or_else(|_| serde_json::json!([]));
    report_repository::upsert_insights(pool, user_id, budget_id, &month, &stored).await?;

    Ok(AiInsightsData {
        insights,
        month,
        cached: false,
    })
}

/// Returns the cached AI insights for one budget + current month, generating
/// them on first request.
pub async fn get_ai_insights(
    pool: &PgPool,
    user_id: Uuid,
    budget_id: Uuid,
) -> Result<AiInsightsData, AppError> {
    generate_ai_insights(pool, user_id, budget_id, false).await
}

/// The first day of the month `months - 1` months before the current one.
fn first_of_month_n_back(months: u32) -> Date {
    let today = OffsetDateTime::now_utc().date();
    let mut year = today.year();
    let mut month = today.month();
    for _ in 1..months {
        if month == Month::January {
            year -= 1;
            month = Month::December;
        } else {
            month = month.previous();
        }
    }
    Date::from_calendar_date(year, month, 1).expect("first of month is valid")
}
