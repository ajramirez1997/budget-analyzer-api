use axum::Json;
use utoipa::{
    OpenApi,
    openapi::{
        Components,
        security::{ApiKey, ApiKeyValue, SecurityRequirement, SecurityScheme},
    },
};

use crate::{
    dto::auth::{
        AdminUserCreateData, AdminUserCreateRequest, AdminUserListResponse, AdminUserStatusRequest,
        AdminUserUpdateData, AdminUserUpdateRequest, AdminUsersPagination, ApiResponse,
        ChangePasswordRequest, EmailVerificationConfirmRequest, LoginRequest,
        PasswordResetConfirmRequest, PasswordResetRequest, ProfileUpdateData, ProfileUpdateRequest,
        RegisterRequest, UserResponse,
    },
    dto::budget::{
        BudgetCreateRequest, BudgetResponse, BudgetSummary, BudgetUpdateRequest,
        CategoryBreakdownResponse, CategoryCreateRequest, CategoryDeleteData, CategoryIconsData,
        CategoryResponse, CategorySummary, CategoryUpdateRequest, DashboardData, DashboardSummary,
        ItemPriceHistoryData, ItemPriceResponse, MerchantResponse, MonthlySpendingResponse,
        MoveExpensesRequest, RecurringCreateRequest, RecurringResponse, RecurringUpdateRequest,
        TransactionCreateRequest, TransactionFormOptionsData, TransactionItemInput,
        TransactionItemResponse, TransactionResponse, TransactionUpdateRequest,
        UpcomingRecurringData,
    },
    dto::common::{EmptyData as CommonEmptyData, PaginationMeta},
    errors::ErrorResponse,
    handlers::health_handler,
    handlers::recurring_handler,
    handlers::{
        admin_user_handler,
        auth_handler::{self, CurrentSessionData, EmptyData, LoginData, VerificationRequestData},
        budget_handler, category_handler, transaction_handler,
    },
};

#[derive(OpenApi)]
#[openapi(
    paths(
        auth_handler::register,
        auth_handler::login,
        auth_handler::current_user,
        auth_handler::update_profile,
        auth_handler::logout,
        auth_handler::change_password,
        auth_handler::request_password_reset,
        auth_handler::confirm_password_reset,
        auth_handler::request_email_verification,
        auth_handler::confirm_email_verification,
        auth_handler::admin_ping,
        admin_user_handler::list_users,
        admin_user_handler::get_user,
        admin_user_handler::create_user,
        admin_user_handler::update_user,
        admin_user_handler::set_user_status,
        admin_user_handler::delete_user,
        budget_handler::dashboard,
        budget_handler::create_budget,
        budget_handler::update_budget,
        budget_handler::delete_budget,
        category_handler::list_categories,
        category_handler::list_icons,
        category_handler::create_category,
        category_handler::update_category,
        category_handler::delete_category,
        recurring_handler::list_rules,
        recurring_handler::upcoming,
        recurring_handler::create_rule,
        recurring_handler::update_rule,
        recurring_handler::delete_rule,
        recurring_handler::pause_rule,
        recurring_handler::resume_rule,
        recurring_handler::skip_occurrence,
        recurring_handler::run_now,
        budget_handler::list_budgets,
        budget_handler::archive_budget,
        budget_handler::move_expenses,
        budget_handler::restore_budget,
        transaction_handler::list_transactions,
        transaction_handler::form_options,
        transaction_handler::item_price_history,
        transaction_handler::create_transaction,
        transaction_handler::get_transaction,
        transaction_handler::update_transaction,
        transaction_handler::delete_transaction,
        health_handler::liveness,
        health_handler::versioned_liveness,
        health_handler::readiness,
        crate::openapi::openapi,
    ),
    components(schemas(
        RegisterRequest,
        LoginRequest,
        ChangePasswordRequest,
        ProfileUpdateRequest,
        PasswordResetRequest,
        AdminUserCreateRequest,
        AdminUserUpdateRequest,
        AdminUserStatusRequest,
        PasswordResetConfirmRequest,
        EmailVerificationConfirmRequest,
        UserResponse,
        ProfileUpdateData,
        AdminUserCreateData,
        AdminUserUpdateData,
        AdminUserListResponse,
        AdminUsersPagination,
        LoginData,
        CurrentSessionData,
        VerificationRequestData,
        EmptyData
        , ApiResponse<LoginData>,
        ApiResponse<CurrentSessionData>,
        ApiResponse<UserResponse>,
        ApiResponse<ProfileUpdateData>,
        ApiResponse<AdminUserCreateData>,
        ApiResponse<AdminUserUpdateData>,
        ApiResponse<Vec<UserResponse>>,
        ApiResponse<VerificationRequestData>,
        ApiResponse<EmptyData>,
        BudgetCreateRequest,
        BudgetUpdateRequest,
        CategoryCreateRequest,
        CategoryUpdateRequest,
        TransactionItemInput,
        TransactionCreateRequest,
        TransactionUpdateRequest,
        BudgetResponse,
        BudgetSummary,
        CategoryResponse,
        CategorySummary,
        MerchantResponse,
        TransactionItemResponse,
        TransactionResponse,
        TransactionFormOptionsData,
        ItemPriceResponse,
        ItemPriceHistoryData,
        CategoryDeleteData,
        DashboardSummary,
        CategoryBreakdownResponse,
        DashboardData,
        MonthlySpendingResponse,
        UpcomingRecurringData,
        RecurringResponse,
        RecurringCreateRequest,
        RecurringUpdateRequest,
        MoveExpensesRequest,
        PaginationMeta,
        CommonEmptyData,
        ApiResponse<DashboardData>,
        ApiResponse<BudgetResponse>,
        ApiResponse<Vec<CategoryResponse>>,
        ApiResponse<CategoryResponse>,
        ApiResponse<CategoryDeleteData>,
        ApiResponse<CategoryIconsData>,
        MonthlySpendingResponse,
        ApiResponse<Vec<TransactionResponse>>,
        ApiResponse<TransactionFormOptionsData>,
        ApiResponse<ItemPriceHistoryData>,
        ApiResponse<TransactionResponse>,
        ApiResponse<PaginationMeta>,
        health_handler::HealthResponse
        , ErrorResponse
    )),
    info(
        title = "Budget Analyzer API",
        version = env!("CARGO_PKG_VERSION"),
        description = "Session-based REST API for budgets, categories, and expenses"
    ),
    tags((name = "Authentication", description = "Session-based authentication endpoints"))
)]
pub struct ApiDoc;

