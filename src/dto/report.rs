//! Response DTOs for the Reports screen.
//!
//! Bucket keys are `BTreeMap<String, String>` so they serialize as sorted JSON
//! objects, ready for charting. Buckets are days for ranges up to 45 days and
//! calendar months for longer ranges.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

/// Spending totals for one budget over an arbitrary date range. Buckets are
/// days (`YYYY-MM-DD`) for short ranges and calendar months (`YYYY-MM`) for
/// longer ones.
#[derive(Debug, Serialize, ToSchema)]
pub struct ReportData {
    /// `daily` or `monthly` — the bucket granularity used.
    pub granularity: String,
    /// Bucket keys, oldest first.
    pub buckets: Vec<String>,
    /// Grand total per bucket, keyed by bucket.
    pub total_by_bucket: BTreeMap<String, String>,
    /// Per-category totals, keyed by bucket.
    pub categories: Vec<CategoryBucketReport>,
}

/// One category's spending across the covered buckets.
#[derive(Debug, Serialize, ToSchema)]
pub struct CategoryBucketReport {
    pub id: Uuid,
    pub name: String,
    pub color: String,
    /// Total per bucket, keyed by bucket.
    pub by_bucket: BTreeMap<String, String>,
}

/// The top merchants by spending inside the covered range.
#[derive(Debug, Serialize, ToSchema)]
pub struct TopMerchantsData {
    pub merchants: Vec<MerchantReport>,
}

/// One merchant's spending total.
#[derive(Debug, Serialize, ToSchema)]
pub struct MerchantReport {
    pub merchant_name: String,
    pub total: String,
    pub transaction_count: i64,
    pub last_date: String,
}

/// One AI-generated spending insight.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AiInsight {
    pub title: String,
    pub body: String,
    /// `info`, `warning`, or `critical`.
    pub severity: String,
}

/// The AI insights for one budget + month.
#[derive(Debug, Serialize, ToSchema)]
pub struct AiInsightsData {
    pub insights: Vec<AiInsight>,
    /// The covered month (`YYYY-MM`).
    pub month: String,
    /// True when served from the cache instead of a fresh AI call.
    pub cached: bool,
}

/// Query parameters for the report endpoints.
#[derive(Debug, Deserialize)]
pub struct ReportRangeQuery {
    pub budget_id: Uuid,
    /// Inclusive range start (`YYYY-MM-DD`).
    pub from: String,
    /// Inclusive range end (`YYYY-MM-DD`).
    pub to: String,
}
