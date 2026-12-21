//! Database connections.

use std::time::Duration;

use anyhow::{Context, Result};
use sqlx::{Executor, PgPool, postgres::PgPoolOptions};

const SCHEMA: &str = include_str!("../../database/schema.sql");
const ROLES: &str = include_str!("../../database/roles.sql");

pub async fn connect(url: &str, connections: u32) -> Result<PgPool> {
    PgPoolOptions::new()
        .max_connections(connections)
        .acquire_timeout(Duration::from_secs(5))
        .after_connect(|connection, _| {
            Box::pin(async move {
                connection.execute("SET search_path = mealplan; SET statement_timeout = '60s'").await?;
                Ok(())
            })
        })
        .connect(url)
        .await
        .context("cannot connect to the database")
}

/// Creates the schema if it is missing, and the two accounts. Needs an administrator's address.
pub async fn initialize(admin: &PgPool) -> Result<()> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT FROM pg_namespace WHERE nspname = 'mealplan')")
        .fetch_one(admin)
        .await?;
    if !exists {
        sqlx::raw_sql(SCHEMA).execute(admin).await.context("schema.sql")?;
    }
    sqlx::raw_sql(ROLES).execute(admin).await.context("roles.sql")?;
    Ok(())
}
