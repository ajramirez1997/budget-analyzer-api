use std::collections::{BTreeMap, HashMap};

use rust_decimal::prelude::ToPrimitive;
use rust_decimal::{Decimal, RoundingStrategy};
use sqlx::PgPool;
use uuid::Uuid;

use crate::{
    dto::{
        price_watch::{
            NearbyDeal, NearbyDealsData, PriceWatchItemData, PriceWatchItemSummary,
            PriceWatchPurchase, PriceWatchSummaryData,
        },
        validation::{format_date, format_money, format_quantity},
    },
    errors::AppError,
    repositories::{price_watch_repository, transaction_repository},
    services::app_settings_service,
};

/// Minimum percentage saving a community price must offer before it is
/// surfaced as a nearby deal.
pub const PRICE_DEAL_THRESHOLD_PCT: f64 = 10.0;

/// Fallback display currency for an item that has no recorded purchases and no
/// budgets yet; matches the database default for budget currencies.
const DEFAULT_CURRENCY: &str = "PHP";

/// Aggregates the user's own purchase history into per-item price statistics.
pub async fn summary(pool: &PgPool, user_id: Uuid) -> Result<PriceWatchSummaryData, AppError> {
    let rows = price_watch_repository::summary_rows(pool, user_id).await?;
    let items = rows
        .into_iter()
        .map(|row| PriceWatchItemSummary {
            name: row.name,
            display_name: row.display_name,
            currency: row.currency,
            last_price: format_money(row.last_price),
            avg_price: format_money(row.avg_price),
            min_price: format_money(row.min_price),
            max_price: format_money(row.max_price),
            purchase_count: row.purchase_count,
            last_purchased_at: format_date(row.last_purchased_at),
            merchants: row.merchants,
        })
        .collect();
    Ok(PriceWatchSummaryData { items })
}

/// Returns the per-purchase time series for one item name, matched after
/// whitespace squashing and lowercasing; an empty series is a valid response.
pub async fn item_history(
    pool: &PgPool,
    user_id: Uuid,
    name: &str,
) -> Result<PriceWatchItemData, AppError> {
    let normalized_name = transaction_repository::squish(name).to_lowercase();
    if normalized_name.is_empty() {
        return Err(AppError::Validation(BTreeMap::from([(
            "name".to_owned(),
            vec!["Must be provided".to_owned()],
        )])));
    }

    let rows = price_watch_repository::item_purchases(pool, user_id, &normalized_name).await?;
    // Rows are ordered oldest first, so the tail carries the most recent raw
    // spelling and the currency those purchases were made in.
    let display_name = rows
        .last()
        .map(|row| row.raw_item_name.clone())
        .unwrap_or_else(|| transaction_repository::squish(name));
    let currency = match rows.last() {
        Some(row) => row.currency.clone(),
        None => price_watch_repository::latest_budget_currency(pool, user_id)
            .await?
            .unwrap_or_else(|| DEFAULT_CURRENCY.to_owned()),
    };
    let purchases = rows
        .into_iter()
        .map(|row| PriceWatchPurchase {
            transaction_date: format_date(row.transaction_date),
            merchant_name: row.merchant_name,
            unit_price: format_money(row.unit_price),
            quantity: format_quantity(row.quantity),
        })
        .collect();
    Ok(PriceWatchItemData {
        name: normalized_name,
        display_name,
        currency,
        purchases,
    })
}

