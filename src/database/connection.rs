use anyhow::Result;
use sqlx::{PgPool, postgres::PgPoolOptions};
use std::{path::Path, time::Duration};

/// Opens the PostgreSQL connection pool used by the whole application.
///
/// Caps the pool at the configured size and bounds connection acquisition to
/// five seconds so a saturated database fails fast instead of hanging
/// requests.
pub async fn connect(database_url: &str, max_connections: u32) -> Result<PgPool> {
    let pool = PgPoolOptions::new()
        .max_connections(max_connections)
        .acquire_timeout(Duration::from_secs(5))
        .connect(database_url)
        .await?;

    Ok(pool)
}

/// Runs any pending SQL migrations from the configured directory.
///
/// Sqlx tracks applied migrations in its own table, so this is idempotent and
/// safe to call on every startup (the production default is to run it as a
/// separate release step instead).
pub async fn migrate(pool: &PgPool, migrations_dir: &str) -> Result<()> {
    let migrator = sqlx::migrate::Migrator::new(Path::new(migrations_dir)).await?;
    migrator.run(pool).await?;
    Ok(())
}
