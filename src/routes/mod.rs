use crate::{
    handlers::admin_user_handler,
    handlers::auth_handler,
    handlers::budget_handler,
    handlers::category_handler,
    handlers::health_handler,
    handlers::transaction_handler,
    middleware::{authentication, rate_limit},
    state::AppState,
};
use axum::{Router, middleware, routing::get, routing::post};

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
        ));

    let authenticated = Router::new()
        .route(
            "/api/v1/auth/me",
            get(auth_handler::current_user).patch(auth_handler::update_profile),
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
