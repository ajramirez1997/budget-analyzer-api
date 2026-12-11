use anyhow::{Context, Result};
use rust_api_starter::{app, config::Settings, database};
use std::net::SocketAddr;
use tokio::net::TcpListener;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

/// Loads settings, initializes logging and the database, then serves the HTTP app until shutdown.
#[tokio::main]
async fn main() -> Result<()> {
    load_dotenv()?;

    let settings = Settings::from_env()?;
    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::new(&settings.log_level))
        .with(tracing_subscriber::fmt::layer().json())
        .init();

    let pool = database::connect(&settings.database_url, settings.database_max_connections)
        .await
        .context("failed to initialize PostgreSQL connection pool")?;
    if settings.run_migrations {
        database::migrate(&pool, &settings.migrations_dir)
            .await
            .context("failed to apply database migrations")?;
    }

    let address = settings.bind_address()?;
    let listener = TcpListener::bind(address)
        .await
        .with_context(|| format!("failed to bind HTTP listener to {address}"))?;

    // Recurring-expense scheduler: posts due rules, generates reminders, and
    // cleans up expired archived budgets every minute. Runs once at startup
    // first so missed occurrences are caught up after a restart.
    let scheduler_pool = pool.clone();
    let scheduler_settings = settings.clone();
    tokio::spawn(async move {
        loop {
            if let Err(error) = rust_api_starter::services::recurring_service::process_due(
                &scheduler_pool,
                &scheduler_settings,
                time::OffsetDateTime::now_utc(),
            )
            .await
            {
                tracing::error!(error = %error, "recurring scheduler tick failed");
            }
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        }
    });

    tracing::info!(%address, environment = %settings.environment, "server started");

    axum::serve(
        listener,
        app::router(pool, settings).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    .context("HTTP server failed")?;

    Ok(())
}

/// Loads a `.env` file from the working directory when one is present.
fn load_dotenv() -> Result<()> {
    if std::path::Path::new(".env").exists() {
        dotenvy::dotenv().context("failed to load .env")?;
    }

    Ok(())
}

/// Resolves on Ctrl-C or SIGTERM so the server can shut down gracefully.
async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(%error, "failed to listen for Ctrl-C");
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::error!(%error, "failed to listen for SIGTERM");
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tracing::info!("shutdown signal received");
}
