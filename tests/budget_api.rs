use axum::{
    Router,
    body::{Body, to_bytes},
    http::{HeaderValue, Method, Request, StatusCode, header},
    response::Response,
};
use rust_api_starter::{
    app,
    config::{Environment, Settings},
    database,
};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use time::{Date, Duration, OffsetDateTime};
use tower::ServiceExt;

const TEST_DATABASE_NAME: &str = "rust_api_starter_test";

#[tokio::test]
async fn budget_categories_transactions_and_dashboard_contract() {
    // Load the repo `.env` for local runs; CI sets TEST_DATABASE_URL explicitly,
    // and dotenvy never overrides variables that are already set.
    dotenvy::dotenv().ok();
    let database_url = std::env::var("TEST_DATABASE_URL")
        .expect("TEST_DATABASE_URL is required for integration tests");

    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await
        .expect("connect to isolated test database");
    database::migrate(&pool, "./migrations")
        .await
        .expect("run test migrations");
    sqlx::query("TRUNCATE auth_tokens, sessions, users CASCADE")
        .execute(&pool)
        .await
        .expect("clear test data");

    let router = app::router(pool.clone(), test_settings(database_url));

    let unauthenticated = router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/dashboard",
            "api_session=missing",
            None,
        ))
        .await
        .expect("unauthenticated dashboard");
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);

    let (alice_cookie, alice_csrf, _alice_id) =
        register(&router, "Alice Budget", "alice@example.test").await;
    let (bob_cookie, bob_csrf, _bob_id) = register(&router, "Bob Budget", "bob@example.test").await;

    // Registration seeds the twelve editable default categories.
    let categories = get_json(&router, "/api/v1/categories", &alice_cookie, None).await;
    let categories = categories["data"].as_array().expect("category list");
    assert_eq!(categories.len(), 12);
    assert!(
        categories
            .iter()
            .all(|category| category["is_default"] == false && category["is_active"] == true)
    );
    let expected_defaults = [
        ("Food & Groceries", "#F59E0B", "shopping-basket"),
        ("Transportation", "#3B82F6", "bus"),
        ("Housing & Rent", "#8B5CF6", "house"),
        ("Utilities", "#06B6D4", "zap"),
        ("Healthcare", "#EF4444", "heart-pulse"),
        ("Shopping", "#EC4899", "shopping-bag"),
        ("Entertainment", "#A855F7", "ticket"),
        ("Education", "#6366F1", "graduation-cap"),
        ("Insurance", "#14B8A6", "shield-check"),
        ("Savings", "#10B981", "piggy-bank"),
        ("Debt & Loans", "#F97316", "landmark"),
        ("Others", "#64748B", "tag"),
    ];
    for (name, color, icon) in expected_defaults {
        let found = categories.iter().any(|category| {
            category["name"] == name && category["color"] == color && category["icon"] == icon
        });
        assert!(found, "missing default category {name}");
    }
    let food_category_id = category_id(categories, "Food & Groceries");

    // The curated icon catalog is served for the picker and backs validation.
    let icon_catalog = get_json(&router, "/api/v1/category-icons", &alice_cookie, None).await;
    let icons = icon_catalog["data"]["icons"]
        .as_array()
        .expect("icon catalog");
    assert_eq!(icons.len(), 151);
    for default_icon in [
        "shopping-basket",
        "bus",
        "house",
        "zap",
        "heart-pulse",
        "shopping-bag",
        "ticket",
        "graduation-cap",
        "shield-check",
        "piggy-bank",
        "landmark",
        "tag",
    ] {
        assert!(
            icons.iter().any(|icon| icon == default_icon),
            "catalog is missing default icon {default_icon}"
        );
    }

    // Category icons must come from the catalog; unknown names are rejected.
    let unknown_icon = post_json(
        &router,
        "/api/v1/categories",
        &alice_cookie,
        &alice_csrf,
        json!({"name": "Bad Icon", "color": "#10B981", "icon": "not-a-real-icon"}),
    )
    .await;
    assert_eq!(unknown_icon.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let unknown_icon = body_json(unknown_icon).await;
    assert!(unknown_icon["errors"]["icon"].is_array());

    // With no budgets yet the dashboard reports zeros and an empty picker.
    let empty_dashboard = get_json(&router, "/api/v1/dashboard", &alice_cookie, None).await;
    assert_eq!(empty_dashboard["data"]["budget"], Value::Null);
    assert_eq!(empty_dashboard["data"]["summary"]["total_expenses"], "0.00");
    assert_eq!(
        empty_dashboard["data"]["summary"]["average_expense"],
        "0.00"
    );
    assert_eq!(empty_dashboard["data"]["summary"]["utilization"], 0.0);
    assert_eq!(empty_dashboard["data"]["summary"]["status"], "normal");
    assert_eq!(empty_dashboard["data"]["available_budgets"], json!([]));
    assert_eq!(
        empty_dashboard["data"]["categories"]
            .as_array()
            .unwrap()
            .len(),
        12
    );

    // Budgets are named; any number can coexist and names are unique per user.
    let groceries = post_json(
        &router,
        "/api/v1/budgets",
        &alice_cookie,
        &alice_csrf,
        json!({
            "name": "Groceries",
            "spending_limit": "25000",
            "currency": "PHP"
        }),
    )
    .await;
    assert_eq!(groceries.status(), StatusCode::CREATED);
    let groceries = body_json(groceries).await;
    let groceries_budget_id = groceries["data"]["id"]
        .as_str()
        .expect("budget id")
        .to_owned();
    assert_eq!(groceries["data"]["name"], "Groceries");
    assert_eq!(groceries["data"]["spending_limit"], "25000.00");

    let duplicate_name = post_json(
        &router,
        "/api/v1/budgets",
        &alice_cookie,
        &alice_csrf,
        json!({
            "name": "Groceries",
            "spending_limit": "30000",
            "currency": "PHP"
        }),
    )
    .await;
    assert_eq!(duplicate_name.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let duplicate_name = body_json(duplicate_name).await;
    assert!(duplicate_name["errors"]["name"].is_array());

    let vacation = post_json(
        &router,
        "/api/v1/budgets",
        &alice_cookie,
        &alice_csrf,
        json!({
            "name": "Vacation",
            "spending_limit": "9000",
            "currency": "JPY"
        }),
    )
    .await;
    assert_eq!(vacation.status(), StatusCode::CREATED);
    let vacation = body_json(vacation).await;
    let vacation_budget_id = vacation["data"]["id"]
        .as_str()
        .expect("vacation budget id")
        .to_owned();

    // The dashboard defaults to the newest budget and lists every budget.
    let dashboard = get_json(&router, "/api/v1/dashboard", &alice_cookie, None).await;
    assert_eq!(dashboard["data"]["budget"]["name"], "Vacation");
    let budgets_list = dashboard["data"]["available_budgets"]
        .as_array()
        .expect("available budgets");
    assert_eq!(budgets_list.len(), 2);
    assert!(
        budgets_list
            .iter()
            .any(|budget| budget["name"] == "Groceries")
    );
    assert!(
        budgets_list
            .iter()
            .any(|budget| budget["name"] == "Vacation")
    );

    // Selecting a budget by id scopes the whole report to that budget.
    let scoped = get_json(
        &router,
        &format!("/api/v1/dashboard?budget_id={groceries_budget_id}"),
        &alice_cookie,
        None,
    )
    .await;
    assert_eq!(scoped["data"]["budget"]["name"], "Groceries");
    assert_eq!(scoped["data"]["summary"]["spending_limit"], "25000.00");

    let updated_budget = patch_json(
        &router,
        &format!("/api/v1/budgets/{groceries_budget_id}"),
        &alice_cookie,
        &alice_csrf,
        json!({
            "name": "Weekly Groceries",
            "spending_limit": "26000",
            "currency": "PHP"
        }),
    )
    .await;
    assert_eq!(updated_budget.status(), StatusCode::OK);
    let updated_budget = body_json(updated_budget).await;
    assert_eq!(updated_budget["data"]["name"], "Weekly Groceries");
    assert_eq!(updated_budget["data"]["spending_limit"], "26000.00");

    // Renaming onto another budget's name is rejected.
    let rename_conflict = patch_json(
        &router,
        &format!("/api/v1/budgets/{groceries_budget_id}"),
        &alice_cookie,
        &alice_csrf,
        json!({
            "name": "Vacation",
            "spending_limit": "26000",
            "currency": "PHP"
        }),
    )
    .await;
    assert_eq!(rename_conflict.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let rename_conflict = body_json(rename_conflict).await;
    assert!(rename_conflict["errors"]["name"].is_array());

    let cross_user_budget = patch_json(
        &router,
        &format!("/api/v1/budgets/{groceries_budget_id}"),
        &bob_cookie,
        &bob_csrf,
        json!({
            "name": "Hijacked",
            "spending_limit": "1",
            "currency": "PHP"
        }),
    )
    .await;
    assert_eq!(cross_user_budget.status(), StatusCode::FORBIDDEN);

    // Categories are user-owned, unique per user, and archive when in use.
    let pet_care = post_json(
        &router,
        "/api/v1/categories",
        &alice_cookie,
        &alice_csrf,
        json!({"name": "Pet Care", "color": "#10B981", "icon": "paw-print"}),
    )
    .await;
    assert_eq!(pet_care.status(), StatusCode::CREATED);
    let pet_care = body_json(pet_care).await;
    let pet_care_id = pet_care["data"]["id"]
        .as_str()
        .expect("pet care id")
        .to_owned();
    assert_eq!(pet_care["data"]["is_default"], false);
    assert_eq!(pet_care["data"]["is_active"], true);

    let duplicate_category = post_json(
        &router,
        "/api/v1/categories",
        &alice_cookie,
        &alice_csrf,
        json!({"name": "Pet Care", "color": "#10B981", "icon": "paw-print"}),
    )
    .await;
    assert_eq!(
        duplicate_category.status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let duplicate_category = body_json(duplicate_category).await;
    assert!(duplicate_category["errors"]["name"].is_array());

    let bob_category = post_json(
        &router,
        "/api/v1/categories",
        &bob_cookie,
        &bob_csrf,
        json!({"name": "Pet Care", "color": "#10B981", "icon": "paw-print"}),
    )
    .await;
    assert_eq!(bob_category.status(), StatusCode::CREATED);

    let updated_category = patch_json(
        &router,
        &format!("/api/v1/categories/{pet_care_id}"),
        &alice_cookie,
        &alice_csrf,
        json!({"name": "Pet Care", "color": "#123456", "icon": "dog"}),
    )
    .await;
    assert_eq!(updated_category.status(), StatusCode::OK);
    let updated_category = body_json(updated_category).await;
    assert_eq!(updated_category["data"]["color"], "#123456");
    assert_eq!(updated_category["data"]["icon"], "dog");

    let cross_user_category = patch_json(
        &router,
        &format!("/api/v1/categories/{pet_care_id}"),
        &bob_cookie,
        &bob_csrf,
        json!({"name": "Changed", "color": "#000000", "icon": "tag"}),
    )
    .await;
    assert_eq!(cross_user_category.status(), StatusCode::FORBIDDEN);

    // Budgets are no longer month-bound, so any transaction date is accepted.
    let missing_amount = post_json(
        &router,
        "/api/v1/transactions",
        &alice_cookie,
        &alice_csrf,
        json!({
            "budget_id": groceries_budget_id,
            "budget_category_id": pet_care_id,
            "description": "Missing amount",
            "transaction_date": "2026-12-05",
            "payment_method": "Cash"
        }),
    )
    .await;
    assert_eq!(missing_amount.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let missing_amount = body_json(missing_amount).await;
    assert!(missing_amount["errors"]["amount"].is_array());

    // Item quantities are whole units; fractional quantities are rejected.
    let fractional_quantity = post_json(
        &router,
        "/api/v1/transactions",
        &alice_cookie,
        &alice_csrf,
        json!({
            "budget_id": groceries_budget_id,
            "budget_category_id": food_category_id,
            "description": "Fractional eggs",
            "transaction_date": "2026-12-04",
            "payment_method": "Cash",
            "items": [
                {"name": "Eggs", "quantity": "1.5", "unit_price": "10.00"}
            ]
        }),
    )
    .await;
    assert_eq!(
        fractional_quantity.status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
    let fractional_quantity = body_json(fractional_quantity).await;
    assert!(fractional_quantity["errors"]["items.0.quantity"].is_array());

    let pet_food = post_json(
        &router,
        "/api/v1/transactions",
        &alice_cookie,
        &alice_csrf,
        json!({
            "budget_id": groceries_budget_id,
            "budget_category_id": pet_care_id,
            "merchant_name": "  Corner   Store ",
            "description": "Pet food",
            "amount": "2500",
            "transaction_date": "2026-12-05",
            "payment_method": "Cash",
            "notes": null
        }),
    )
    .await;
    assert_eq!(pet_food.status(), StatusCode::CREATED);
    let pet_food = body_json(pet_food).await;
    let pet_food_id = pet_food["data"]["id"].as_str().expect("pet food id");
    assert_eq!(pet_food["data"]["amount"], "2500.00");
    assert_eq!(pet_food["data"]["merchant_name"], "Corner Store");
    assert_eq!(pet_food["data"]["category"]["name"], "Pet Care");
    assert_eq!(pet_food["data"]["budget"]["name"], "Weekly Groceries");

    let cross_user_transaction = post_json(
        &router,
        "/api/v1/transactions",
        &bob_cookie,
        &bob_csrf,
        json!({
            "budget_id": groceries_budget_id,
            "budget_category_id": pet_care_id,
            "description": "Intrusion",
            "amount": "1.00",
            "transaction_date": "2026-12-05",
            "payment_method": "Cash"
        }),
    )
    .await;
    assert_eq!(cross_user_transaction.status(), StatusCode::FORBIDDEN);

    let groceries = post_json(
        &router,
        "/api/v1/transactions",
        &alice_cookie,
        &alice_csrf,
        json!({
            "budget_id": groceries_budget_id,
            "budget_category_id": food_category_id,
            "merchant_name": "  Acme   Market ",
            "description": "Groceries",
            "transaction_date": "2026-12-10",
            "payment_method": "Credit Card",
            "items": [
                {"name": "  Widget  Deluxe ", "quantity": "2", "unit_price": "199.99"},
                {"name": "Treat", "quantity": "1", "unit_price": "10.00"}
            ]
        }),
    )
    .await;
    assert_eq!(groceries.status(), StatusCode::CREATED);
    let groceries = body_json(groceries).await;
    assert_eq!(groceries["data"]["amount"], "409.98");
    assert_eq!(groceries["data"]["merchant_name"], "Acme Market");
    let items = groceries["data"]["items"].as_array().expect("line items");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["name"], "Widget Deluxe");
    assert_eq!(items[0]["quantity"], "2");
    assert_eq!(items[0]["unit_price"], "199.99");
    assert_eq!(items[0]["line_total"], "399.98");
    assert_eq!(items[1]["line_total"], "10.00");

    // A transaction two months later feeds the monthly spending trajectory;
    // the quiet month between them must appear zero-filled.
    let new_year = post_json(
        &router,
        "/api/v1/transactions",
        &alice_cookie,
        &alice_csrf,
        json!({
            "budget_id": groceries_budget_id,
            "budget_category_id": food_category_id,
            "description": "New year restock",
            "amount": "100.00",
            "transaction_date": "2027-02-15",
            "payment_method": "Cash"
        }),
    )
    .await;
    assert_eq!(new_year.status(), StatusCode::CREATED);

    // Merchants are reused case-insensitively while keeping their display name.
    let repeat_merchant = post_json(
        &router,
        "/api/v1/transactions",
        &alice_cookie,
        &alice_csrf,
        json!({
            "budget_id": groceries_budget_id,
            "budget_category_id": food_category_id,
            "merchant_name": "acme market",
            "description": "Groceries again",
            "transaction_date": "2026-12-12",
            "payment_method": "E-wallet",
            "items": [
                {"name": "widget deluxe", "quantity": "1", "unit_price": "12.00"}
            ]
        }),
    )
    .await;
    assert_eq!(repeat_merchant.status(), StatusCode::CREATED);
    let repeat_merchant = body_json(repeat_merchant).await;
    let repeat_merchant_id = repeat_merchant["data"]["id"]
        .as_str()
        .expect("repeat transaction id")
        .to_owned();
    assert_eq!(repeat_merchant["data"]["amount"], "12.00");
    assert_eq!(repeat_merchant["data"]["merchant_name"], "Acme Market");

    let options = get_json(
        &router,
        "/api/v1/transactions/form-options",
        &alice_cookie,
        None,
    )
    .await;
    let merchants = options["data"]["merchants"].as_array().expect("merchants");
    assert_eq!(merchants.len(), 2);
    assert_eq!(merchants[0]["name"], "Acme Market");
    assert_eq!(merchants[1]["name"], "Corner Store");
    assert_eq!(options["data"]["budgets"].as_array().unwrap().len(), 2);
    let option_categories = options["data"]["categories"].as_array().unwrap();
    assert_eq!(option_categories.len(), 13);

    let price_history = get_json(
        &router,
        "/api/v1/transactions/item-price-history?name=Widget%20Deluxe",
        &alice_cookie,
        None,
    )
    .await;
    let prices = price_history["data"]["prices"].as_array().expect("prices");
    assert_eq!(prices.len(), 1);
    assert_eq!(prices[0]["merchant_name"], "Acme Market");
    assert_eq!(prices[0]["unit_price"], "12.00");
    assert_eq!(prices[0]["transaction_date"], "2026-12-12");

    let excluded_price_history = get_json(
        &router,
        &format!(
            "/api/v1/transactions/item-price-history?name=Widget%20Deluxe&exclude_transaction_id={repeat_merchant_id}"
        ),
        &alice_cookie,
        None,
    )
    .await;
    let excluded_prices = excluded_price_history["data"]["prices"]
        .as_array()
        .expect("prices");
    assert_eq!(excluded_prices.len(), 1);
    assert_eq!(excluded_prices[0]["unit_price"], "199.99");

    let bob_price_history = get_json(
        &router,
        "/api/v1/transactions/item-price-history?name=Widget%20Deluxe",
        &bob_cookie,
        None,
    )
    .await;
    assert_eq!(bob_price_history["data"]["prices"], json!([]));

    // Replacing items recalculates the total from line totals.
    let updated_repeat = patch_json(
        &router,
        &format!("/api/v1/transactions/{repeat_merchant_id}"),
        &alice_cookie,
        &alice_csrf,
        json!({
            "budget_id": groceries_budget_id,
            "budget_category_id": food_category_id,
            "merchant_name": "acme market",
            "description": "Groceries again",
            "transaction_date": "2026-12-12",
            "payment_method": "E-wallet",
            "items": [
                {"name": "Widget Deluxe", "quantity": "2", "unit_price": "12.00"},
                {"name": "Extra", "quantity": "1", "unit_price": "1.50"}
            ]
        }),
    )
    .await;
    assert_eq!(updated_repeat.status(), StatusCode::OK);
    let updated_repeat = body_json(updated_repeat).await;
    assert_eq!(updated_repeat["data"]["amount"], "25.50");
    assert_eq!(updated_repeat["data"]["items"].as_array().unwrap().len(), 2);

    // A second budget exercises updates and deletes without disturbing the
    // first budget's totals.
    let travel = post_json(
        &router,
        "/api/v1/categories",
        &alice_cookie,
        &alice_csrf,
        json!({"name": "Travel", "color": "#0EA5E9", "icon": "plane"}),
    )
    .await;
    assert_eq!(travel.status(), StatusCode::CREATED);
    let travel = body_json(travel).await;
    let travel_id = travel["data"]["id"].as_str().expect("travel id");

    let vacation_transaction = post_json(
        &router,
        "/api/v1/transactions",
        &alice_cookie,
        &alice_csrf,
        json!({
            "budget_id": vacation_budget_id,
            "budget_category_id": travel_id,
            "description": "Train ticket",
            "amount": "100.00",
            "transaction_date": "2027-01-15",
            "payment_method": "Debit Card"
        }),
    )
    .await;
    assert_eq!(vacation_transaction.status(), StatusCode::CREATED);
    let vacation_transaction = body_json(vacation_transaction).await;
    let vacation_transaction_id = vacation_transaction["data"]["id"]
        .as_str()
        .expect("vacation transaction id")
        .to_owned();

    let fetched = get_json(
        &router,
        &format!("/api/v1/transactions/{vacation_transaction_id}"),
        &alice_cookie,
        None,
    )
    .await;
    assert_eq!(fetched["data"]["description"], "Train ticket");
    assert_eq!(fetched["data"]["items"].as_array().unwrap().len(), 0);

    let cross_user_fetch = router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            &format!("/api/v1/transactions/{vacation_transaction_id}"),
            &bob_cookie,
            None,
        ))
        .await
        .expect("cross user fetch");
    assert_eq!(cross_user_fetch.status(), StatusCode::FORBIDDEN);

    let simple_update = patch_json(
        &router,
        &format!("/api/v1/transactions/{vacation_transaction_id}"),
        &alice_cookie,
        &alice_csrf,
        json!({
            "budget_id": vacation_budget_id,
            "budget_category_id": travel_id,
            "description": "Train ticket",
            "amount": "150.00",
            "transaction_date": "2027-01-15",
            "payment_method": "Debit Card"
        }),
    )
    .await;
    assert_eq!(simple_update.status(), StatusCode::OK);
    let simple_update = body_json(simple_update).await;
    assert_eq!(simple_update["data"]["amount"], "150.00");

    // An omitted note keeps the stored value, while an explicit empty note
    // clears it. This mirrors Laravel's `safe()->only()` update semantics.
    let transaction_with_notes = patch_json(
        &router,
        &format!("/api/v1/transactions/{vacation_transaction_id}"),
        &alice_cookie,
        &alice_csrf,
        json!({
            "budget_id": vacation_budget_id,
            "budget_category_id": travel_id,
            "description": "Train ticket",
            "amount": "150.00",
            "transaction_date": "2027-01-15",
            "payment_method": "Debit Card",
            "notes": "Platform seat"
        }),
    )
    .await;
    assert_eq!(transaction_with_notes.status(), StatusCode::OK);
    let transaction_with_notes = body_json(transaction_with_notes).await;
    assert_eq!(transaction_with_notes["data"]["notes"], "Platform seat");

    let transaction_without_notes = patch_json(
        &router,
        &format!("/api/v1/transactions/{vacation_transaction_id}"),
        &alice_cookie,
        &alice_csrf,
        json!({
            "budget_id": vacation_budget_id,
            "budget_category_id": travel_id,
            "description": "Train ticket",
            "amount": "150.00",
            "transaction_date": "2027-01-15",
            "payment_method": "Debit Card"
        }),
    )
    .await;
    assert_eq!(transaction_without_notes.status(), StatusCode::OK);
    let transaction_without_notes = body_json(transaction_without_notes).await;
    assert_eq!(transaction_without_notes["data"]["notes"], "Platform seat");

    let transaction_with_empty_notes = patch_json(
        &router,
        &format!("/api/v1/transactions/{vacation_transaction_id}"),
        &alice_cookie,
        &alice_csrf,
        json!({
            "budget_id": vacation_budget_id,
            "budget_category_id": travel_id,
            "description": "Train ticket",
            "amount": "150.00",
            "transaction_date": "2027-01-15",
            "payment_method": "Debit Card",
            "notes": ""
        }),
    )
    .await;
    assert_eq!(transaction_with_empty_notes.status(), StatusCode::OK);
    let transaction_with_empty_notes = body_json(transaction_with_empty_notes).await;
    assert!(transaction_with_empty_notes["data"]["notes"].is_null());

    let cross_user_transaction_update = patch_json(
        &router,
        &format!("/api/v1/transactions/{vacation_transaction_id}"),
        &bob_cookie,
        &bob_csrf,
        json!({
            "budget_id": vacation_budget_id,
            "budget_category_id": travel_id,
            "description": "Hijacked",
            "amount": "1.00",
            "transaction_date": "2027-01-15",
            "payment_method": "Cash"
        }),
    )
    .await;
    assert_eq!(
        cross_user_transaction_update.status(),
        StatusCode::FORBIDDEN
    );

    let deleted_transaction = delete(
        &router,
        &format!("/api/v1/transactions/{vacation_transaction_id}"),
        &alice_cookie,
        &alice_csrf,
    )
    .await;
    assert_eq!(deleted_transaction.status(), StatusCode::OK);

    let deleted_vacation_budget = delete(
        &router,
        &format!("/api/v1/budgets/{vacation_budget_id}"),
        &alice_cookie,
        &alice_csrf,
    )
    .await;
    assert_eq!(deleted_vacation_budget.status(), StatusCode::OK);

    let deleted_travel = delete(
        &router,
        &format!("/api/v1/categories/{travel_id}"),
        &alice_cookie,
        &alice_csrf,
    )
    .await;
    assert_eq!(deleted_travel.status(), StatusCode::OK);
    let deleted_travel = body_json(deleted_travel).await;
    assert_eq!(deleted_travel["data"]["archived"], false);

    // A used category is archived instead of deleted.
    let archived_category = delete(
        &router,
        &format!("/api/v1/categories/{pet_care_id}"),
        &alice_cookie,
        &alice_csrf,
    )
    .await;
    assert_eq!(archived_category.status(), StatusCode::OK);
    let archived_category = body_json(archived_category).await;
    assert_eq!(archived_category["data"]["archived"], true);

    let categories_after_archive =
        get_json(&router, "/api/v1/categories", &alice_cookie, None).await;
    let archived = categories_after_archive["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|category| category["name"] == "Pet Care")
        .expect("archived category remains visible");
    assert_eq!(archived["is_active"], false);

    // The dashboard aggregates the selected budget, its categories, and recent
    // activity; the vacation budget's totals stay separate.
    let dashboard = get_json(
        &router,
        &format!("/api/v1/dashboard?budget_id={groceries_budget_id}"),
        &alice_cookie,
        None,
    )
    .await;
    assert_eq!(dashboard["data"]["budget"]["id"], groceries_budget_id);
    assert_eq!(dashboard["data"]["budget"]["name"], "Weekly Groceries");
    assert_eq!(dashboard["data"]["summary"]["spending_limit"], "26000.00");
    // Summary figures and utilization are scoped to the current calendar
    // month (the spending budget is a monthly concept), so the February
    // transaction does not count here.
    assert_eq!(dashboard["data"]["summary"]["total_expenses"], "2935.48");
    assert_eq!(dashboard["data"]["summary"]["average_expense"], "978.49");
    assert_eq!(dashboard["data"]["summary"]["remaining_budget"], "23064.52");
    assert_eq!(dashboard["data"]["summary"]["utilization"], 11.3);
    assert_eq!(dashboard["data"]["summary"]["status"], "normal");

    // The monthly series tracks the spending trajectory, oldest first, with
    // quiet months zero-filled between activity.
    let monthly = dashboard["data"]["monthly_spending"]
        .as_array()
        .expect("monthly spending");
    assert_eq!(monthly.len(), 3);
    assert_eq!(monthly[0]["period"], "2026-12");
    assert_eq!(monthly[0]["total"], "2935.48");
    assert_eq!(monthly[1]["period"], "2027-01");
    assert_eq!(monthly[1]["total"], "0.00");
    assert_eq!(monthly[2]["period"], "2027-02");
    assert_eq!(monthly[2]["total"], "100.00");

    let available_budgets = dashboard["data"]["available_budgets"]
        .as_array()
        .expect("available budgets");
    assert_eq!(available_budgets.len(), 1);
    assert_eq!(available_budgets[0]["name"], "Weekly Groceries");

    let breakdown = dashboard["data"]["category_breakdown"]
        .as_array()
        .expect("category breakdown");
    assert_eq!(breakdown.len(), 2);
    assert_eq!(breakdown[0]["name"], "Pet Care");
    assert_eq!(breakdown[0]["total"], "2500.00");
    assert_eq!(breakdown[1]["name"], "Food & Groceries");
    assert_eq!(breakdown[1]["total"], "535.48");

    let recent = dashboard["data"]["recent_transactions"]
        .as_array()
        .expect("recent transactions");
    assert_eq!(recent.len(), 4);
    assert_eq!(recent[0]["transaction_date"], "2027-02-15");
    assert_eq!(recent[0]["amount"], "100.00");
    assert_eq!(recent[0]["category"]["name"], "Food & Groceries");
    assert_eq!(recent[1]["transaction_date"], "2026-12-12");
    assert_eq!(recent[2]["transaction_date"], "2026-12-10");
    assert_eq!(recent[3]["transaction_date"], "2026-12-05");
    assert_eq!(recent[3]["category"]["name"], "Pet Care");

    let dashboard_categories = dashboard["data"]["categories"].as_array().unwrap();
    assert_eq!(dashboard_categories.len(), 12);
    assert!(
        dashboard_categories
            .iter()
            .all(|category| category["name"] != "Pet Care" && category["name"] != "Travel")
    );

    // Budgets with transactions cannot be deleted.
    let blocked_delete = delete(
        &router,
        &format!("/api/v1/budgets/{groceries_budget_id}"),
        &alice_cookie,
        &alice_csrf,
    )
    .await;
    assert_eq!(blocked_delete.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let blocked_delete = body_json(blocked_delete).await;
    assert!(blocked_delete["errors"]["budget"].is_array());

    // Every user stays isolated; Bob has no budgets at all.
    let bob_dashboard = get_json(&router, "/api/v1/dashboard", &bob_cookie, None).await;
    assert_eq!(bob_dashboard["data"]["budget"], Value::Null);
    assert_eq!(bob_dashboard["data"]["summary"]["total_expenses"], "0.00");
    assert_eq!(bob_dashboard["data"]["available_budgets"], json!([]));

    let bob_transactions = get_json(
        &router,
        "/api/v1/transactions?page=1&page_size=20",
        &bob_cookie,
        None,
    )
    .await;
    assert_eq!(bob_transactions["data"], json!([]));
    assert_eq!(bob_transactions["meta"]["total_items"], 0);

    let alice_transactions = get_json(
        &router,
        "/api/v1/transactions?page=1&page_size=2",
        &alice_cookie,
        None,
    )
    .await;
    assert_eq!(alice_transactions["data"].as_array().unwrap().len(), 2);
    assert_eq!(alice_transactions["meta"]["total_items"], 4);
    assert_eq!(alice_transactions["meta"]["total_pages"], 2);
    assert_eq!(alice_transactions["meta"]["from"], 1);
    assert_eq!(alice_transactions["meta"]["to"], 2);

    let cross_user_category_delete = delete(
        &router,
        &format!("/api/v1/categories/{pet_care_id}"),
        &bob_cookie,
        &bob_csrf,
    )
    .await;
    assert_eq!(cross_user_category_delete.status(), StatusCode::FORBIDDEN);

    let cross_user_transaction_delete = delete(
        &router,
        &format!("/api/v1/transactions/{pet_food_id}"),
        &bob_cookie,
        &bob_csrf,
    )
    .await;
    assert_eq!(
        cross_user_transaction_delete.status(),
        StatusCode::FORBIDDEN
    );

    pool.close().await;
}

fn category_id(categories: &[Value], name: &str) -> String {
    categories
        .iter()
        .find(|category| category["name"] == name)
        .and_then(|category| category["id"].as_str())
        .unwrap_or_else(|| panic!("category {name} exists"))
        .to_owned()
}

async fn register(router: &Router, name: &str, email: &str) -> (String, String, String) {
    let response = router
        .clone()
        .oneshot(json_request(
            Method::POST,
            "/api/v1/auth/register",
            json!({
                "name": name,
                "email": email,
                "password": "a-very-long-password"
            }),
        ))
        .await
        .expect("register request");
    assert_eq!(response.status(), StatusCode::CREATED);
    let cookie = cookie_from(&response);
    let body = body_json(response).await;
    let csrf = body["data"]["csrf_token"]
        .as_str()
        .expect("csrf token")
        .to_owned();
    let user_id = body["data"]["user"]["id"]
        .as_str()
        .expect("user id")
        .to_owned();
    (cookie, csrf, user_id)
}

async fn get_json(router: &Router, path: &str, cookie: &str, csrf: Option<&str>) -> Value {
    let response = router
        .clone()
        .oneshot(cookie_request(Method::GET, path, cookie, csrf))
        .await
        .expect("GET request");
    let status = response.status();
    let body = body_json(response).await;
    assert_eq!(status, StatusCode::OK, "GET {path} failed: {body}");
    body
}

async fn post_json(router: &Router, path: &str, cookie: &str, csrf: &str, body: Value) -> Response {
    router
        .clone()
        .oneshot(authenticated_json_request(
            Method::POST,
            path,
            cookie,
            csrf,
            body,
        ))
        .await
        .expect("POST request")
}

async fn patch_json(
    router: &Router,
    path: &str,
    cookie: &str,
    csrf: &str,
    body: Value,
) -> Response {
    router
        .clone()
        .oneshot(authenticated_json_request(
            Method::PATCH,
            path,
            cookie,
            csrf,
            body,
        ))
        .await
        .expect("PATCH request")
}

async fn delete(router: &Router, path: &str, cookie: &str, csrf: &str) -> Response {
    router
        .clone()
        .oneshot(authenticated_request(Method::DELETE, path, cookie, csrf))
        .await
        .expect("DELETE request")
}

fn test_settings(database_url: String) -> Settings {
    Settings {
        environment: Environment::Test,
        host: "127.0.0.1".to_owned(),
        port: 3000,
        log_level: "info".to_owned(),
        database_url,
        database_max_connections: 5,
        cors_origins: vec![HeaderValue::from_static("http://localhost:5173")],
        run_migrations: false,
        migrations_dir: "./migrations".to_owned(),
        auth_rate_limit_per_minute: 10_000,
        smtp: None,
    }
}

fn json_request(method: Method, path: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("build JSON request")
}

fn authenticated_json_request(
    method: Method,
    path: &str,
    cookie: &str,
    csrf_token: &str,
    body: Value,
) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, cookie)
        .header("x-csrf-token", csrf_token)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .expect("build authenticated JSON request")
}

fn authenticated_request(
    method: Method,
    path: &str,
    cookie: &str,
    csrf_token: &str,
) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, cookie)
        .header("x-csrf-token", csrf_token)
        .body(Body::empty())
        .expect("build authenticated request")
}

