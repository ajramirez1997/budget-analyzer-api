# Rust REST API Starter

A reusable, frontend-independent REST API foundation built with stable Rust, Axum, Tokio, and PostgreSQL. It includes cookie-based authentication, database migrations, validation, authorization primitives, security middleware, OpenAPI, tests, Docker development services, and CI checks. It intentionally contains no application-specific domain model.

## Architecture

```text
src/
├── main.rs                 # Configuration, startup, migrations, shutdown
├── lib.rs
├── app.rs                  # Middleware and router assembly
├── bin/migrate.rs          # One-shot deployment migration command
├── config/                 # Environment parsing and validation
├── database/               # SQLx pool and runtime migration runner
├── routes/                 # HTTP route registration
├── handlers/               # HTTP input/output and cookie handling
├── services/               # Authentication, tokens, authorization
├── repositories/           # Parameterized PostgreSQL operations
├── models/                 # Persistence and authenticated-user structures
├── dto/                    # Strict request/response contracts
├── middleware/             # Sessions, CSRF, rate limits, origin checks
├── errors/                 # Sanitized API error responses
└── openapi.rs              # Generated OpenAPI document
migrations/
tests/
```

Handlers parse validated DTOs and call services; services own use cases; repositories own SQL. Database records are never deserialized from client requests or serialized directly as API responses. Future domain repositories should include owner identifiers in the query itself (for example `WHERE id = $1 AND owner_id = $2`) and return not-found for cross-user access.

## Important dependencies

| Dependency | Use |
|---|---|
| `axum`, `tokio` | Async HTTP routing, extraction, and runtime |
| `serde`, `serde_json` | JSON request/response serialization |
| `sqlx` | Async PostgreSQL pool, parameterized SQL, UUID/time mappings, runtime migrations |
| `uuid`, `time` | Random entity/session IDs and UTC timestamps |
| `argon2`, `rand` | Argon2id password hashing with OS-generated salts |
| `validator` | DTO-level email and length validation |
| `tower`, `tower-http` | CORS, body limits, request IDs, timeout, tracing, and response headers |
| `governor` | In-process keyed IP rate limiting for authentication and token-confirmation flows |
| `lettre` | Authenticated SMTP delivery for password-reset and email-verification links |
| `tracing`, `tracing-subscriber` | Structured JSON application and HTTP logs |
| `thiserror`, `anyhow` | Typed API failures and contextual startup errors |
| `utoipa` | OpenAPI 3 document and DTO schemas |
| `dotenvy` | Optional local `.env` loading; deployment should inject environment variables |

## Requirements and quick start

Install Rust 1.88 or newer stable, Docker with Compose, and Git. For local PostgreSQL:

```powershell
Copy-Item .env.example .env
docker compose up --build
```

Compose starts PostgreSQL and the API; the development API applies SQLx migrations from the configured directory on startup. Verify:

```powershell
Invoke-RestMethod http://localhost:3000/health
Invoke-RestMethod http://localhost:3000/ready
Invoke-RestMethod http://localhost:3000/api-doc/openapi.json
```

The local database password in `compose.yaml` is development-only. Do not reuse it outside local development. Do not commit `.env`; configure deployment secrets through the platform's secret manager.

Compose publishes PostgreSQL on `127.0.0.1:5433` to avoid conflicting with a locally installed PostgreSQL service, and the API on `127.0.0.1:3000`.

### Run the API without Compose

Start PostgreSQL separately, set its connection string in `.env`, then run:

```powershell
cargo run
```

The default bind is `127.0.0.1:3000`. To run migrations separately:

```powershell
cargo run --bin migrate
```

With the Compose database already running, the same migration binary can be run as a one-off container:

```powershell
docker compose run --rm --no-deps --entrypoint /usr/local/bin/migrate api
```

### Tests

Tests require a separate database named exactly `rust_api_starter_test`. The integration test refuses any other database name and only reads `TEST_DATABASE_URL` (never `DATABASE_URL`).

