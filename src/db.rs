//! The connection pool and the embedded migrations (`migrations/`, applied with sqlx's own
//! history table, `_sqlx_migrations`).

use std::time::Duration;

use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// A small pool: the stack's PostgreSQL is shared and memory-capped.
pub fn pool(database_url: &str) -> Result<PgPool, sqlx::Error> {
    Ok(PgPoolOptions::new()
        .max_connections(4)
        .min_connections(0)
        .idle_timeout(Duration::from_secs(120))
        .acquire_timeout(Duration::from_secs(10))
        .connect_lazy_with(database_url.parse()?))
}

/// Connects and applies pending migrations.
pub async fn connect_and_migrate(database_url: &str) -> Result<PgPool, sqlx::Error> {
    let pool = pool(database_url)?;
    MIGRATOR.run(&pool).await?;
    Ok(pool)
}
