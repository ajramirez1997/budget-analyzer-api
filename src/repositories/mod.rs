pub mod budget_repository;

/// Wraps a query string assembled from compile-time constants (the `*_COLUMNS`
/// consts in each repository) — sqlx 0.9 requires dynamic strings to be
/// explicitly marked as audited, and only constant column lists are ever
/// interpolated here.
pub(crate) fn const_sql(query: String) -> sqlx::AssertSqlSafe<String> {
    sqlx::AssertSqlSafe(query)
}
pub mod category_repository;
pub mod price_watch_repository;
pub mod receipt_repository;
pub mod recurring_repository;
pub mod report_repository;
pub mod token_repository;
pub mod transaction_repository;
pub mod user_repository;
