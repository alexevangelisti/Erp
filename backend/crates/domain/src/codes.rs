//! Validated code types. Codes are labels: lines reference internal IDs,
//! and masks are configurable in the database (design D9). These types
//! enforce the structural minimum so a code of one kind cannot be passed
//! where another is expected.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::PostingError;

fn check(kind: &'static str, value: &str, max: usize, extra: &[char]) -> Result<(), PostingError> {
    let ok = !value.is_empty()
        && value.len() <= max
        && value.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || extra.contains(&c));
    if ok {
        Ok(())
    } else {
        Err(PostingError::InvalidCode { kind, value: value.to_owned() })
    }
}

macro_rules! code_type {
    ($(#[$doc:meta])* $name:ident, $kind:literal, $validate:expr) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, PostingError> {
                let value = value.into();
                let validate: fn(&str) -> Result<(), PostingError> = $validate;
                validate(&value)?;
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = PostingError;
            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(code: $name) -> String {
                code.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

code_type!(
    /// Legal entity, e.g. `IT0001`.
    EntityCode, "entity", |v| check("entity", v, 6, &[])
);
code_type!(
    /// Ledger, e.g. `IFRS`, `ITGAAP`.
    LedgerCode, "ledger", |v| check("ledger", v, 10, &['_'])
);
code_type!(
    /// ISO 4217 currency, e.g. `EUR`.
    CurrencyCode, "currency", |v| {
        if v.len() == 3 && v.chars().all(|c| c.is_ascii_uppercase()) {
            Ok(())
        } else {
            Err(PostingError::InvalidCode { kind: "currency", value: v.to_owned() })
        }
    }
);
code_type!(
    /// Natural account. Structural check only (digits); the chart mask is
    /// enforced by the database.
    AccountCode, "account", |v| {
        if !v.is_empty() && v.len() <= 20 && v.chars().all(|c| c.is_ascii_digit()) {
            Ok(())
        } else {
            Err(PostingError::InvalidCode { kind: "account", value: v.to_owned() })
        }
    }
);
code_type!(
    /// Document type, e.g. `JE`, `SI`.
    DocumentType, "document type", |v| {
        if v.len() == 2 && v.chars().all(|c| c.is_ascii_uppercase()) {
            Ok(())
        } else {
            Err(PostingError::InvalidCode { kind: "document type", value: v.to_owned() })
        }
    }
);
code_type!(
    /// Dimension type, e.g. `COST_CENTER`.
    DimensionType, "dimension type", |v| check("dimension type", v, 30, &['_'])
);
code_type!(
    /// Dimension value code. Per-type masks are enforced by the database.
    DimensionCode, "dimension value", |v| check("dimension value", v, 24, &['-', '.'])
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_codes() {
        assert!(EntityCode::new("IT0001").is_ok());
        assert!(AccountCode::new("6210100000").is_ok());
        assert!(CurrencyCode::new("EUR").is_ok());
        assert!(DimensionCode::new("PRJ-2026-00014").is_ok());
        assert!(DimensionCode::new("PRJ-2026-00014.02.03").is_ok());
    }

    #[test]
    fn rejects_invalid_codes() {
        assert!(EntityCode::new("it0001").is_err());
        assert!(EntityCode::new("IT00001").is_err());
        assert!(AccountCode::new("62A0").is_err());
        assert!(CurrencyCode::new("EU").is_err());
        assert!(DimensionCode::new("").is_err());
        assert!(DimensionCode::new("has space").is_err());
    }

    #[test]
    fn conversion_from_string_validates() {
        assert!(EntityCode::try_from("IT0001".to_owned()).is_ok());
        assert!(EntityCode::try_from("bad code".to_owned()).is_err());
    }
}