```powershell
docker compose up -d db
$dbContainer = docker compose ps -q db
$testDatabaseExists = docker exec $dbContainer psql -U starter -d postgres -tAc "SELECT 1 FROM pg_database WHERE datname = 'rust_api_starter_test'"
if ($testDatabaseExists.Trim() -ne "1") { docker exec $dbContainer createdb -U starter rust_api_starter_test }
$env:TEST_DATABASE_URL = "postgres://starter:local-dev-only@localhost:5433/rust_api_starter_test"
cargo fmt --all -- --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets
cargo audit --ignore RUSTSEC-2026-0459 --ignore RUSTSEC-2023-0071
```

CI creates an isolated PostgreSQL test service and runs these checks plus `cargo audit` and Gitleaks. CI ignores two RustSec findings from optional SQLx MySQL/SQLite backends which are not enabled in the dependency feature graph; PostgreSQL is the only SQLx backend built. Do not point `TEST_DATABASE_URL` at development or production data.

## Configuration

| Variable | Required | Default / notes |
|---|---:|---|
| `APP_ENV` | No | `development`; supported: `development`, `test`, `production` |
| `APP_HOST` | No | `127.0.0.1`; set `0.0.0.0` only inside a container/network boundary |
| `APP_PORT` | No | `3000` |
| `LOG_LEVEL` | No | `info`; supports tracing filters |
| `DATABASE_URL` | Yes | PostgreSQL URL; keep credentials in a secret store |
| `DATABASE_MAX_CONNECTIONS` | No | `10`; choose a value compatible with database capacity |
| `CORS_ORIGINS` | Production | Comma-separated explicit origins, no wildcards or paths |
| `RUN_MIGRATIONS` | No | Enabled outside production; production defaults to `false` |
| `MIGRATIONS_DIR` | No | `./migrations`; directory used by the runtime migration runner |
| `AUTH_RATE_LIMIT_PER_MINUTE` | No | `20` per client IP for authentication, token confirmation, and authenticated auth routes |
| `SMTP_HOST` | Email flows | SMTP hostname; leave all SMTP variables unset to disable outbound email |
| `SMTP_PORT` | Email flows | SMTP port: `587` for STARTTLS (recommended) or `465` for implicit TLS |
| `SMTP_USERNAME` | Email flows | SMTP authentication username |
| `SMTP_PASSWORD` | Email flows | SMTP authentication password; configure as a deployment secret |
| `SMTP_FROM_EMAIL` | Email flows | Verified sender mailbox |
| `TEST_DATABASE_URL` | Tests only | Dedicated database ending in `rust_api_starter_test` |

Production startup fails if CORS origins are absent or invalid; production origins must use HTTPS. Configure a TLS-terminating reverse proxy and set explicit frontend origins. Database TLS settings should follow the deployment provider's PostgreSQL requirements.

SMTP uses STARTTLS on port `587` (or implicit TLS on port `465`). Configure all five `SMTP_*` variables together in `.env` or the deployment secret manager; the first configured CORS origin is used as the frontend base URL in email links. Without SMTP, registration and profile editing still work, but verification links cannot be sent; password-reset requests return `503 Service temporarily unavailable`.

## HTTP API

- `GET /health` and `GET /api/v1/health`: liveness without dependency details.
- `GET /ready`: readiness with a PostgreSQL connectivity check; failure detail is not returned.
- `POST /api/v1/auth/register`: create member account and issue a session.
- `POST /api/v1/auth/login`: generic credential failure and session rotation.
- `GET /api/v1/auth/me`: current user and the session's CSRF token, including email verification status.
- `PATCH /api/v1/auth/me`: update the authenticated user's name/email; changing email clears verification and sends a new link when SMTP is configured.
- `POST /api/v1/auth/logout`: revoke current session; requires CSRF header.
- `POST /api/v1/auth/password/change`: verify current password, rotate session and revoke the user's other sessions.
- `POST /api/v1/auth/password-reset/request`: request a time-limited password-reset link; response does not reveal whether the email is registered.
- `POST /api/v1/auth/password-reset/confirm`: consume one-time reset token and revoke all sessions.
- `POST /api/v1/auth/email-verification/request`: resend a verification link to the authenticated user's current email.
- `POST /api/v1/auth/email-verification/confirm`: consume one-time email verification token.
- `GET /api/v1/admin/users?page=1&page_size=25`: list one page of users; requires `users:read`. `page` is 1-based, `page_size` defaults to 25 and is limited to 100. The response includes pagination metadata.
- `GET /api/v1/admin/users/{user_id}`: retrieve one user's details; requires `users:read`.
- `POST /api/v1/admin/users`: create an account and send a password-setup link; requires `users:write`.
- `PATCH /api/v1/admin/users/{user_id}`: update name, email, or role; requires `users:write`.
- `PATCH /api/v1/admin/users/{user_id}/status`: activate or deactivate an account with `{ "is_active": boolean }`; requires `users:write`. Deactivation revokes sessions and tokens; administrators cannot deactivate themselves or the last active administrator.
- `DELETE /api/v1/admin/users/{user_id}`: delete a user and their sessions/tokens; requires `users:write`.
- `GET /api/v1/admin/ping`: example role/permission-protected route.
- `GET /api-doc/openapi.json`: generated OpenAPI specification.

