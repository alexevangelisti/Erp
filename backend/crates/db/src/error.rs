use erp_domain::PostingError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DbError {
    /// The posting was refused by an accounting rule (engine or database).
    #[error(transparent)]
    Posting(#[from] PostingError),

    /// A database invariant (trigger or constraint) refused the change.
    #[error("{0}")]
    Rule(String),

    #[error("not found: {0}")]
    NotFound(String),

    #[error(transparent)]
    Sqlx(sqlx::Error),
}

impl From<sqlx::Error> for DbError {
    fn from(err: sqlx::Error) -> Self {
        if let sqlx::Error::Database(db) = &err {
            // P0001 = raise exception from our triggers; 23xxx = integrity constraints.
            let code = db.code().map(|c| c.into_owned()).unwrap_or_default();
            if code == "P0001" || code.starts_with("23") {
                return DbError::Rule(db.message().to_owned());
            }
        }
        DbError::Sqlx(err)
    }
}

impl DbError {
    /// True when the caller sent something that breaks a rule (HTTP 422),
    /// as opposed to an infrastructure failure.
    pub fn is_rejection(&self) -> bool {
        matches!(self, DbError::Posting(_) | DbError::Rule(_))
    }
}
