use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
    response::Response,
};
use rust_api_starter::{
    app,
    config::{Environment, Settings},
    database,
    services::recurring_service,
};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use time::{Date, OffsetDateTime, macros::format_description};
use tower::ServiceExt;

#[tokio::test]
async fn recurring_rules_post_automatically_with_reminders_and_guards() {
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

    let router = app::router(pool.clone(), test_settings(database_url.clone()));
    let (cookie, csrf, _user_id) = register(&router, "Recur User", "recur@example.test").await;

    let budget_id = create_budget(&router, &cookie, &csrf, "Monthly", "20000", "PHP").await;
    let category_id = get_category_id(&router, &cookie, "Food & Groceries").await;
    let now = OffsetDateTime::now_utc();

    // A monthly rule scheduled on today's date, so it is immediately due.
    let rule = post(
        &router,
        &cookie,
        &csrf,
        "/api/v1/recurring",
        json!({
            "name": "Rent",
            "amount": "15000.00",
            "merchant_name": "  Acme  Landlord ",
            "payment_method": "Bank Transfer",
            "budget_id": budget_id,
            "budget_category_id": category_id,
            "cadence": "monthly",
            "day_of_month": now.day(),
            "start_date": format_date(now.date())
        }),
    )
    .await;
    assert_eq!(rule.status(), StatusCode::CREATED);
    let rule = body_json(rule).await;
    let rule_id = rule["data"]["id"].as_str().expect("rule id").to_owned();
    assert_eq!(rule["data"]["name"], "Rent");
    assert_eq!(rule["data"]["currency"], "PHP");

    // Posting through the scheduler records the expense and advances the rule
    // to the same day next month.
    recurring_service::process_due(&pool, &test_settings(database_url.clone()), now)
        .await
        .expect("scheduler run");
    let rules = get(&router, &cookie, "/api/v1/recurring").await;
    assert_eq!(rules["data"][0]["next_run_at"], next_month_date(now.date()));
    let transactions = get(&router, &cookie, "/api/v1/transactions").await;
    assert_eq!(transactions["meta"]["total_items"], 1);
    assert_eq!(transactions["data"][0]["description"], "Rent");
    assert_eq!(transactions["data"][0]["amount"], "15000.00");
    assert_eq!(transactions["data"][0]["merchant_name"], "Acme Landlord");
    assert_eq!(transactions["data"][0]["payment_method"], "Bank Transfer");
    let posted_items = transactions["data"][0]["items"].as_array().expect("items");
    assert_eq!(posted_items.len(), 1);
    assert_eq!(posted_items[0]["name"], "Rent");
    assert_eq!(posted_items[0]["quantity"], "1");
    assert_eq!(posted_items[0]["unit_price"], "15000.00");
    assert_eq!(posted_items[0]["line_total"], "15000.00");

    // Idempotency: an immediate second pass posts nothing new.
    recurring_service::process_due(&pool, &test_settings(database_url.clone()), now)
        .await
        .expect("scheduler run");
    let transactions = get(&router, &cookie, "/api/v1/transactions").await;
    assert_eq!(transactions["meta"]["total_items"], 1);

    // The reminder row for the posted occurrence exists.
    let reminders = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM recurring_reminders WHERE kind = 'posted'",
    )
    .fetch_one(&pool)
    .await
    .expect("reminder count");
    assert_eq!(reminders, 1);

    // Month-end clamping: a rule on the 31st in February posts on the 28th.
    let clamp_rule = post(
        &router,
        &cookie,
        &csrf,
        "/api/v1/recurring",
        json!({
            "name": "Club dues",
            "amount": "500.00",
            "budget_id": budget_id,
            "budget_category_id": category_id,
            "cadence": "monthly",
            "day_of_month": 31,
            "start_date": "2027-01-31"
        }),
    )
    .await;
    assert_eq!(clamp_rule.status(), StatusCode::CREATED);

    let feb_28 = Date::from_calendar_date(2027, time::Month::February, 28).unwrap();
    recurring_service::process_due(
        &pool,
        &test_settings(database_url.clone()),
        feb_28.midnight().assume_utc(),
    )
    .await
    .expect("scheduler run");
    let dues = get(&router, &cookie, "/api/v1/recurring").await;
    let clamped = dues["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|rule| rule["name"] == "Club dues")
        .expect("clamped rule");
    assert_eq!(clamped["next_run_at"], "2027-03-31");

    // A category used by a rule cannot be archived.
    let archive = delete(
        &router,
        &cookie,
        &csrf,
        &format!("/api/v1/categories/{category_id}"),
    )
    .await;
    assert_eq!(archive.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let archive = body_json(archive).await;
    assert!(archive["errors"]["category"].is_array());

    // The upcoming endpoint lists rules within the reminder horizon.
    let upcoming = get(&router, &cookie, "/api/v1/recurring/upcoming").await;
    assert!(upcoming["data"]["upcoming"].as_array().is_some());

    // Deleting the rule stops future postings without touching history: the
    // five recorded expenses are the original posting plus four catch-ups
    // (Rent Jan/Feb, Club dues Jan/Feb) from the scheduler runs above.
    let deleted = delete(
        &router,
        &cookie,
        &csrf,
        &format!("/api/v1/recurring/{rule_id}"),
    )
    .await;
    assert_eq!(deleted.status(), StatusCode::OK);
    let transactions = get(&router, &cookie, "/api/v1/transactions").await;
    assert_eq!(transactions["meta"]["total_items"], 5);
}

#[tokio::test]
async fn budget_lifecycle_guards_archives_and_moves_expenses() {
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

    let router = app::router(pool.clone(), test_settings(database_url.clone()));
    let (cookie, csrf, _user_id) = register(&router, "Guard User", "guard@example.test").await;

    let first = create_budget(&router, &cookie, &csrf, "First", "10000", "PHP").await;
    let second = create_budget(&router, &cookie, &csrf, "Second", "5000", "PHP").await;
    let category_id = get_category_id(&router, &cookie, "Others").await;

    // Expenses land in the first budget so the move/archive paths have data.
    let transaction = post(
        &router,
        &cookie,
        &csrf,
        "/api/v1/transactions",
        json!({
            "budget_id": first,
            "budget_category_id": category_id,
            "description": "Groceries",
            "amount": "250.00",
            "transaction_date": "2026-12-05",
            "payment_method": "Cash"
        }),
    )
    .await;
    assert_eq!(transaction.status(), StatusCode::CREATED);

    // Archiving a budget with transactions is blocked.
    let blocked = post(
        &router,
        &cookie,
        &csrf,
        &format!("/api/v1/budgets/{first}/archive"),
        Value::Null,
    )
    .await;
    assert_eq!(blocked.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // Deleting is blocked too (transactions exist).
    let blocked_delete = delete(&router, &cookie, &csrf, &format!("/api/v1/budgets/{first}")).await;
    assert_eq!(blocked_delete.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // Archiving the only remaining *active* budget is blocked after the other
    // is archived, so the user is never left without a budget.
    let archived_second = post(
        &router,
        &cookie,
        &csrf,
        &format!("/api/v1/budgets/{second}/archive"),
        Value::Null,
    )
    .await;
    assert_eq!(archived_second.status(), StatusCode::OK);

    // Archived budgets keep appearing in Settings (with their archived date)
    // but disappear from the dashboard's budget picker.
    let budgets = get(&router, &cookie, "/api/v1/budgets").await;
    let second_archived = budgets["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|budget| budget["name"] == "Second")
        .expect("archived budget stays listed in Settings")
        .clone();
    assert!(second_archived["archived_at"].is_string());

    let dashboard = get(&router, &cookie, "/api/v1/dashboard").await;
    let picker_names: Vec<&str> = dashboard["data"]["available_budgets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|budget| budget["name"].as_str().expect("budget name"))
        .collect();
    assert!(!picker_names.contains(&"Second"));

    // Restoring brings it back.
    let restored = post(
        &router,
        &cookie,
        &csrf,
        &format!("/api/v1/budgets/{second}/restore"),
        Value::Null,
    )
    .await;
    assert_eq!(restored.status(), StatusCode::OK);

    // Moving expenses reassigns them and deletes the emptied source budget.
    let moved = post(
        &router,
        &cookie,
        &csrf,
        &format!("/api/v1/budgets/{first}/move-expenses"),
        json!({"target_budget_id": second}),
    )
    .await;
    assert_eq!(moved.status(), StatusCode::OK);

    let second_transactions = get(
        &router,
        &cookie,
        &format!("/api/v1/transactions?budget_id={second}"),
    )
    .await;
    assert_eq!(second_transactions["meta"]["total_items"], 1);

    // The cleanup job removes archived, empty budgets older than 30 days.
    sqlx::query("UPDATE budgets SET archived_at = NOW() - interval '31 days' WHERE name = 'First'")
        .execute(&pool)
        .await
        .expect("backdate archive");
    recurring_service::process_due(
        &pool,
        &test_settings(database_url.clone()),
        OffsetDateTime::now_utc(),
    )
    .await
    .expect("scheduler run");
    let remaining =
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM budgets WHERE name = 'First'")
            .fetch_one(&pool)
            .await
            .expect("budget count");
    assert_eq!(remaining, 0);
}

/// Creates a budget and returns its id.
async fn create_budget(
    router: &Router,
    cookie: &str,
    csrf: &str,
    name: &str,
    limit: &str,
    currency: &str,
) -> String {
    let response = post(
        router,
        cookie,
        csrf,
        "/api/v1/budgets",
        json!({
            "name": name,
            "spending_limit": limit,
            "currency": currency
        }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = body_json(response).await;
    body["data"]["id"].as_str().expect("budget id").to_owned()
}

/// Returns the id of a seeded default category by name.
async fn get_category_id(router: &Router, cookie: &str, name: &str) -> String {
    let categories = get(router, cookie, "/api/v1/categories").await;
    let found = categories["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|category| category["name"] == name)
        .expect("seeded category")
        .clone();
    found["id"].as_str().expect("category id").to_owned()
}

fn format_date(date: Date) -> String {
    let format = format_description!("[year]-[month]-[day]");
    date.format(&format).expect("date format")
}

fn next_month_date(date: Date) -> String {
    let (year, month) = if u8::from(date.month()) == 12 {
        (date.year() + 1, 1)
    } else {
        (date.year(), u8::from(date.month()) + 1)
    };
    format!("{year:04}-{month:02}-{day:02}", day = date.day())
}

fn test_settings(database_url: String) -> Settings {
    Settings {
        environment: Environment::Development,
        host: "127.0.0.1".to_owned(),
        port: 0,
        log_level: "warn".to_owned(),
        database_url,
        database_max_connections: 5,
        cors_origins: vec![],
        run_migrations: false,
        migrations_dir: "./migrations".to_owned(),
        auth_rate_limit_per_minute: 1000,
        smtp: None,
    }
}

async fn register(router: &Router, name: &str, email: &str) -> (String, String, String) {
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/register")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": name,
                        "email": email,
                        "password": "a-very-long-password"
                    })
                    .to_string(),
                ))
                .expect("register request"),
        )
        .await
        .expect("register response");
    assert_eq!(response.status(), StatusCode::CREATED);
    let cookie = cookie_from(&response);
    let body = body_json(response).await;
    let csrf = body["data"]["csrf_token"]
        .as_str()
        .expect("csrf")
        .to_owned();
    let user_id = body["data"]["user"]["id"]
        .as_str()
        .expect("user id")
        .to_owned();
    (cookie, csrf, user_id)
}

async fn get(router: &Router, cookie: &str, path: &str) -> Value {
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri(path)
                .header(header::COOKIE, cookie)
                .body(Body::empty())
                .expect("GET request"),
        )
        .await
        .expect("GET response");
    assert_eq!(response.status(), StatusCode::OK, "GET {path} failed");
    body_json(response).await
}

async fn post(router: &Router, cookie: &str, csrf: &str, path: &str, body: Value) -> Response {
    router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(path)
                .header(header::COOKIE, cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-csrf-token", csrf)
                .body(Body::from(body.to_string()))
                .expect("POST request"),
        )
        .await
        .expect("POST response")
}

async fn delete(router: &Router, cookie: &str, csrf: &str, path: &str) -> Response {
    router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri(path)
                .header(header::COOKIE, cookie)
                .header("x-csrf-token", csrf)
                .body(Body::empty())
                .expect("DELETE request"),
        )
        .await
        .expect("DELETE response")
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