### Budget Analyzer endpoints (Phase 1)

All of these require an active session; state-changing methods also require the matching `X-CSRF-Token`. Every query is scoped by `user_id` in SQL, so a resource owned by another account is never returned. Ids are UUIDs and money is exchanged as a decimal string such as `"2500.00"`.

| Method | Path | Purpose |
|---|---|---|
| `GET` | `/api/v1/dashboard?budget_id=<uuid>&range=year\|6m\|week` | The selected budget, current-month summary, spending trend, category breakdown, eight most recent transactions, active categories, and every available budget. `budget_id` defaults to the newest budget; `range` scopes the trend and breakdown (omitted = full zero-filled trajectory, 12-month cap). |
| `GET` | `/api/v1/budgets` | List the caller's budgets, including archived ones (Settings view). |
| `POST` | `/api/v1/budgets` | Create a named budget. Any number of budgets is allowed; names are unique per user. |
| `PATCH` | `/api/v1/budgets/{budget_id}` | Update the name, spending limit, and currency. |
| `DELETE` | `/api/v1/budgets/{budget_id}` | Delete an empty budget; blocked as the user's last budget. |
| `POST` | `/api/v1/budgets/{budget_id}/archive` | Soft-delete: hidden for 30 days, then removed when empty. |
| `POST` | `/api/v1/budgets/{budget_id}/restore` | Restore an archived budget. |
| `POST` | `/api/v1/budgets/{budget_id}/move-expenses` | Move every expense to the target budget and delete the emptied source. |
| `GET` | `/api/v1/categories` | List the caller's categories. |
| `POST` | `/api/v1/categories` | Create a category. |
| `PATCH` | `/api/v1/categories/{category_id}` | Update a category's name, color, or icon. |
| `DELETE` | `/api/v1/categories/{category_id}` | Archive the category when transactions still reference it; blocked while a recurring rule uses it. |
| `GET` | `/api/v1/category-icons` | The curated icon catalog behind category validation and the picker. |
| `GET` | `/api/v1/transactions?page=1&page_size=20` | One page of transactions with pagination metadata. |
| `POST` | `/api/v1/transactions` | Record a transaction, optionally with item rows. |
| `GET` | `/api/v1/transactions/{transaction_id}` | Retrieve one transaction with its category, budget, and items. |
| `PATCH` | `/api/v1/transactions/{transaction_id}` | Update a transaction. |
| `DELETE` | `/api/v1/transactions/{transaction_id}` | Delete a transaction. |
| `GET` | `/api/v1/transactions/form-options` | Selectable budgets, active categories, and saved merchants. |
| `GET` | `/api/v1/transactions/item-price-history?name=Eggs` | Latest saved unit price per merchant for an item, optionally excluding the transaction being edited. |
| `GET` | `/api/v1/recurring` | List the caller's recurring expense rules. |
| `GET` | `/api/v1/recurring/upcoming` | Rules due within the 5-day reminder horizon plus overdue ones. |
| `POST` | `/api/v1/recurring` | Create a recurring rule (optional merchant and payment method; `weekly`/`monthly`/`yearly` with the matching day parameters). |
| `PATCH` | `/api/v1/recurring/{rule_id}` | Update a rule; changes apply from the next occurrence onward. |
| `DELETE` | `/api/v1/recurring/{rule_id}` | Delete a rule without touching already-posted transactions. |
| `POST` | `/api/v1/recurring/{rule_id}/pause` \| `/resume` | Pause or resume automatic posting. |
| `POST` | `/api/v1/recurring/{rule_id}/skip` | Skip the current occurrence without posting. |
| `POST` | `/api/v1/recurring/{rule_id}/run-now` | Post the current occurrence immediately. |