fn cookie_request(
    method: Method,
    path: &str,
    cookie: &str,
    csrf_token: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header(header::COOKIE, cookie);
    if let Some(token) = csrf_token {
        builder = builder.header("x-csrf-token", token);
    }
    builder.body(Body::empty()).expect("build cookie request")
}

fn cookie_from(response: &Response) -> String {
    response
        .headers()
        .get(header::SET_COOKIE)
        .expect("session cookie is set")
        .to_str()
        .expect("cookie header is valid")
        .split(';')
        .next()
        .expect("cookie name-value pair")
        .to_owned()
}

async fn body_json(response: Response) -> Value {
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("read response body");
    serde_json::from_slice(&body).expect("response JSON")
}

#[tokio::test]
async fn dashboard_range_filters_scope_the_charts() {
    // Load the repo `.env` for local runs; CI sets TEST_DATABASE_URL explicitly,
    // and dotenvy never overrides variables that are already set.
    dotenvy::dotenv().ok();
    let database_url = std::env::var("TEST_DATABASE_URL")
        .expect("TEST_DATABASE_URL is required for integration tests");
    let database_name = database_url
        .split('?')
        .next()
        .and_then(|url| url.rsplit('/').next());
    assert_eq!(
        database_name,
        Some(TEST_DATABASE_NAME),
        "integration tests refuse to use anything other than the dedicated test database"
    );
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&database_url)
        .await
        .expect("connect to isolated test database");
    database::migrate(&pool, "./migrations")
        .await
        .expect("run test migrations");
    sqlx::query("TRUNCATE auth_tokens, sessions, users CASCADE")
        .execute(&pool)
        .await
        .expect("clear test data");

    let router = app::router(pool.clone(), test_settings(database_url));
    let (cookie, csrf, _user_id) = register(&router, "Range User", "range@example.test").await;

    let budget = post_json(
        &router,
        "/api/v1/budgets",
        &cookie,
        &csrf,
        json!({
            "name": "Trend",
            "spending_limit": "10000",
            "currency": "PHP"
        }),
    )
    .await;
    assert_eq!(budget.status(), StatusCode::CREATED);
    let budget = body_json(budget).await;
    let budget_id = budget["data"]["id"].as_str().expect("budget id").to_owned();

    let categories = get_json(&router, "/api/v1/categories", &cookie, None).await;
    let category_id = category_id(categories["data"].as_array().unwrap(), "Food & Groceries");

    let today = OffsetDateTime::now_utc().date();
    let month_key =
        |date: Date| -> String { format!("{:04}-{:02}", date.year(), u8::from(date.month())) };
    let day_key = |date: Date| -> String {
        format!(
            "{:04}-{:02}-{:02}",
            date.year(),
            u8::from(date.month()),
            date.day()
        )
    };
    // Spending spread across the windows: today, two days ago, and forty days
    // ago (which may fall in a previous month or year).
    let recorded: Vec<(Date, f64)> = vec![
        (today, 30.0),
        (today - Duration::days(2), 25.5),
        (today - Duration::days(40), 2500.0),
    ];
    for (date, amount) in &recorded {
        let transaction = post_json(
            &router,
            "/api/v1/transactions",
            &cookie,
            &csrf,
            json!({
                "budget_id": budget_id,
                "budget_category_id": category_id,
                "description": "Range test",
                "amount": format!("{amount:.2}"),
                "transaction_date": day_key(*date),
                "payment_method": "Cash"
            }),
        )
        .await;
        assert_eq!(transaction.status(), StatusCode::CREATED);
    }

    let month_back = |today: Date, months_back: u32| -> Date {
        let month_index = i32::from(u8::from(today.month())) - 1;
        let total = today.year() * 12 + month_index - i32::try_from(months_back).unwrap_or(0);
        let year = total.div_euclid(12);
        let index = total.rem_euclid(12);
        let month = time::Month::try_from(u8::try_from(index).expect("index 0-11") + 1)
            .expect("month index 1-12");
        Date::from_calendar_date(year, month, 1).expect("the first of any month is valid")
    };

    // Expected series builder: one entry per bucket key with the sum of the
    // recorded amounts whose date maps to that key. Empty sums can produce
    // IEEE negative zero, which is normalized to positive zero to match the
    // API's decimal formatting.
    let expected_series = |keys: Vec<String>| -> Vec<(String, String)> {
        keys.iter()
            .map(|key| {
                let total: f64 = recorded
                    .iter()
                    .filter(|(date, _)| month_key(*date) == *key || day_key(*date) == *key)
                    .map(|(_, amount)| amount)
                    .sum();
                let total = if total == 0.0 { 0.0 } else { total };
                (key.clone(), format!("{total:.2}"))
            })
            .collect()
    };

    let assert_series = |body: &Value, expected: &[(String, String)]| {
        let series = body["data"]["monthly_spending"]
            .as_array()
            .expect("monthly spending series");
        assert_eq!(series.len(), expected.len());
        for (index, (period, total)) in expected.iter().enumerate() {
            assert_eq!(
                series[index]["period"], *period,
                "series index {index} period mismatch"
            );
            assert_eq!(
                series[index]["total"], *total,
                "series index {index} (period {period}) total mismatch"
            );
        }
    };

    // Year: every month of the current calendar year through today.
    let year_keys: Vec<String> = (1..=u8::from(today.month()))
        .map(|month| {
            month_key(
                Date::from_calendar_date(today.year(), time::Month::try_from(month).unwrap(), 1)
                    .unwrap(),
            )
        })
        .collect();
    let year_response = get_json(&router, "/api/v1/dashboard?range=year", &cookie, None).await;
    assert_series(&year_response, &expected_series(year_keys));

    // Six months: the current month plus the five before it.
    let six_month_keys: Vec<String> = (0..=5)
        .rev()
        .map(|months_back| month_key(month_back(today, months_back)))
        .collect();
    let six_month_response = get_json(&router, "/api/v1/dashboard?range=6m", &cookie, None).await;
    assert_series(&six_month_response, &expected_series(six_month_keys));

    // Week: Monday of the current week through today, one bucket per day.
    // The week window covers the full calendar week (Monday through Sunday),
    // with future days projected at zero.
    let week_start = today - Duration::days(i64::from(today.weekday().number_days_from_monday()));
    let week_end = week_start + Duration::days(6);
    let week_keys: Vec<String> = (0..=6)
        .map(|offset| day_key(week_start + Duration::days(offset)))
        .collect();
    let week_response = get_json(&router, "/api/v1/dashboard?range=week", &cookie, None).await;
    assert_series(&week_response, &expected_series(week_keys));

    // The category breakdown follows the same window.
    let expected_breakdown = |window_days: Option<(Date, Date)>| -> String {
        let total: f64 = recorded
            .iter()
            .filter(|(date, _)| match window_days {
                Some((from, to)) => *date >= from && *date <= to,
                None => true,
            })
            .map(|(_, amount)| amount)
            .sum();
        format!("{total:.2}")
    };
    let breakdown_total = |body: &Value| -> String {
        let total: f64 = body["data"]["category_breakdown"]
            .as_array()
            .expect("category breakdown")
            .iter()
            .map(|row| row["total"].as_str().expect("breakdown total").to_owned())
            .fold(0.0, |sum, total| sum + total.parse::<f64>().unwrap());
        format!("{total:.2}")
    };
    assert_eq!(
        breakdown_total(&year_response),
        expected_breakdown(Some((
            Date::from_calendar_date(today.year(), time::Month::January, 1).unwrap(),
            today
        )))
    );
    assert_eq!(
        breakdown_total(&six_month_response),
        expected_breakdown(Some((month_back(today, 5), today)))
    );
    assert_eq!(
        breakdown_total(&week_response),
        expected_breakdown(Some((week_start, week_end)))
    );

    // Unknown ranges are rejected rather than silently ignored.
    let invalid_range = router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/dashboard?range=decade",
            &cookie,
            None,
        ))
        .await
        .expect("invalid range request");
    assert_eq!(invalid_range.status(), StatusCode::UNPROCESSABLE_ENTITY);
}