/// Surfaces community deals: items the requester recently bought at a merchant
/// that other price-sharing shoppers recently paid meaningfully less for at the
/// same-named merchant. Results are anonymized and sorted by saving.
pub async fn nearby_deals(pool: &PgPool, user_id: Uuid) -> Result<NearbyDealsData, AppError> {
    let (requester_prices, community_prices) = tokio::try_join!(
        price_watch_repository::requester_recent_prices(pool, user_id),
        price_watch_repository::community_recent_prices(pool, user_id),
    )?;
    let community_by_key = community_prices
        .into_iter()
        .map(|row| {
            (
                (
                    row.name.clone(),
                    row.merchant_name.clone(),
                    row.currency.clone(),
                ),
                row,
            )
        })
        .collect::<HashMap<_, _>>();

    let mut deals = Vec::new();
    for price in requester_prices {
        let Some(community) = community_by_key.get(&(
            price.name.clone(),
            price.merchant_name.clone(),
            price.currency.clone(),
        )) else {
            continue;
        };
        // The query already enforces these floors; re-checking keeps the deal
        // contract explicit and independent of the SQL's HAVING clause.
        if community.sample_count < 2 || community.distinct_users < 2 {
            continue;
        }
        let Some(discount) = discount_pct(price.last_price, community.avg_recent_price) else {
            continue;
        };
        // The threshold is admin-editable; read it once per call.
        let threshold = app_settings_service::get_i64(pool, "price_deal_threshold_pct")
            .await
            .map(|value| value as f64)
            .unwrap_or(PRICE_DEAL_THRESHOLD_PCT);
        if !is_deal_worthy(discount, threshold) {
            continue;
        }
        deals.push((
            discount,
            NearbyDeal {
                merchant_name: price.display_merchant_name,
                name: price.name,
                display_name: price.display_name,
                currency: price.currency,
                your_last_price: format_money(price.last_price),
                avg_recent_price: format_money(community.avg_recent_price),
                sample_count: community.sample_count,
                discount_pct: format!("{discount:.1}"),
                last_seen_month: community.last_seen_month.clone(),
            },
        ));
    }

    deals.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.merchant_name.cmp(&right.1.merchant_name))
            .then_with(|| left.1.name.cmp(&right.1.name))
    });
    Ok(NearbyDealsData {
        deals: deals.into_iter().map(|(_, deal)| deal).collect(),
    })
}

/// Computes how much cheaper `theirs` is than `yours` as a percentage, rounded
/// half-up to one decimal place; `None` when `yours` is not a positive price.
fn discount_pct(yours: Decimal, theirs: Decimal) -> Option<Decimal> {
    if yours <= Decimal::ZERO {
        return None;
    }
    let pct = (yours - theirs) / yours * Decimal::from(100);
    Some(pct.round_dp_with_strategy(1, RoundingStrategy::MidpointAwayFromZero))
}

/// Whether a rounded discount clears the deal threshold.
fn is_deal_worthy(discount: Decimal, threshold_pct: f64) -> bool {
    discount
        .to_f64()
        .is_some_and(|value| value >= threshold_pct)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    /// The contract example: 7.10 paid against an 8.50 last price saves 16.5%.
    fn discount_matches_contract_example() {
        let discount = discount_pct(
            Decimal::from_str("8.50").unwrap(),
            Decimal::from_str("7.10").unwrap(),
        )
        .unwrap();
        assert_eq!(format!("{discount:.1}"), "16.5");
        assert!(is_deal_worthy(discount, PRICE_DEAL_THRESHOLD_PCT));
    }

    #[test]
    /// Fractional results round half-up to one decimal place (12.25 -> 12.3).
    fn discount_rounds_half_up() {
        let discount = discount_pct(
            Decimal::from_str("100.00").unwrap(),
            Decimal::from_str("87.75").unwrap(),
        )
        .unwrap();
        assert_eq!(format!("{discount:.1}"), "12.3");
    }

    #[test]
    /// A saving of exactly the threshold still qualifies as a deal.
    fn discount_at_threshold_qualifies() {
        let discount = discount_pct(
            Decimal::from_str("100.00").unwrap(),
            Decimal::from_str("90.00").unwrap(),
        )
        .unwrap();
        assert_eq!(format!("{discount:.1}"), "10.0");
        assert!(is_deal_worthy(discount, PRICE_DEAL_THRESHOLD_PCT));
    }

    #[test]
    /// Savings below the threshold are not surfaced as deals.
    fn discount_below_threshold_is_rejected() {
        let discount = discount_pct(
            Decimal::from_str("10.00").unwrap(),
            Decimal::from_str("9.50").unwrap(),
        )
        .unwrap();
        assert_eq!(format!("{discount:.1}"), "5.0");
        assert!(!is_deal_worthy(discount, PRICE_DEAL_THRESHOLD_PCT));
    }

    #[test]
    /// A zero or negative own price cannot produce a percentage saving.
    fn discount_requires_a_positive_own_price() {
        assert!(discount_pct(Decimal::ZERO, Decimal::from_str("5.00").unwrap()).is_none());
        assert!(discount_pct(Decimal::from_str("-8.50").unwrap(), Decimal::ONE).is_none());
    }
}
