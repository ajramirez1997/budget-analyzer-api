use axum::{
    body::{Body, to_bytes},
    http::{HeaderValue, Method, Request, StatusCode, header},
};
use rust_api_starter::{
    app,
    config::{Environment, Settings},
    database,
    services::token_service::{self, TokenPurpose},
};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

const TEST_DATABASE_NAME: &str = "rust_api_starter_test";

#[tokio::test]
async fn authentication_security_and_documentation_contract() {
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
    let user_columns = sqlx::query_scalar::<_, String>(
        "SELECT column_name FROM information_schema.columns \
         WHERE table_schema = 'public' AND table_name = 'users' \
         ORDER BY ordinal_position LIMIT 3",
    )
    .fetch_all(&pool)
    .await
    .expect("read user column order");
    assert_eq!(user_columns, ["id", "name", "email"]);
    sqlx::query("TRUNCATE auth_tokens, sessions, users CASCADE")
        .execute(&pool)
        .await
        .expect("clear test data");

    let settings = test_settings(database_url.clone());
    let router = app::router(pool.clone(), settings);

    let unauthenticated = router
        .clone()
        .oneshot(request(Method::GET, "/api/v1/auth/me", None))
        .await
        .expect("unauthenticated request");
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);
    assert!(unauthenticated.headers().contains_key("x-request-id"));
    assert_eq!(unauthenticated.headers()[header::CACHE_CONTROL], "no-store");

    let mass_assignment = router
        .clone()
        .oneshot(json_request(
            Method::POST,
            "/api/v1/auth/register",
            json!({
                "name": "Starter User",
                "email": "starter@example.test",
                "password": "a-very-long-password",
                "role": "admin"
            }),
        ))
        .await
        .expect("mass assignment request");
    assert_eq!(mass_assignment.status(), StatusCode::UNPROCESSABLE_ENTITY);

    let registered = router
        .clone()
        .oneshot(json_request(
            Method::POST,
            "/api/v1/auth/register",
            json!({
                "name": "Starter User",
                "email": "starter@example.test",
                "password": "a-very-long-password"
            }),
        ))
        .await
        .expect("register user");
    assert_eq!(registered.status(), StatusCode::CREATED);
    let session_cookie = cookie_from(&registered);
    let register_json = body_json(registered).await;
    let csrf_token = register_json["data"]["csrf_token"]
        .as_str()
        .expect("CSRF token in success payload")
        .to_owned();
    assert_eq!(register_json["data"]["user"]["role"], "member");
    assert_eq!(register_json["data"]["user"]["name"], "Starter User");
    assert!(
        register_json["data"]["user"]["created_at"]
            .as_str()
            .is_some()
    );
    assert_eq!(register_json["data"]["verification_email_sent"], false);
    let starter_user_id = register_json["data"]["user"]["id"]
        .as_str()
        .expect("registered user id")
        .to_owned();

    let current = router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/auth/me",
            &session_cookie,
            None,
        ))
        .await
        .expect("authenticated user request");
    assert_eq!(current.status(), StatusCode::OK);
    let current_json = body_json(current).await;
    assert_eq!(current_json["data"]["user"]["name"], "Starter User");
    assert!(
        !current_json["data"]["user"]["email_verified"]
            .as_bool()
            .unwrap()
    );
    assert_eq!(current_json["data"]["csrf_token"], csrf_token);

    let updated_profile = router
        .clone()
        .oneshot(authenticated_json_request(
            Method::PATCH,
            "/api/v1/auth/me",
            &session_cookie,
            &csrf_token,
            json!({
                "name": "Updated Starter",
                "email": "starter@example.test"
            }),
        ))
        .await
        .expect("update own profile");
    assert_eq!(updated_profile.status(), StatusCode::OK);
    let updated_profile_json = body_json(updated_profile).await;
    assert_eq!(
        updated_profile_json["data"]["user"]["name"],
        "Updated Starter"
    );
    assert_eq!(
        updated_profile_json["data"]["verification_email_sent"],
        false
    );

    sqlx::query("UPDATE users SET email_verified_at = NOW() WHERE id = $1")
        .bind(uuid::Uuid::parse_str(&starter_user_id).expect("user UUID"))
        .execute(&pool)
        .await
        .expect("mark account verified for email-change test");
    let old_email_reset_token =
        token_service::issue(&pool, "starter@example.test", TokenPurpose::PasswordReset)
            .await
            .expect("issue reset token before email change")
            .expect("user exists");
    let changed_email = router
        .clone()
        .oneshot(authenticated_json_request(
            Method::PATCH,
            "/api/v1/auth/me",
            &session_cookie,
            &csrf_token,
            json!({
                "name": "Updated Starter",
                "email": "renamed@example.test"
            }),
        ))
        .await
        .expect("change profile email");
    assert_eq!(changed_email.status(), StatusCode::OK);
    let changed_email_json = body_json(changed_email).await;
    assert_eq!(
        changed_email_json["data"]["user"]["email"],
        "renamed@example.test"
    );
    assert_eq!(changed_email_json["data"]["user"]["email_verified"], false);
    let reset_router = app::router(pool.clone(), test_settings(database_url.clone()));
    let stale_reset_token = reset_router
        .oneshot(json_request(
            Method::POST,
            "/api/v1/auth/password-reset/confirm",
            json!({
                "token": old_email_reset_token,
                "new_password": "another-long-password"
            }),
        ))
        .await
        .expect("attempt reset with old-email token");
    assert_eq!(stale_reset_token.status(), StatusCode::UNAUTHORIZED);

    let restored_email = router
        .clone()
        .oneshot(authenticated_json_request(
            Method::PATCH,
            "/api/v1/auth/me",
            &session_cookie,
            &csrf_token,
            json!({
                "name": "Updated Starter",
                "email": "starter@example.test"
            }),
        ))
        .await
        .expect("restore profile email");
    assert_eq!(restored_email.status(), StatusCode::OK);

    let admin = router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/admin/ping",
            &session_cookie,
            None,
        ))
        .await
        .expect("member admin request");
    assert_eq!(admin.status(), StatusCode::FORBIDDEN);

    let member_user_list = router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/admin/users",
            &session_cookie,
            None,
        ))
        .await
        .expect("member user list request");
    assert_eq!(member_user_list.status(), StatusCode::FORBIDDEN);

    let reset_request_without_smtp = router
        .clone()
        .oneshot(json_request(
            Method::POST,
            "/api/v1/auth/password-reset/request",
            json!({"email": "starter@example.test"}),
        ))
        .await
        .expect("password reset without configured SMTP");
    assert_eq!(
        reset_request_without_smtp.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );

    let verification_request_without_smtp = router
        .clone()
        .oneshot(cookie_request(
            Method::POST,
            "/api/v1/auth/email-verification/request",
            &session_cookie,
            Some(&csrf_token),
        ))
        .await
        .expect("email verification request without configured SMTP");
    assert_eq!(
        verification_request_without_smtp.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );

    sqlx::query("UPDATE users SET role = 'admin' WHERE email = 'starter@example.test'")
        .execute(&pool)
        .await
        .expect("promote fixture to admin");
    let admin_users = router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/admin/users",
            &session_cookie,
            None,
        ))
        .await
        .expect("admin list users");
    assert_eq!(admin_users.status(), StatusCode::OK);
    let admin_users_json = body_json(admin_users).await;
    assert_eq!(admin_users_json["data"].as_array().unwrap().len(), 1);
    assert_eq!(admin_users_json["meta"]["page"], 1);
    assert_eq!(admin_users_json["meta"]["page_size"], 25);
    assert_eq!(admin_users_json["meta"]["total_items"], 1);
    assert_eq!(admin_users_json["meta"]["total_pages"], 1);
    assert_eq!(admin_users_json["data"][0]["is_active"], true);

    for index in 0..26 {
        sqlx::query("INSERT INTO users (id, name, email, password_hash) VALUES ($1, $2, $3, $4)")
            .bind(uuid::Uuid::new_v4())
            .bind(format!("Pagination User {index}"))
            .bind(format!("pagination-{index}@example.test"))
            .bind("unused test password hash")
            .execute(&pool)
            .await
            .expect("insert pagination fixture user");
    }

    let first_page = router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/admin/users?page=1&page_size=10",
            &session_cookie,
            None,
        ))
        .await
        .expect("retrieve first user page");
    assert_eq!(first_page.status(), StatusCode::OK);
    let first_page_json = body_json(first_page).await;
    assert_eq!(first_page_json["data"].as_array().unwrap().len(), 10);
    assert_eq!(first_page_json["meta"]["page"], 1);
    assert_eq!(first_page_json["meta"]["page_size"], 10);
    assert_eq!(first_page_json["meta"]["total_items"], 27);
    assert_eq!(first_page_json["meta"]["total_pages"], 3);

    let second_page = router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/admin/users?page=2&page_size=10",
            &session_cookie,
            None,
        ))
        .await
        .expect("retrieve second user page");
    assert_eq!(second_page.status(), StatusCode::OK);
    let second_page_json = body_json(second_page).await;
    assert_eq!(second_page_json["data"].as_array().unwrap().len(), 10);
    assert_ne!(
        first_page_json["data"][0]["id"],
        second_page_json["data"][0]["id"]
    );

    let last_page = router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/admin/users?page=3&page_size=10",
            &session_cookie,
            None,
        ))
        .await
        .expect("retrieve final user page");
    assert_eq!(last_page.status(), StatusCode::OK);
    assert_eq!(
        body_json(last_page).await["data"].as_array().unwrap().len(),
        7
    );

    let invalid_page_size = router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/admin/users?page=1&page_size=101",
            &session_cookie,
            None,
        ))
        .await
        .expect("reject excessive page size");
    assert_eq!(invalid_page_size.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        body_json(invalid_page_size)
            .await
            .get("errors")
            .unwrap()
            .get("page_size")
            .is_some()
    );

    let status_router = app::router(pool.clone(), test_settings(database_url.clone()));
    let status_user_registered = status_router
        .clone()
        .oneshot(json_request(
            Method::POST,
            "/api/v1/auth/register",
            json!({
                "name": "Status User",
                "email": "status@example.test",
                "password": "a-very-long-password"
            }),
        ))
        .await
        .expect("register account for status tests");
    assert_eq!(status_user_registered.status(), StatusCode::CREATED);
    let status_user_cookie = cookie_from(&status_user_registered);
    let status_user_json = body_json(status_user_registered).await;
    let status_user_id = status_user_json["data"]["user"]["id"]
        .as_str()
        .expect("status user id")
        .to_owned();
    assert_eq!(status_user_json["data"]["user"]["is_active"], true);

    let deactivated_user = status_router
        .clone()
        .oneshot(authenticated_json_request(
            Method::PATCH,
            &format!("/api/v1/admin/users/{status_user_id}/status"),
            &session_cookie,
            &csrf_token,
            json!({"is_active": false}),
        ))
        .await
        .expect("deactivate user");
    assert_eq!(deactivated_user.status(), StatusCode::OK);
    assert_eq!(
        body_json(deactivated_user).await["data"]["is_active"],
        false
    );

    let revoked_status_session = status_router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/auth/me",
            &status_user_cookie,
            None,
        ))
        .await
        .expect("request with deactivated user session");
    assert_eq!(revoked_status_session.status(), StatusCode::UNAUTHORIZED);

    let inactive_login = status_router
        .clone()
        .oneshot(json_request(
            Method::POST,
            "/api/v1/auth/login",
            json!({
                "email": "status@example.test",
                "password": "a-very-long-password"
            }),
        ))
        .await
        .expect("login to inactive account");
    assert_eq!(inactive_login.status(), StatusCode::UNAUTHORIZED);

    let activated_user = status_router
        .clone()
        .oneshot(authenticated_json_request(
            Method::PATCH,
            &format!("/api/v1/admin/users/{status_user_id}/status"),
            &session_cookie,
            &csrf_token,
            json!({"is_active": true}),
        ))
        .await
        .expect("activate user");
    assert_eq!(activated_user.status(), StatusCode::OK);
    assert_eq!(body_json(activated_user).await["data"]["is_active"], true);

    let active_login = status_router
        .clone()
        .oneshot(json_request(
            Method::POST,
            "/api/v1/auth/login",
            json!({
                "email": "status@example.test",
                "password": "a-very-long-password"
            }),
        ))
        .await
        .expect("login after user activation");
    assert_eq!(active_login.status(), StatusCode::OK);

    let self_deactivation = status_router
        .clone()
        .oneshot(authenticated_json_request(
            Method::PATCH,
            &format!("/api/v1/admin/users/{starter_user_id}/status"),
            &session_cookie,
            &csrf_token,
            json!({"is_active": false}),
        ))
        .await
        .expect("attempt to deactivate own account");
    assert_eq!(self_deactivation.status(), StatusCode::FORBIDDEN);

    let created_user = router
        .clone()
        .oneshot(authenticated_json_request(
            Method::POST,
            "/api/v1/admin/users",
            &session_cookie,
            &csrf_token,
            json!({
                "name": "Second User",
                "email": "second@example.test",
                "role": "member"
            }),
        ))
        .await
        .expect("admin create user");
    assert_eq!(created_user.status(), StatusCode::CREATED);
    let created_user_json = body_json(created_user).await;
    assert_eq!(created_user_json["data"]["user"]["role"], "member");
    assert_eq!(created_user_json["data"]["user"]["is_active"], true);
    assert_eq!(created_user_json["data"]["setup_email_sent"], false);
    assert!(
        created_user_json["data"]["user"]
            .get("password_hash")
            .is_none()
    );
    let created_user_id = created_user_json["data"]["user"]["id"]
        .as_str()
        .expect("created user id")
        .to_owned();

    let retrieved_user = router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            &format!("/api/v1/admin/users/{created_user_id}"),
            &session_cookie,
            None,
        ))
        .await
        .expect("admin retrieve user details");
    assert_eq!(retrieved_user.status(), StatusCode::OK);
    assert_eq!(
        body_json(retrieved_user).await["data"]["email"],
        "second@example.test"
    );

    let updated_admin_user = router
        .clone()
        .oneshot(authenticated_json_request(
            Method::PATCH,
            &format!("/api/v1/admin/users/{created_user_id}"),
            &session_cookie,
            &csrf_token,
            json!({
                "name": "Second User Updated",
                "email": "second@example.test",
                "role": "admin"
            }),
        ))
        .await
        .expect("admin update user");
    assert_eq!(updated_admin_user.status(), StatusCode::OK);
    assert_eq!(
        body_json(updated_admin_user).await["data"]["user"]["role"],
        "admin"
    );

    let deleted_user = router
        .clone()
        .oneshot(cookie_request(
            Method::DELETE,
            &format!("/api/v1/admin/users/{created_user_id}"),
            &session_cookie,
            Some(&csrf_token),
        ))
        .await
        .expect("admin delete user");
    assert_eq!(deleted_user.status(), StatusCode::OK);

    let demote_last_admin = router
        .clone()
        .oneshot(authenticated_json_request(
            Method::PATCH,
            &format!("/api/v1/admin/users/{starter_user_id}"),
            &session_cookie,
            &csrf_token,
            json!({
                "name": "Updated Starter",
                "email": "starter@example.test",
                "role": "member"
            }),
        ))
        .await
        .expect("attempt to demote missing user");
    assert_eq!(demote_last_admin.status(), StatusCode::FORBIDDEN);

    let delete_self = router
        .clone()
        .oneshot(cookie_request(
            Method::DELETE,
            &format!("/api/v1/admin/users/{starter_user_id}"),
            &session_cookie,
            Some(&csrf_token),
        ))
        .await
        .expect("attempt to delete missing user");
    assert_eq!(delete_self.status(), StatusCode::FORBIDDEN);

    let logout_without_csrf = router
        .clone()
        .oneshot(cookie_request(
            Method::POST,
            "/api/v1/auth/logout",
            &session_cookie,
            None,
        ))
        .await
        .expect("logout without CSRF token");
    assert_eq!(logout_without_csrf.status(), StatusCode::FORBIDDEN);

    let logout = router
        .clone()
        .oneshot(cookie_request(
            Method::POST,
            "/api/v1/auth/logout",
            &session_cookie,
            Some(&csrf_token),
        ))
        .await
        .expect("logout with CSRF token");
    assert_eq!(logout.status(), StatusCode::OK);
    let stale_session = router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/auth/me",
            &session_cookie,
            None,
        ))
        .await
        .expect("request with revoked session");
    assert_eq!(stale_session.status(), StatusCode::UNAUTHORIZED);

    let failed_login = router
        .clone()
        .oneshot(json_request(
            Method::POST,
            "/api/v1/auth/login",
            json!({
                "email": "starter@example.test",
                "password": "incorrect-password"
            }),
        ))
        .await
        .expect("failed login");
    assert_eq!(failed_login.status(), StatusCode::UNAUTHORIZED);
    let failed_login_body = body_json(failed_login).await;
    assert_eq!(failed_login_body["message"], "Authentication required");

    let login = router
        .clone()
        .oneshot(json_request(
            Method::POST,
            "/api/v1/auth/login",
            json!({
                "email": "starter@example.test",
                "password": "a-very-long-password"
            }),
        ))
        .await
        .expect("login");
    assert_eq!(login.status(), StatusCode::OK);
    let login_cookie = cookie_from(&login);

    let reset_token =
        token_service::issue(&pool, "starter@example.test", TokenPurpose::PasswordReset)
            .await
            .expect("issue password reset token")
            .expect("user exists");
    let reset = router
        .clone()
        .oneshot(json_request(
            Method::POST,
            "/api/v1/auth/password-reset/confirm",
            json!({
                "token": reset_token,
                "new_password": "another-long-password"
            }),
        ))
        .await
        .expect("confirm password reset");
    assert_eq!(reset.status(), StatusCode::OK);
    let reset_token_reuse = router
        .clone()
        .oneshot(json_request(
            Method::POST,
            "/api/v1/auth/password-reset/confirm",
            json!({
                "token": reset_token,
                "new_password": "a-third-long-password"
            }),
        ))
        .await
        .expect("reuse reset token");
    assert_eq!(reset_token_reuse.status(), StatusCode::UNAUTHORIZED);
    let reset_revoked_session = router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/auth/me",
            &login_cookie,
            None,
        ))
        .await
        .expect("session revoked by password reset");
    assert_eq!(reset_revoked_session.status(), StatusCode::UNAUTHORIZED);

    let verification_token = token_service::issue(
        &pool,
        "starter@example.test",
        TokenPurpose::EmailVerification,
    )
    .await
    .expect("issue verification token")
    .expect("user exists");
    let verification = router
        .clone()
        .oneshot(json_request(
            Method::POST,
            "/api/v1/auth/email-verification/confirm",
            json!({ "token": verification_token }),
        ))
        .await
        .expect("verify email");
    assert_eq!(verification.status(), StatusCode::OK);
    let verified_at: Option<time::OffsetDateTime> =
        sqlx::query_scalar("SELECT email_verified_at FROM users WHERE email = $1")
            .bind("starter@example.test")
            .fetch_one(&pool)
            .await
            .expect("read email verification status");
    assert!(verified_at.is_some());

    let fresh_login = router
        .clone()
        .oneshot(json_request(
            Method::POST,
            "/api/v1/auth/login",
            json!({
                "email": "starter@example.test",
                "password": "another-long-password"
            }),
        ))
        .await
        .expect("login after password reset");
    assert_eq!(fresh_login.status(), StatusCode::OK);
    let fresh_cookie = cookie_from(&fresh_login);
    let fresh_session_id = fresh_cookie
        .split('=')
        .nth(1)
        .and_then(|value| uuid::Uuid::parse_str(value).ok())
        .expect("UUID session cookie");
    sqlx::query("UPDATE sessions SET expires_at = NOW() - INTERVAL '1 second' WHERE id = $1")
        .bind(fresh_session_id)
        .execute(&pool)
        .await
        .expect("expire session");
    let expired_session = router
        .clone()
        .oneshot(cookie_request(
            Method::GET,
            "/api/v1/auth/me",
            &fresh_cookie,
            None,
        ))
        .await
        .expect("expired session request");
    assert_eq!(expired_session.status(), StatusCode::UNAUTHORIZED);

    let security_router = app::router(pool.clone(), test_settings(database_url.clone()));
    let oversized_body = security_router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("x".repeat(70 * 1024)))
                .expect("build oversized request"),
        )
        .await
        .expect("oversized request");
    assert_eq!(oversized_body.status(), StatusCode::PAYLOAD_TOO_LARGE);

    let disallowed_origin = security_router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/login")
                .header(header::ORIGIN, "https://attacker.example")
                .body(Body::from("{}"))
                .expect("build disallowed-origin request"),
        )
        .await
        .expect("disallowed origin request");
    assert_eq!(disallowed_origin.status(), StatusCode::FORBIDDEN);

    let cors_preflight = security_router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::OPTIONS)
                .uri("/api/v1/auth/login")
                .header(header::ORIGIN, "http://localhost:5173")
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                .body(Body::empty())
                .expect("build CORS preflight"),
        )
        .await
        .expect("CORS preflight");
    assert!(cors_preflight.status().is_success());
    assert_eq!(
        cors_preflight.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "http://localhost:5173"
    );
    assert_eq!(
        cors_preflight.headers()[header::ACCESS_CONTROL_ALLOW_CREDENTIALS],
        "true"
    );

    let mut production_settings = test_settings(database_url.clone());
    production_settings.environment = Environment::Production;
    production_settings.cors_origins = vec![HeaderValue::from_static("https://localhost:5173")];
    let production_router = app::router(pool.clone(), production_settings);
    let production_login = production_router
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/login")
                .header(header::ORIGIN, "https://localhost:5173")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "starter@example.test",
                        "password": "another-long-password"
                    })
                    .to_string(),
                ))
                .expect("build production login"),
        )
        .await
        .expect("production-mode login");
    assert_eq!(production_login.status(), StatusCode::OK);
    let production_cookie = production_login.headers()[header::SET_COOKIE]
        .to_str()
        .expect("production cookie header");
    assert!(production_cookie.starts_with("__Host-api_session="));
    assert!(production_cookie.contains("HttpOnly"));
    assert!(production_cookie.contains("Secure"));
    assert!(production_cookie.contains("SameSite=Lax"));
    let production_health = production_router
        .oneshot(request(Method::GET, "/health", None))
        .await
        .expect("production health");
    assert_eq!(
        production_health.headers()["strict-transport-security"],
        "max-age=31536000; includeSubDomains"
    );

    let openapi = router
        .clone()
        .oneshot(request(Method::GET, "/api-doc/openapi.json", None))
        .await
        .expect("OpenAPI request");
    assert_eq!(openapi.status(), StatusCode::OK);
    let openapi_json = body_json(openapi).await;
    assert!(openapi_json["paths"]["/api/v1/auth/login"].is_object());
    assert!(openapi_json["paths"]["/api/v1/auth/me"]["patch"].is_object());
    assert!(openapi_json["paths"]["/api/v1/auth/password-reset/request"]["post"].is_object());
    assert!(openapi_json["paths"]["/api/v1/admin/users"]["get"].is_object());
    assert!(openapi_json["paths"]["/api/v1/admin/users/{user_id}"]["get"].is_object());
    assert!(openapi_json["paths"]["/api/v1/admin/users/{user_id}"]["delete"].is_object());
    assert!(openapi_json["paths"]["/api/v1/admin/users/{user_id}/status"]["patch"].is_object());
    assert!(openapi_json["paths"]["/api-doc/openapi.json"].is_object());
    assert!(openapi_json["components"]["securitySchemes"]["sessionCookie"].is_object());
    assert!(
        openapi_json["components"]["schemas"]["ErrorResponse"]["properties"]["errors"].is_object()
    );
    assert!(
        openapi_json["paths"]["/api/v1/auth/me"]["get"]["security"][0]["sessionCookie"].is_array()
    );

    let limited_router = app::router(pool.clone(), test_settings(database_url));
    for _ in 0..20 {
        let response = limited_router
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/v1/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{}"))
                    .expect("build invalid login request"),
            )
            .await
            .expect("rate limit request");
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }
    let limited = limited_router
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .expect("build rate limited request"),
        )
        .await
        .expect("rate limited request");
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);

    pool.close().await;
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
        auth_rate_limit_per_minute: 20,
        smtp: None,
    }
}

fn request(method: Method, path: &str, body: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(path);
    if body.is_some() {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
    }
    builder
        .body(Body::from(body.unwrap_or_default().to_owned()))
        .expect("build request")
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

fn cookie_from(response: &axum::response::Response) -> String {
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

async fn body_json(response: axum::response::Response) -> Value {
    let body = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .expect("read response body");
    serde_json::from_slice(&body).expect("response JSON")
}