Business rules enforced by the service layer:

- Budgets are named containers and a user may keep any number of them; budget names are unique per user. Transactions reference the budget by id and store their own amount, so editing, renaming, or deleting another budget never rewrites recorded spending.
- Budgets can be archived (soft delete): archived budgets disappear from selectors, remain listed in Settings for 30 days, and are then removed by the scheduler when they hold no transactions. The user's last active budget can never be archived or deleted.
- A transaction's category must belong to the caller and be active. Transaction dates are free-form calendar dates; budgets are not tied to a month.
- The dashboard's summary figures (total expenses, remaining budget, average expense) and utilization are scoped to the current calendar month, because the spending budget is a monthly concept. The trend chart and category breakdown follow their selected range instead.
- A transaction amount is optional only when item rows are supplied; the API then derives the amount from the items using the same rounding formula as the Laravel original. Item quantities are whole numbers from 1 to 10,000.
- Currencies come from a fixed allowlist of 30 codes (PHP, USD, EUR, ...); the budget form offers exactly these.
- `notes` on transactions is only overwritten when the request contains it. An omitted `notes` keeps the stored value, while an explicitly empty `notes` clears it.
- Recurring rules post an expense automatically on their schedule (`weekly`/`monthly`/`yearly`, month-end dates clamped to the shorter month). Each posting carries the rule's optional merchant and payment method and records one itemized row (name = rule, quantity 1, unit price = the amount). Posting and advancing the schedule are guarded by a unique claim row per rule + occurrence + kind, so a scheduler restart can never double-post. Missed occurrences are caught up in order, capped at 60 per pass.
- Recurring rules are blocked from posting when their budget is archived or their category is archived — the rule is flagged "needs attention" instead of failing silently. Categories used by any recurring rule cannot be archived until the rule is paused or re-pointed.
- Reminders fire 5 days before and on the day of each occurrence: in-app via the bell/dashboard strip, and by email when SMTP is configured (deduplicated per rule + occurrence + kind).
- Sessions expire after 30 minutes (`SESSION_TTL` in `services/auth_service.rs`); the session cookie's `Max-Age` matches, so the browser and the database expire together.
- Merchants are matched case-insensitively after whitespace squashing and reused per user; the first display name that was stored is preserved.
- New accounts receive the twelve default categories with the exact names, colors, and Lucide icons from the Laravel application.

Success responses use `{ "success": true, "message": "...", "data": {}, "meta": null }`; error responses use `{ "success": false, "message": "...", "errors": {} }`. Client-facing failures never include SQL errors, stack traces, filesystem paths, or credentials.

Registration accepts a display `name` (1–100 characters), `email`, and `password`. User responses include `id`, `name`, `email`, `role`, `is_active`, and email verification status. Inactive users cannot log in or use existing sessions. The initial schema defines the user columns in this order: `id`, `name`, `email`, followed by the remaining fields.

### Authentication, reset, and email verification

Browser sessions use a random UUIDv4 HttpOnly cookie (`SameSite=Lax`, `Path=/`, seven-day expiry; Secure and `__Host-` prefixed in production). The session UUID is a bearer credential and is stored in PostgreSQL for revocation/expiry. Authenticated state-changing requests require the matching `X-CSRF-Token`; register/login/token-confirmation origins are checked against configured origins when an Origin header is present. Authenticated responses return the CSRF value in JSON; do not put the session ID in JavaScript storage.

For mobile clients, keep the same session and authorization services but add a separate bearer transport and secure platform credential storage (for example, OS keychain/keystore). Do not use browser localStorage for credentials. The cookie currently has no bearer-token transport.

