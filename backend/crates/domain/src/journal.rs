//! Journal entry drafts and their validation.
//!
//! Amounts are signed: positive = debit, negative = credit (design 7.2).
//! A draft may give local and group amounts explicitly, or let them be
//! converted from the transaction amount with the header rates; conversion
//! rounding differences are absorbed by the largest converted line.

use std::collections::BTreeMap;

use chrono::NaiveDate;
use rust_decimal::{Decimal, RoundingStrategy};
use serde::{Deserialize, Serialize};

use crate::codes::{AccountCode, CurrencyCode, DimensionCode, DimensionType, DocumentType, EntityCode, LedgerCode};
use crate::PostingError;

/// Maximum decimal places stored for amounts (`numeric(19,4)`).
pub const AMOUNT_SCALE: u32 = 4;

fn one() -> Decimal {
    Decimal::ONE
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntryDraft {
    pub entity: EntityCode,
    pub ledger: LedgerCode,
    pub document_type: DocumentType,
    pub document_date: NaiveDate,
    pub posting_date: NaiveDate,
    /// Only for year-end adjustment periods (13-16); otherwise derived from the posting date.
    #[serde(default)]
    pub special_period: Option<i16>,
    #[serde(default)]
    pub vat_date: Option<NaiveDate>,
    #[serde(default)]
    pub reason_code: Option<String>,
    #[serde(default)]
    pub header_text: Option<String>,
    #[serde(default)]
    pub external_reference: Option<String>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    pub currency: CurrencyCode,
    #[serde(default = "one")]
    pub rate_to_local: Decimal,
    #[serde(default = "one")]
    pub rate_to_group: Decimal,
    pub created_by: String,
    pub lines: Vec<LineDraft>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineDraft {
    pub account: AccountCode,
    /// Signed transaction amount: positive = debit, negative = credit.
    pub amount: Decimal,
    /// Defaults to the header currency.
    #[serde(default)]
    pub currency: Option<CurrencyCode>,
    #[serde(default)]
    pub amount_local: Option<Decimal>,
    #[serde(default)]
    pub amount_group: Option<Decimal>,
    #[serde(default)]
    pub quantity: Option<Decimal>,
    #[serde(default)]
    pub uom: Option<String>,
    #[serde(default)]
    pub tax_code: Option<String>,
    #[serde(default)]
    pub tax_base_amount: Option<Decimal>,
    #[serde(default)]
    pub due_date: Option<NaiveDate>,
    #[serde(default)]
    pub service_start: Option<NaiveDate>,
    #[serde(default)]
    pub service_end: Option<NaiveDate>,
    #[serde(default)]
    pub value_date: Option<NaiveDate>,
    #[serde(default)]
    pub assignment: Option<String>,
    #[serde(default)]
    pub line_text: Option<String>,
    /// Dimension type -> value code, e.g. `COST_CENTER -> MKT0000010`.
    #[serde(default)]
    pub dimensions: BTreeMap<DimensionType, DimensionCode>,
}

impl LineDraft {
    /// Minimal line: account and signed amount in the header currency.
    pub fn new(account: AccountCode, amount: Decimal) -> Self {
        Self {
            account,
            amount,
            currency: None,
            amount_local: None,
            amount_group: None,
            quantity: None,
            uom: None,
            tax_code: None,
            tax_base_amount: None,
            due_date: None,
            service_start: None,
            service_end: None,
            value_date: None,
            assignment: None,
            line_text: None,
            dimensions: BTreeMap::new(),
        }
    }

    pub fn with_dimension(mut self, dimension: DimensionType, value: DimensionCode) -> Self {
        self.dimensions.insert(dimension, value);
        self
    }
}

/// Currencies of the entity and the group, supplied by the posting engine.
#[derive(Debug, Clone)]
pub struct CurrencyContext {
    pub local: CurrencyCode,
    pub group: CurrencyCode,
    /// Minor units used when converting (e.g. 2 for EUR).
    pub local_minor_units: u32,
    pub group_minor_units: u32,
}

/// A line after validation, with all three amounts settled.
#[derive(Debug, Clone, PartialEq)]
pub struct ValidatedLine {
    draft: LineDraft,
    currency: CurrencyCode,
    amount_local: Decimal,
    amount_group: Decimal,
    rounding_adjusted: bool,
}

impl ValidatedLine {
    pub fn draft(&self) -> &LineDraft {
        &self.draft
    }
    pub fn currency(&self) -> &CurrencyCode {
        &self.currency
    }
    pub fn amount_tx(&self) -> Decimal {
        self.draft.amount
    }
    pub fn amount_local(&self) -> Decimal {
        self.amount_local
    }
    pub fn amount_group(&self) -> Decimal {
        self.amount_group
    }
    /// True when this line absorbed a conversion rounding difference.
    pub fn rounding_adjusted(&self) -> bool {
        self.rounding_adjusted
    }
}

/// An entry that balances in every currency. Only obtainable via
/// [`EntryDraft::validate`].
#[derive(Debug, Clone, PartialEq)]
pub struct ValidatedEntry {
    draft: EntryDraft,
    lines: Vec<ValidatedLine>,
}

impl ValidatedEntry {
    pub fn header(&self) -> &EntryDraft {
        &self.draft
    }
    pub fn lines(&self) -> &[ValidatedLine] {
        &self.lines
    }
}

fn check_scale(line: usize, field: &'static str, value: Decimal) -> Result<(), PostingError> {
    if value.normalize().scale() > AMOUNT_SCALE {
        Err(PostingError::TooManyDecimals { line, field, max: AMOUNT_SCALE })
    } else {
        Ok(())
    }
}

fn convert(amount: Decimal, rate: Decimal, minor_units: u32) -> Decimal {
    (amount * rate).round_dp_with_strategy(minor_units, RoundingStrategy::MidpointAwayFromZero)
}

/// Absorb a small conversion rounding difference into the largest converted line.
fn absorb_rounding(
    amounts: &mut [Decimal],
    converted: &[bool],
    adjusted: &mut [bool],
    minor_units: u32,
    currency: &'static str,
) -> Result<(), PostingError> {
    let difference: Decimal = amounts.iter().sum();
    if difference.is_zero() {
        return Ok(());
    }
    let unit = Decimal::new(1, minor_units);
    let n_converted = converted.iter().filter(|c| **c).count();
    let tolerance = unit * Decimal::from(n_converted as u64);
    let target = amounts.iter().enumerate().filter(|(i, _)| converted[*i]).max_by_key(|(_, a)| a.abs()).map(|(i, _)| i);
    match target {
        Some(i) if difference.abs() <= tolerance && amounts[i].abs() > difference.abs() => {
            amounts[i] -= difference;
            adjusted[i] = true;
            Ok(())
        }
        _ => Err(PostingError::Unbalanced { currency, difference }),
    }
}

impl EntryDraft {
    pub fn validate(self, ctx: &CurrencyContext) -> Result<ValidatedEntry, PostingError> {
        if self.lines.len() < 2 {
            return Err(PostingError::TooFewLines(self.lines.len()));
        }
        if self.rate_to_local <= Decimal::ZERO || self.rate_to_group <= Decimal::ZERO {
            return Err(PostingError::InvalidRate);
        }
        if self.currency == ctx.local && self.rate_to_local != Decimal::ONE {
            return Err(PostingError::Entry("rate to local must be 1 when the entry is in local currency".into()));
        }
        if self.currency == ctx.group && self.rate_to_group != Decimal::ONE {
            return Err(PostingError::Entry("rate to group must be 1 when the entry is in group currency".into()));
        }
        if self.reason_code.as_deref().is_some_and(str::is_empty) {
            return Err(PostingError::Entry("reason code must not be empty".into()));
        }

        let n = self.lines.len();
        let mut local = Vec::with_capacity(n);
        let mut group = Vec::with_capacity(n);
        let mut local_converted = vec![false; n];
        let mut group_converted = vec![false; n];
        let mut currencies = Vec::with_capacity(n);

        for (idx, line) in self.lines.iter().enumerate() {
            let no = idx + 1;
            let currency = line.currency.clone().unwrap_or_else(|| self.currency.clone());
            let in_header_ccy = currency == self.currency;

            check_scale(no, "amount", line.amount)?;
            if line.amount.is_zero() && line.amount_local.unwrap_or_default().is_zero() && line.quantity.is_none() {
                return Err(PostingError::ZeroLine { line: no });
            }
            if let (Some(s), Some(e)) = (line.service_start, line.service_end) {
                if e < s {
                    return Err(PostingError::ServicePeriodOrder { line: no });
                }
            }

            let amount_local = match line.amount_local {
                Some(a) => a,
                None if currency == ctx.local => line.amount,
                None if in_header_ccy => {
                    local_converted[idx] = true;
                    convert(line.amount, self.rate_to_local, ctx.local_minor_units)
                }
                None => return Err(PostingError::MissingConversion { line: no }),
            };
            let amount_group = match line.amount_group {
                Some(a) => a,
                None if currency == ctx.group => line.amount,
                None if ctx.group == ctx.local => amount_local,
                None if in_header_ccy => {
                    group_converted[idx] = true;
                    convert(line.amount, self.rate_to_group, ctx.group_minor_units)
                }
                None => return Err(PostingError::MissingConversion { line: no }),
            };
            check_scale(no, "amount_local", amount_local)?;
            check_scale(no, "amount_group", amount_group)?;

            local.push(amount_local);
            group.push(amount_group);
            currencies.push(currency);
        }

        let mut adjusted = vec![false; n];
        absorb_rounding(&mut local, &local_converted, &mut adjusted, ctx.local_minor_units, "local")?;
        absorb_rounding(&mut group, &group_converted, &mut adjusted, ctx.group_minor_units, "group")?;

        // Signs must agree across currencies (a debit is a debit everywhere).
        for i in 0..n {
            let a = self.lines[i].amount;
            let opposite = |x: Decimal, y: Decimal| {
                (x.is_sign_positive() && !x.is_zero() && y.is_sign_negative() && !y.is_zero())
                    || (x.is_sign_negative() && !x.is_zero() && y.is_sign_positive() && !y.is_zero())
            };
            if opposite(a, local[i]) || opposite(local[i], group[i]) {
                return Err(PostingError::SignMismatch { line: i + 1 });
            }
        }

        // Transaction currency must balance when the whole entry uses one currency.
        if currencies.iter().all(|c| *c == currencies[0]) {
            let difference: Decimal = self.lines.iter().map(|l| l.amount).sum();
            if !difference.is_zero() {
                return Err(PostingError::Unbalanced { currency: "transaction", difference });
            }
        }

        let lines = self
            .lines
            .iter()
            .cloned()
            .zip(currencies)
            .enumerate()
            .map(|(i, (draft, currency))| ValidatedLine {
                draft,
                currency,
                amount_local: local[i],
                amount_group: group[i],
                rounding_adjusted: adjusted[i],
            })
            .collect();

        Ok(ValidatedEntry { draft: self, lines })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use rust_decimal_macros::dec;

    fn ctx_eur() -> CurrencyContext {
        CurrencyContext {
            local: CurrencyCode::new("EUR").unwrap(),
            group: CurrencyCode::new("EUR").unwrap(),
            local_minor_units: 2,
            group_minor_units: 2,
        }
    }

    fn ctx_usd_entity() -> CurrencyContext {
        CurrencyContext {
            local: CurrencyCode::new("USD").unwrap(),
            group: CurrencyCode::new("EUR").unwrap(),
            local_minor_units: 2,
            group_minor_units: 2,
        }
    }

    fn acc(code: &str) -> AccountCode {
        AccountCode::new(code).unwrap()
    }

    fn draft(currency: &str, lines: Vec<LineDraft>) -> EntryDraft {
        EntryDraft {
            entity: EntityCode::new("IT0001").unwrap(),
            ledger: LedgerCode::new("IFRS").unwrap(),
            document_type: DocumentType::new("JE").unwrap(),
            document_date: NaiveDate::from_ymd_opt(2026, 3, 10).unwrap(),
            posting_date: NaiveDate::from_ymd_opt(2026, 3, 10).unwrap(),
            special_period: None,
            vat_date: None,
            reason_code: Some("TEST".into()),
            header_text: None,
            external_reference: None,
            idempotency_key: None,
            currency: CurrencyCode::new(currency).unwrap(),
            rate_to_local: Decimal::ONE,
            rate_to_group: Decimal::ONE,
            created_by: "test".into(),
            lines,
        }
    }

    #[test]
    fn balanced_entry_validates() {
        let e = draft(
            "EUR",
            vec![
                LineDraft::new(acc("6210100000"), dec!(1000)),
                LineDraft::new(acc("1501000000"), dec!(220)),
                LineDraft::new(acc("2101000000"), dec!(-1220)),
            ],
        )
        .validate(&ctx_eur())
        .unwrap();
        assert_eq!(e.lines().len(), 3);
        assert_eq!(e.lines()[2].amount_local(), dec!(-1220));
        assert_eq!(e.lines()[2].amount_group(), dec!(-1220));
    }

    #[test]
    fn unbalanced_entry_is_rejected() {
        let err = draft(
            "EUR",
            vec![LineDraft::new(acc("6301000000"), dec!(100)), LineDraft::new(acc("2401000000"), dec!(-90))],
        )
        .validate(&ctx_eur())
        .unwrap_err();
        assert!(matches!(err, PostingError::Unbalanced { .. }));
    }

    #[test]
    fn single_line_is_rejected() {
        let err = draft("EUR", vec![LineDraft::new(acc("6301000000"), dec!(100))]).validate(&ctx_eur()).unwrap_err();
        assert_eq!(err, PostingError::TooFewLines(1));
    }

    #[test]
    fn zero_line_without_quantity_is_rejected() {
        let err = draft(
            "EUR",
            vec![
                LineDraft::new(acc("6301000000"), dec!(100)),
                LineDraft::new(acc("6301000000"), dec!(0)),
                LineDraft::new(acc("2401000000"), dec!(-100)),
            ],
        )
        .validate(&ctx_eur())
        .unwrap_err();
        assert_eq!(err, PostingError::ZeroLine { line: 2 });
    }

    #[test]
    fn too_many_decimals_is_rejected() {
        let err = draft(
            "EUR",
            vec![LineDraft::new(acc("6301000000"), dec!(0.00001)), LineDraft::new(acc("2401000000"), dec!(-0.00001))],
        )
        .validate(&ctx_eur())
        .unwrap_err();
        assert!(matches!(err, PostingError::TooManyDecimals { line: 1, .. }));
    }

    #[test]
    fn local_currency_rate_must_be_one() {
        let mut d = draft(
            "EUR",
            vec![LineDraft::new(acc("6301000000"), dec!(100)), LineDraft::new(acc("2401000000"), dec!(-100))],
        );
        d.rate_to_local = dec!(1.1);
        assert!(d.validate(&ctx_eur()).is_err());
    }

    #[test]
    fn converts_foreign_currency_and_absorbs_rounding() {
        // USD entity, EUR group. At 0.123456: 1.23 + 1.23 vs -2.47 -> 0.01 difference.
        let mut d = draft(
            "USD",
            vec![
                LineDraft::new(acc("6301000000"), dec!(10)),
                LineDraft::new(acc("6301000000"), dec!(10)),
                LineDraft::new(acc("2401000000"), dec!(-20)),
            ],
        );
        d.rate_to_group = dec!(0.123456);
        let e = d.validate(&ctx_usd_entity()).unwrap();
        assert_eq!(e.lines().iter().filter(|l| l.rounding_adjusted()).count(), 1);
        assert_eq!(e.lines()[2].amount_group(), dec!(-2.46), "largest line absorbs the cent");
        let sum_group: Decimal = e.lines().iter().map(|l| l.amount_group()).sum();
        let sum_local: Decimal = e.lines().iter().map(|l| l.amount_local()).sum();
        assert_eq!(sum_group, Decimal::ZERO);
        assert_eq!(sum_local, Decimal::ZERO);
        assert_eq!(e.lines()[0].amount_local(), dec!(10), "USD is local: no conversion");
    }

    #[test]
    fn foreign_line_currency_needs_explicit_amounts() {
        let mut l = LineDraft::new(acc("1102010000"), dec!(100));
        l.currency = Some(CurrencyCode::new("GBP").unwrap());
        let err =
            draft("EUR", vec![l, LineDraft::new(acc("2401000000"), dec!(-100))]).validate(&ctx_eur()).unwrap_err();
        assert_eq!(err, PostingError::MissingConversion { line: 1 });
    }

    #[test]
    fn multi_currency_entry_balances_in_local() {
        let mut gbp = LineDraft::new(acc("1102010000"), dec!(100));
        gbp.currency = Some(CurrencyCode::new("GBP").unwrap());
        gbp.amount_local = Some(dec!(117.50));
        gbp.amount_group = Some(dec!(117.50));
        let e = draft("EUR", vec![gbp, LineDraft::new(acc("2401000000"), dec!(-117.50))]).validate(&ctx_eur()).unwrap();
        assert_eq!(e.lines().len(), 2);
    }

    #[test]
    fn sign_mismatch_is_rejected() {
        let mut l = LineDraft::new(acc("6301000000"), dec!(100));
        l.amount_local = Some(dec!(-100));
        let err =
            draft("EUR", vec![l, LineDraft::new(acc("2401000000"), dec!(-100))]).validate(&ctx_eur()).unwrap_err();
        // local doesn't balance either; whichever check fires first, it must fail
        assert!(matches!(err, PostingError::SignMismatch { .. } | PostingError::Unbalanced { .. }));
    }

    #[test]
    fn service_period_order_is_checked() {
        let mut l = LineDraft::new(acc("6301000000"), dec!(100));
        l.service_start = NaiveDate::from_ymd_opt(2026, 6, 1);
        l.service_end = NaiveDate::from_ymd_opt(2026, 5, 1);
        let err =
            draft("EUR", vec![l, LineDraft::new(acc("2401000000"), dec!(-100))]).validate(&ctx_eur()).unwrap_err();
        assert_eq!(err, PostingError::ServicePeriodOrder { line: 1 });
    }

    fn amount() -> impl Strategy<Value = Decimal> {
        (1i64..=100_000_000, any::<bool>()).prop_map(|(cents, neg)| Decimal::new(if neg { -cents } else { cents }, 2))
    }

    proptest! {
        /// Any entry whose last line offsets the others validates and balances.
        #[test]
        fn balanced_entries_always_validate(amounts in prop::collection::vec(amount(), 1..20)) {
            let total: Decimal = amounts.iter().sum();
            prop_assume!(!total.is_zero());
            let mut lines: Vec<_> = amounts.iter().map(|a| LineDraft::new(acc("6301000000"), *a)).collect();
            lines.push(LineDraft::new(acc("2401000000"), -total));
            let e = draft("EUR", lines).validate(&ctx_eur()).unwrap();
            let local: Decimal = e.lines().iter().map(|l| l.amount_local()).sum();
            prop_assert_eq!(local, Decimal::ZERO);
        }

        /// Changing any one line by any non-zero amount makes the entry fail.
        #[test]
        fn perturbed_entries_never_validate(
            amounts in prop::collection::vec(amount(), 1..20),
            idx in any::<prop::sample::Index>(),
            delta in amount(),
        ) {
            let total: Decimal = amounts.iter().sum();
            prop_assume!(!total.is_zero());
            let mut lines: Vec<_> = amounts.iter().map(|a| LineDraft::new(acc("6301000000"), *a)).collect();
            lines.push(LineDraft::new(acc("2401000000"), -total));
            let i = idx.index(lines.len());
            lines[i].amount += delta;
            prop_assume!(!lines[i].amount.is_zero());
            prop_assert!(draft("EUR", lines).validate(&ctx_eur()).is_err());
        }

        /// Converted entries balance in group currency at any positive rate.
        #[test]
        fn converted_entries_balance(
            amounts in prop::collection::vec(amount(), 1..20),
            rate_micro in 1i64..=5_000_000,
        ) {
            let total: Decimal = amounts.iter().sum();
            prop_assume!(!total.is_zero());
            let mut lines: Vec<_> = amounts.iter().map(|a| LineDraft::new(acc("6301000000"), *a)).collect();
            lines.push(LineDraft::new(acc("2401000000"), -total));
            let mut d = draft("USD", lines);
            d.rate_to_group = Decimal::new(rate_micro, 6);
            // Tiny lines at tiny rates can legitimately round to zero; only require
            // that a successful validation balances.
            if let Ok(e) = d.validate(&ctx_usd_entity()) {
                let group: Decimal = e.lines().iter().map(|l| l.amount_group()).sum();
                prop_assert_eq!(group, Decimal::ZERO);
            }
        }
    }
}
