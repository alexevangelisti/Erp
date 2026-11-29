//! PostgreSQL persistence for the accounting core.
//!
//! - [`engine`]: the posting engine, the only writer of the journal (D2).
//! - [`reports`]: real-time trial balance, statements and entry queries.
//! - [`reference`]: lookups for master data.

pub mod engine;
pub mod error;
pub mod reference;
pub mod reports;

pub use error::DbError;

use sqlx::postgres::{PgPool, PgPoolOptions};

/// Schema migrations, embedded at compile time.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

pub async fn connect(database_url: &str) -> Result<PgPool, sqlx::Error> {
    PgPoolOptions::new().max_connections(10).connect(database_url).await
}
