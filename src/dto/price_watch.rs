use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Aggregate price statistics for one purchased item in one currency.
#[derive(Debug, Serialize, ToSchema)]
pub struct PriceWatchItemSummary {
    /// Normalized item name (whitespace-squashed, lowercased) used for matching.
    pub name: String,
    /// Most recent raw spelling recorded for this item.
    pub display_name: String,
    pub currency: String,
    pub last_price: String,
    pub avg_price: String,
    pub min_price: String,
    pub max_price: String,
    pub purchase_count: i64,
    /// Date of the most recent purchase, as `YYYY-MM-DD`.
    pub last_purchased_at: String,
    /// Distinct merchant names the item was bought from, in any order.
    pub merchants: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PriceWatchSummaryData {
    pub items: Vec<PriceWatchItemSummary>,
}

/// One recorded purchase of an item in the per-item time series.
#[derive(Debug, Serialize, ToSchema)]
pub struct PriceWatchPurchase {
    /// Purchase date as `YYYY-MM-DD`, ascending across the list.
    pub transaction_date: String,
    pub merchant_name: Option<String>,
    pub unit_price: String,
    pub quantity: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PriceWatchItemData {
    pub name: String,
    pub display_name: String,
    pub currency: String,
    pub purchases: Vec<PriceWatchPurchase>,
}

/// A community deal: other (anonymized) shoppers recently paid less at a
/// merchant the requester also buys from.
#[derive(Debug, Serialize, ToSchema)]
pub struct NearbyDeal {
    pub merchant_name: String,
    /// Normalized item name (whitespace-squashed, lowercased) used for matching.
    pub name: String,
    /// Most recent raw spelling recorded for this item.
    pub display_name: String,
    pub currency: String,
    pub your_last_price: String,
    pub avg_recent_price: String,
    /// Number of community purchases behind the average (never identifies anyone).
    pub sample_count: i64,
    /// Percentage saving, rounded to one decimal place (e.g. `"16.5"`).
    pub discount_pct: String,
    /// Most recent month a community purchase was seen, as `YYYY-MM`.
    pub last_seen_month: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct NearbyDealsData {
    pub deals: Vec<NearbyDeal>,
}

/// Query parameters for the per-item price time series.
#[derive(Debug, Deserialize)]
pub struct PriceWatchItemQuery {
    pub name: Option<String>,
}
