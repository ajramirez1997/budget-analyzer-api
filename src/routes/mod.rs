use crate::{
    handlers::admin_settings_handler,
    handlers::admin_user_handler,
    handlers::auth_handler,
    handlers::budget_handler,
    handlers::category_handler,
    handlers::health_handler,
    handlers::price_watch_handler,
    handlers::receipt_handler,
    handlers::recurring_handler,
    handlers::report_handler,
    handlers::transaction_handler,
    middleware::{authentication, rate_limit},
    state::AppState,
};
use axum::{
    Router, middleware,
    routing::{delete, get, post},
};
use tower_http::limit::RequestBodyLimitLayer;

/// Builds the application routes, grouping public, authenticated, and admin endpoints with their middleware.
pub fn router(state: AppState) -> Router<AppState> {
    let public_auth = Router::new()
        .route("/api/v1/auth/register", post(auth_handler::register))
        .route("/api/v1/auth/login", post(auth_handler::login))
        .route(
            "/api/v1/auth/password-reset/confirm",
            post(auth_handler::confirm_password_reset),
        )
        .route(
            "/api/v1/auth/email-verification/confirm",
            post(auth_handler::confirm_email_verification),
        )
        .route(
            "/api/v1/auth/password-reset/request",
            post(auth_handler::request_password_reset),
        )
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            rate_limit::limit_authentication,
        ))
        // Security contract: every non-receipt endpoint rejects oversized
        // bodies; the receipts group below raises its own limit.
        .layer(RequestBodyLimitLayer::new(64 * 1024));

    let authenticated = Router::new()
        .route(
            "/api/v1/auth/me",
            get(auth_handler::current_user)
                .patch(auth_handler::update_profile)
                .delete(auth_handler::delete_own_account),
        )
        .route("/api/v1/auth/logout", post(auth_handler::logout))
        .route(
            "/api/v1/auth/email-verification/request",
            post(auth_handler::request_email_verification),
        )
        .route(
            "/api/v1/auth/password/change",
            post(auth_handler::change_password),
        )
        .route("/api/v1/dashboard", get(budget_handler::dashboard))
        .route("/api/v1/budgets", post(budget_handler::create_budget))
        .route(
            "/api/v1/budgets/{budget_id}",
            axum::routing::patch(budget_handler::update_budget)
                .delete(budget_handler::delete_budget),
        )
        .route(
            "/api/v1/categories",
            get(category_handler::list_categories).post(category_handler::create_category),
        )
        .route("/api/v1/category-icons", get(category_handler::list_icons))
        .route(
            "/api/v1/categories/{category_id}",
            axum::routing::patch(category_handler::update_category)
                .delete(category_handler::delete_category),
        )
        .route(
            "/api/v1/transactions/form-options",
            get(transaction_handler::form_options),
        )
        .route(
            "/api/v1/transactions/item-price-history",
            get(transaction_handler::item_price_history),
        )
        .route(
            "/api/v1/transactions/export.csv",
            get(transaction_handler::export_csv),
        )
        .route(
            "/api/v1/reports/spending",
            get(report_handler::spending_report),
        )
        .route(
            "/api/v1/reports/merchants",
            get(report_handler::top_merchants),
        )
        .route(
            "/api/v1/reports/ai-insights",
            get(report_handler::get_ai_insights).post(report_handler::generate_ai_insights),
        )
        .route(
            "/api/v1/transactions",
            get(transaction_handler::list_transactions)
                .post(transaction_handler::create_transaction),
        )
        .route(
            "/api/v1/transactions/{transaction_id}",
            get(transaction_handler::get_transaction)
                .patch(transaction_handler::update_transaction)
                .delete(transaction_handler::delete_transaction),
        )
        .route(
            "/api/v1/price-watch/summary",
            get(price_watch_handler::list_summary),
        )
        .route(
            "/api/v1/price-watch/item",
            get(price_watch_handler::item_history),
        )
        .route(
            "/api/v1/price-watch/nearby",
            get(price_watch_handler::nearby_deals),
        )
        .route(
            "/api/v1/recurring",
            get(recurring_handler::list_rules).post(recurring_handler::create_rule),
        )
        .route(
            "/api/v1/recurring/upcoming",
            get(recurring_handler::upcoming),
        )
        .route(
            "/api/v1/recurring/{rule_id}",
            axum::routing::patch(recurring_handler::update_rule)
                .delete(recurring_handler::delete_rule),
        )
        .route(
            "/api/v1/recurring/{rule_id}/pause",
            post(recurring_handler::pause_rule),
        )
        .route(
            "/api/v1/recurring/{rule_id}/resume",
            post(recurring_handler::resume_rule),
        )
        .route(
            "/api/v1/recurring/{rule_id}/skip",
            post(recurring_handler::skip_occurrence),
        )
        .route(
            "/api/v1/recurring/{rule_id}/run-now",
            post(recurring_handler::run_now),
        )
        .route(
            "/api/v1/budgets/{budget_id}/archive",
            post(budget_handler::archive_budget),
        )
        .route(
            "/api/v1/budgets/{budget_id}/move-expenses",
            post(budget_handler::move_expenses),
        )
        .route(
            "/api/v1/budgets/{budget_id}/restore",
            post(budget_handler::restore_budget),
        )
        .route("/api/v1/budgets", get(budget_handler::list_budgets))
        // Non-receipt authenticated endpoints share the small body limit; the
        // receipts sub-router merged below keeps its raised limit.
        .layer(RequestBodyLimitLayer::new(64 * 1024));

    let authenticated = authenticated
        .merge(
            Router::new()
                .route(
                    "/api/v1/receipts",
                    get(receipt_handler::list_receipts).post(receipt_handler::upload_receipt),
                )
                .route(
                    "/api/v1/receipts/{id}",
                    get(receipt_handler::get_receipt).delete(receipt_handler::delete_receipt),
                )
                .route(
                    "/api/v1/receipts/{id}/confirm",
                    post(receipt_handler::confirm_receipt),
                )
                .route(
                    "/api/v1/receipts/{id}/discard",
                    post(receipt_handler::discard_receipt),
                )
                .route(
                    "/api/v1/receipts/{id}/process",
                    post(receipt_handler::process_receipt),
                )
                .route(
                    "/api/v1/receipts/{id}/preview",
                    get(receipt_handler::preview_receipt),
                )
                .route(
                    "/api/v1/receipts/form-options",
                    get(receipt_handler::receipt_form_options),
                )
                .layer(RequestBodyLimitLayer::new(10 * 1024 * 1024)),
        )
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            authentication::authenticate,
        ))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            rate_limit::limit_authentication,
        ));

    let admin = Router::new()
        .route("/api/v1/admin/ping", get(auth_handler::admin_ping))
        .route(
            "/api/v1/admin/settings",
            get(admin_settings_handler::get_settings)
                .patch(admin_settings_handler::update_settings),
        )
        .route(
            "/api/v1/admin/users",
            get(admin_user_handler::list_users).post(admin_user_handler::create_user),
        )
        .route(
            "/api/v1/admin/users/{user_id}",
            get(admin_user_handler::get_user)
                .patch(admin_user_handler::update_user)
                .delete(admin_user_handler::delete_user),
        )
        .route(
            "/api/v1/admin/users/{user_id}/status",
            axum::routing::patch(admin_user_handler::set_user_status),
        )
        .route(
            "/api/v1/admin/users/{user_id}/restore",
            post(admin_user_handler::restore_user),
        )
        .route(
            "/api/v1/admin/users/{user_id}/purge",
            delete(admin_user_handler::purge_user),
        )
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            authentication::authenticate,
        ));

    Router::new()
        .route("/health", get(health_handler::liveness))
        .route("/ready", get(health_handler::readiness))
        .route("/api/v1/health", get(health_handler::versioned_liveness))
        .route("/api-doc/openapi.json", get(crate::openapi::openapi))
        .merge(public_auth)
        .merge(authenticated)
        .merge(admin)
}
