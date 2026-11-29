//! Accounting domain: the rules that hold regardless of storage or transport.
//!
//! The central type is [`journal::EntryDraft`]; the only way to obtain a
//! [`journal::ValidatedEntry`] is [`journal::EntryDraft::validate`], so code
//! that persists entries cannot receive an unbalanced one.

pub mod codes;
pub mod error;
pub mod journal;

pub use error::PostingError;