Reset and verification tokens are random, purpose-bound, hashed in the database, expiring, and consumed transactionally. The API sends one-time links through the configured SMTP relay and never logs or returns raw tokens. Password-reset requests use a generic response to avoid account enumeration. Account registration remains available without SMTP, but users will need SMTP configured to receive verification messages. Email verification is reported in the authenticated user response; unverified accounts are not blocked from signing in.

Public registration always assigns `member`; client-supplied role fields are rejected. The admin-only user-management endpoints allow existing administrators to set either supported role (`member` or `admin`). The initial administrator must be provisioned manually after registering an account, for example:

```sql
UPDATE users
SET role = 'admin', updated_at = NOW()
WHERE LOWER(email) = LOWER('admin@example.com');
```

Run this through a controlled database session and confirm it updates exactly the intended account. The API prevents deleting, deactivating, or demoting the last active administrator and prevents administrators from deleting, deactivating, or changing their own role.

## Deployment

Build the non-root runtime image:

```powershell
docker build -t rust-api-starter .
```

Run `/usr/local/bin/migrate` as a one-off release step using the production image/environment, then deploy the API with `RUN_MIGRATIONS=false` (the production default). Provide `APP_ENV=production`, `APP_HOST=0.0.0.0`, explicit HTTPS `CORS_ORIGINS`, `MIGRATIONS_DIR=/app/migrations`, a production PostgreSQL URL, and secrets through the deployment platform. Do not expose PostgreSQL publicly. Use a TLS reverse proxy, health-check `/ready`, and allow graceful termination. Roll out additive database changes before code that depends on them.

## Security controls and OWASP API Security Top 10

| Risk | Protection and location | How to test / remaining deployment responsibility |
|---|---|---|
| API1 BOLA | `authorization::require_owner`; future domain queries must scope by owner in the repository | Ownership unit test; add cross-user integration tests with each resource |
| API2 Broken authentication | Argon2id, generic login failures, expiring/revocable sessions, rotation, CSRF and auth rate limit in `services/`, `repositories/`, `middleware/` | `tests/auth_api.rs` verifies unauthorized/expired/revoked sessions, generic login failure, rate limiting, CSRF; reset email delivery still needs adapter |
| API3 Property-level authorization | Strict DTOs reject unknown fields; output DTOs whitelist fields | Integration test attempts role mass assignment |
| API4 Resource consumption | 64 KiB body limit, 30-second timeout, configurable auth requests/IP/minute, seven-day session cap, bounded DB pool | Integration test oversized body and rate limit; pagination/file-upload limits must be added with those features |
| API5 Function-level authorization | `role_permissions`, `require_permission`, server-side admin check | Integration test denies member access; seed/provision admin using controlled operations |
| API6 Sensitive business flows | Auth/token confirmation rate limit; one-time expiring reset/verification token records | Integration test checks one-time reset consumption; distributed abuse protection requires shared rate limiting at the edge |
| API7 SSRF | No user-controlled outbound HTTP calls or arbitrary URL handling exist | Keep outbound calls behind explicit destination allowlists and DNS/redirect validation if introduced |
| API8 Misconfiguration | Explicit credentialed CORS allowlist, generic errors, security headers, startup config validation, production Secure cookies | CORS integration test; production checklist must verify TLS, origins, secrets, and headers |
| API9 Inventory management | Versioned routes and generated OpenAPI include health and auth routes | CI compiles OpenAPI; review its generated paths for each added endpoint |
| API10 Unsafe API consumption | No third-party API consumption is implemented | Any future adapter must validate response schemas, cap response size, set timeouts, and constrain destinations |

The in-process rate limiter is per instance and is not a substitute for a distributed limit at the gateway in horizontally scaled deployments. Rate limits and email delivery are business/deployment-specific controls that must be adjusted and monitored.

## Starting a new project

Clone this repository, rename the Cargo package/binary and Docker image, create domain-specific migrations and modules, then add explicit DTOs, service rules, owner-scoped repository operations, OpenAPI paths, and security tests for each new endpoint. Keep frontend code and generated TypeScript clients in separate repositories; generate clients from `/api-doc/openapi.json`.