#[utoipa::path(
    get,
    path = "/api-doc/openapi.json",
    responses((status = 200, description = "OpenAPI API contract"))
)]
/// Serves the generated OpenAPI document at `/api-doc/openapi.json`.
///
/// Registers the session cookie as a security scheme on every operation so
/// clients can authenticate in generated SDKs, and exposes the contract the
/// frontend types are checked against.
pub async fn openapi() -> Json<utoipa::openapi::OpenApi> {
    let mut document = ApiDoc::openapi();
    let components = document.components.get_or_insert_with(Components::new);
    components.add_security_scheme(
        "sessionCookie",
        SecurityScheme::ApiKey(ApiKey::Cookie(ApiKeyValue::with_description(
            "api_session",
            "HttpOnly session cookie; production uses __Host-api_session. Mutating authenticated requests also require X-CSRF-Token.",
        ))),
    );

    for (path, method) in [
        ("/api/v1/auth/me", "get"),
        ("/api/v1/auth/me", "patch"),
        ("/api/v1/auth/logout", "post"),
        ("/api/v1/auth/password/change", "post"),
        ("/api/v1/auth/email-verification/request", "post"),
        ("/api/v1/admin/ping", "get"),
        ("/api/v1/admin/users", "get"),
        ("/api/v1/admin/users", "post"),
        ("/api/v1/admin/users/{user_id}", "get"),
        ("/api/v1/admin/users/{user_id}", "patch"),
        ("/api/v1/admin/users/{user_id}", "delete"),
        ("/api/v1/admin/users/{user_id}/status", "patch"),
        ("/api/v1/dashboard", "get"),
        ("/api/v1/budgets", "post"),
        ("/api/v1/budgets/{budget_id}", "patch"),
        ("/api/v1/budgets/{budget_id}", "delete"),
        ("/api/v1/categories", "get"),
        ("/api/v1/categories", "post"),
        ("/api/v1/categories/{category_id}", "patch"),
        ("/api/v1/categories/{category_id}", "delete"),
        ("/api/v1/transactions", "get"),
        ("/api/v1/transactions", "post"),
        ("/api/v1/transactions/form-options", "get"),
        ("/api/v1/transactions/item-price-history", "get"),
        ("/api/v1/transactions/{transaction_id}", "get"),
        ("/api/v1/transactions/{transaction_id}", "patch"),
        ("/api/v1/transactions/{transaction_id}", "delete"),
    ] {
        if let Some(item) = document.paths.paths.get_mut(path) {
            let operation = match method {
                "get" => item.get.as_mut(),
                "post" => item.post.as_mut(),
                "patch" => item.patch.as_mut(),
                "delete" => item.delete.as_mut(),
                _ => None,
            };
            if let Some(operation) = operation {
                operation.security = Some(vec![SecurityRequirement::new(
                    "sessionCookie",
                    Vec::<String>::new(),
                )]);
            }
        }
    }

    Json(document)
}
