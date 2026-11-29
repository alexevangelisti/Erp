use rust_decimal::Decimal;
use thiserror::Error;

/// Every reason a posting can be refused. Shown to users, so messages are
/// specific about what to fix.
#[derive(Debug, Error, Clone, PartialEq)]
pub enum PostingError {
    #[error("invalid {kind} code '{value}'")]
    InvalidCode { kind: &'static str, value: String },

    #[error("an entry needs at least 2 lines, got {0}")]
    TooFewLines(usize),

    #[error("line {line}: amount must not be zero unless a quantity is given")]
    ZeroLine { line: usize },

    #[error("line {line}: {field} has more than {max} decimal places")]
    TooManyDecimals { line: usize, field: &'static str, max: u32 },

    #[error("line {line}: amounts in different currencies have opposite signs")]
    SignMismatch { line: usize },

    #[error("entry does not balance in {currency} currency (difference {difference})")]
    Unbalanced { currency: &'static str, difference: Decimal },

    #[error("exchange rate must be positive")]
    InvalidRate,

    #[error("line {line}: amounts in a foreign currency need explicit local and group amounts")]
    MissingConversion { line: usize },

    #[error("line {line}: service period ends before it starts")]
    ServicePeriodOrder { line: usize },

    #[error("line {line}: {message}")]
    Line { line: usize, message: String },

    #[error("{0}")]
    Entry(String),

    #[error("period {fiscal_year}/{period_no} is {status} for ledger {ledger}")]
    PeriodNotOpen { fiscal_year: i32, period_no: i16, ledger: String, status: String },

    #[error("{kind} '{code}' not found")]
    NotFound { kind: &'static str, code: String },
}

impl PostingError {
    pub fn line(line: usize, message: impl Into<String>) -> Self {
        Self::Line { line, message: message.into() }
    }
}
