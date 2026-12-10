use anyhow::{Context, Result};
use rust_api_starter::{config::Settings, database};

/// Connects to the database and applies pending migrations.
#[tokio::main]
async fn main() -> Result<()> {
    if std::path::Path::new(".env").exists() {
        dotenvy::dotenv().context("failed to load .env")?;
    }

    let settings = Settings::from_env()?;
    let pool = database::connect(&settings.database_url, settings.database_max_connections)
        .await
        .context("failed to connect to PostgreSQL")?;
    database::migrate(&pool, &settings.migrations_dir)
        .await
        .context("failed to apply database migrations")?;
    println!("Database migrations completed.");
    Ok(())
}
