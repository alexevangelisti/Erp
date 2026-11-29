//! Integration tests against PostgreSQL. Each test gets a fresh database with
//! migrations applied (sqlx::test) and the dev seed loaded.
//! Requires DATABASE_URL pointing at a server where the user may create databases.

use chrono::NaiveDate;
use erp_db::{engine, reports, DbError};
use erp_domain::codes::*;
use erp_domain::journal::{EntryDraft, LineDraft};
use rust_decimal::Decimal;
use rust_decimal_macros::dec;
use sqlx::PgPool;

const SEED: &str = include_str!("../../../seeds/dev_seed.sql");

async fn seed(pool: &PgPool) {
    sqlx::raw_sql(SEED).execute(pool).await.expect("seed");
}

fn date(m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, m, d).unwrap()
}

fn entry(ledger: &str, doc: &str, lines: Vec<LineDraft>) -> EntryDraft {
    EntryDraft {
        entity: EntityCode::new("IT0001").unwrap(),
        ledger: LedgerCode::new(ledger).unwrap(),
        document_type: DocumentType::new(doc).unwrap(),
        document_date: date(3, 10),
        posting_date: date(3, 10),
        special_period: None,
        vat_date: None,
        reason_code: Some("TEST".into()),
        header_text: None,
        external_reference: None,
        idempotency_key: None,
        currency: CurrencyCode::new("EUR").unwrap(),
        rate_to_local: Decimal::ONE,
        rate_to_group: Decimal::ONE,
        created_by: "test".into(),
        lines,
    }
}

fn line(account: &str, amount: Decimal) -> LineDraft {
    LineDraft::new(AccountCode::new(account).unwrap(), amount)
}

trait Dim {
    fn dim(self, t: &str, v: &str) -> Self;
    fn tax(self, code: &str) -> Self;
}

impl Dim for LineDraft {
    fn dim(self, t: &str, v: &str) -> Self {
        self.with_dimension(DimensionType::new(t).unwrap(), DimensionCode::new(v).unwrap())
    }
    fn tax(mut self, code: &str) -> Self {
        self.tax_code = Some(code.into());
        self
    }
}

fn rent(amount: Decimal) -> Vec<LineDraft> {
    vec![line("6301000000", amount).dim("COST_CENTER", "ADM0000001"), line("2401000000", -amount)]
}

fn rejection(err: DbError) -> String {
    assert!(err.is_rejection(), "expected a rule rejection, got {err:?}");
    err.to_string()
}

fn balance(rows: &[reports::TrialBalanceRow], account: &str) -> Decimal {
    rows.iter().find(|r| r.account_code == account).map(|r| r.balance).unwrap_or_default()
}

#[sqlx::test(migrator = "erp_db::MIGRATOR")]
async fn purchase_invoice_derives_and_propagates_dimensions(pool: PgPool) {
    seed(&pool).await;
    let posted = engine::post(
        &pool,
        entry(
            "IFRS",
            "PI",
            vec![
                line("6210100000", dec!(1000)).dim("COST_CENTER", "MKT0000010"),
                line("1501000000", dec!(220)).tax("V22"),
                line("2101000000", dec!(-1220)).dim("SUPPLIER", "P00000000123"),
            ],
        ),
    )
    .await
    .unwrap();
    assert_eq!(posted.entry_number, 1);
    assert_eq!((posted.fiscal_year, posted.period_no), (2026, 3));

    let detail = reports::get_entry(&pool, posted.id).await.unwrap();
    let l1 = &detail.lines[0].dimensions;
    assert_eq!(l1["PROFIT_CENTER"], "PC00000100", "derived from cost center");
    assert_eq!(l1["SEGMENT"], "SEGEU1", "derived from profit center");
    assert_eq!(l1["BUSINESS_UNIT"], "BU0010");
    assert_eq!(l1["FUNCTIONAL_AREA"], "SALE");
    let l2 = &detail.lines[1].dimensions;
    assert_eq!(l2["PROFIT_CENTER"], "PC00000100", "propagated to the VAT line");
    assert_eq!(l2["SEGMENT"], "SEGEU1");
    assert!(!l2.contains_key("COST_CENTER"));
    let l3 = &detail.lines[2].dimensions;
    assert_eq!(l3["SUPPLIER_GROUP"], "MKTAGENCY", "derived from supplier master");
    assert_eq!(l3["PROFIT_CENTER"], "PC00000100");
    assert!(detail.lines[0].derivation_trace.is_some());
    assert_eq!(detail.lines[2].dc, "C");
}

#[sqlx::test(migrator = "erp_db::MIGRATOR")]
async fn manual_entry_cannot_post_to_control_account(pool: PgPool) {
    seed(&pool).await;
    let err = engine::post(
        &pool,
        entry(
            "IFRS",
            "JE",
            vec![
                line("6301000000", dec!(100)).dim("COST_CENTER", "ADM0000001"),
                line("2101000000", dec!(-100)).dim("SUPPLIER", "P00000000123"),
            ],
        ),
    )
    .await
    .unwrap_err();
    assert!(rejection(err).contains("control account"));
}

#[sqlx::test(migrator = "erp_db::MIGRATOR")]
async fn required_and_forbidden_dimensions_are_enforced(pool: PgPool) {
    seed(&pool).await;
    let err =
        engine::post(&pool, entry("IFRS", "JE", vec![line("6301000000", dec!(100)), line("2401000000", dec!(-100))]))
            .await
            .unwrap_err();
    assert!(rejection(err).contains("requires COST_CENTER"));

    let err = engine::post(
        &pool,
        entry(
            "IFRS",
            "JE",
            vec![
                line("6301000000", dec!(100)).dim("COST_CENTER", "ADM0000001"),
                line("2401000000", dec!(-100)).dim("COST_CENTER", "ADM0000001"),
            ],
        ),
    )
    .await
    .unwrap_err();
    assert!(rejection(err).contains("COST_CENTER is not allowed"));
}

#[sqlx::test(migrator = "erp_db::MIGRATOR")]
async fn contradicting_derivation_is_rejected(pool: PgPool) {
    seed(&pool).await;
    let err = engine::post(
        &pool,
        entry(
            "IFRS",
            "JE",
            vec![
                line("6301000000", dec!(100)).dim("COST_CENTER", "MKT0000010").dim("PROFIT_CENTER", "PC00000200"),
                line("2401000000", dec!(-100)),
            ],
        ),
    )
    .await
    .unwrap_err();
    assert!(rejection(err).contains("conflicts"));
}

#[sqlx::test(migrator = "erp_db::MIGRATOR")]
async fn unknown_and_role_mismatched_partners_are_rejected(pool: PgPool) {
    seed(&pool).await;
    let err = engine::post(
        &pool,
        entry(
            "IFRS",
            "PI",
            vec![
                line("6301000000", dec!(100)).dim("COST_CENTER", "ADM0000001"),
                line("2101000000", dec!(-100)).dim("SUPPLIER", "P00000004512"), // a customer, not a supplier
            ],
        ),
    )
    .await
    .unwrap_err();
    assert!(rejection(err).contains("does not have role SUPPLIER"));
}

#[sqlx::test(migrator = "erp_db::MIGRATOR")]
async fn closed_period_is_rejected(pool: PgPool) {
    seed(&pool).await;
    sqlx::query(
        "update period_ledger_status set status = 'CLOSED'
         where period_no = 3 and ledger_id = (select id from ledger where code = 'IFRS')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let err = engine::post(&pool, entry("IFRS", "JE", rent(dec!(100)))).await.unwrap_err();
    assert!(rejection(err).contains("closed"));
    // Extension ledger March is still open.
    engine::post(&pool, entry("ITGAAP", "JE", rent(dec!(100)))).await.unwrap();
}

#[sqlx::test(migrator = "erp_db::MIGRATOR")]
async fn extension_ledger_is_leading_plus_differences(pool: PgPool) {
    seed(&pool).await;
    engine::post(&pool, entry("IFRS", "JE", rent(dec!(100)))).await.unwrap();
    engine::post(&pool, entry("ITGAAP", "JE", rent(dec!(50)))).await.unwrap();

    let ifrs = reports::trial_balance(&pool, "IT0001", "IFRS", 2026, 1, 12).await.unwrap();
    let itgaap = reports::trial_balance(&pool, "IT0001", "ITGAAP", 2026, 1, 12).await.unwrap();
    let tax = reports::trial_balance(&pool, "IT0001", "TAX", 2026, 1, 12).await.unwrap();
    assert_eq!(balance(&ifrs, "6301000000"), dec!(100));
    assert_eq!(balance(&itgaap, "6301000000"), dec!(150));
    assert_eq!(balance(&tax, "6301000000"), dec!(100));
}

#[sqlx::test(migrator = "erp_db::MIGRATOR")]
async fn numbering_is_gapless_per_ledger(pool: PgPool) {
    seed(&pool).await;
    let a = engine::post(&pool, entry("IFRS", "JE", rent(dec!(1)))).await.unwrap();
    // A rejected entry does not consume a number.
    assert!(engine::post(&pool, entry("IFRS", "JE", vec![line("6301000000", dec!(1)), line("2401000000", dec!(-1))]))
        .await
        .is_err());
    let b = engine::post(&pool, entry("IFRS", "JE", rent(dec!(2)))).await.unwrap();
    let c = engine::post(&pool, entry("ITGAAP", "JE", rent(dec!(3)))).await.unwrap();
    assert_eq!((a.entry_number, b.entry_number, c.entry_number), (1, 2, 1));
}

#[sqlx::test(migrator = "erp_db::MIGRATOR")]
async fn idempotency_key_returns_the_original_posting(pool: PgPool) {
    seed(&pool).await;
    let mut e = entry("IFRS", "JE", rent(dec!(100)));
    e.idempotency_key = Some("import-42".into());
    let first = engine::post(&pool, e.clone()).await.unwrap();
    let second = engine::post(&pool, e).await.unwrap();
    assert!(!first.replayed);
    assert!(second.replayed);
    assert_eq!(first.id, second.id);
    let tb = reports::trial_balance(&pool, "IT0001", "IFRS", 2026, 1, 12).await.unwrap();
    assert_eq!(balance(&tb, "6301000000"), dec!(100));
}

#[sqlx::test(migrator = "erp_db::MIGRATOR")]
async fn reversal_mirrors_the_entry_and_links_both_ways(pool: PgPool) {
    seed(&pool).await;
    let orig = engine::post(&pool, entry("IFRS", "JE", rent(dec!(100)))).await.unwrap();
    let rev = engine::reverse(&pool, orig.id, date(4, 1), "ERROR", "test").await.unwrap();
    assert_eq!(rev.period_no, 4);

    let tb = reports::trial_balance(&pool, "IT0001", "IFRS", 2026, 1, 12).await.unwrap();
    assert_eq!(balance(&tb, "6301000000"), Decimal::ZERO);

    let o = reports::get_entry(&pool, orig.id).await.unwrap();
    let r = reports::get_entry(&pool, rev.id).await.unwrap();
    assert_eq!(o.header.reversed_by_entry_id, Some(rev.id));
    assert_eq!(r.header.reversal_of_entry_id, Some(orig.id));
    assert_eq!(r.lines[0].dimensions["COST_CENTER"], "ADM0000001", "dimensions are copied");
    assert_eq!(r.lines[0].dc, "C");

    let again = engine::reverse(&pool, orig.id, date(4, 1), "ERROR", "test").await.unwrap_err();
    assert!(rejection(again).contains("already reversed"));
}

#[sqlx::test(migrator = "erp_db::MIGRATOR")]
async fn database_refuses_tampering_and_unbalanced_inserts(pool: PgPool) {
    seed(&pool).await;
    engine::post(&pool, entry("IFRS", "JE", rent(dec!(100)))).await.unwrap();

    let err = sqlx::query("update journal_line set amount_local = 0").execute(&pool).await.unwrap_err();
    assert!(DbError::from(err).to_string().contains("immutable"));
    let err = sqlx::query("delete from journal_entry").execute(&pool).await.unwrap_err();
    assert!(DbError::from(err).to_string().contains("cannot be deleted"));

    // Bypass the engine entirely: the commit-time check still refuses it.
    let mut tx = pool.begin().await.unwrap();
    sqlx::raw_sql(
        "insert into journal_entry (entity_id, ledger_id, fiscal_year, period_no, entry_number, document_type,
             source_module, reason_code, document_date, posting_date, transaction_currency, rate_to_local,
             rate_to_group, created_by)
         select e.id, l.id, 2026, 3, 999, 'JE', 'GL', 'X', '2026-03-10', '2026-03-10', 'EUR', 1, 1, 'x'
         from entity e, ledger l where e.code = 'IT0001' and l.code = 'IFRS';
         insert into journal_line (entry_id, line_no, entity_id, ledger_id, fiscal_year, period_no, posting_date,
             account_id, amount_tx, currency_tx, amount_local, amount_group)
         select j.id, 1, j.entity_id, j.ledger_id, 2026, 3, '2026-03-10', a.id, 100, 'EUR', 100, 100
         from journal_entry j, account a where j.entry_number = 999 and a.code = '6301000000';",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let err = tx.commit().await.unwrap_err();
    assert!(DbError::from(err).to_string().contains("at least 2 required"));
}

#[sqlx::test(migrator = "erp_db::MIGRATOR")]
async fn payment_gets_cash_flow_category_from_offset(pool: PgPool) {
    seed(&pool).await;
    engine::post(
        &pool,
        entry(
            "IFRS",
            "PI",
            vec![
                line("6210100000", dec!(1000)).dim("COST_CENTER", "MKT0000010"),
                line("1501000000", dec!(220)).tax("V22"),
                line("2101000000", dec!(-1220)).dim("SUPPLIER", "P00000000123"),
            ],
        ),
    )
    .await
    .unwrap();
    let mut pay = entry(
        "IFRS",
        "PY",
        vec![
            line("2101000000", dec!(1220)).dim("SUPPLIER", "P00000000123"),
            line("1102010000", dec!(-1220)).dim("HOUSE_BANK", "BNK0000001"),
        ],
    );
    pay.posting_date = date(3, 31);
    engine::post(&pool, pay).await.unwrap();

    let cf = reports::cash_flow(&pool, "IT0001", "IFRS", 2026, 1, 12).await.unwrap();
    assert_eq!(cf.len(), 1);
    assert_eq!(cf[0].category_code.as_deref(), Some("OPR020"));
    assert_eq!(cf[0].amount, dec!(-1220));

    let s = reports::statement_summary(&pool, "IT0001", "IFRS", 2026, 12).await.unwrap();
    assert_eq!(s.expenses, dec!(1000));
    assert_eq!(s.net_income, dec!(-1000));
    assert!(s.balanced, "{s:?}");
}

#[sqlx::test(migrator = "erp_db::MIGRATOR")]
async fn joint_venture_lines_resolve_arrangement_and_equity_group(pool: PgPool) {
    seed(&pool).await;
    let err = engine::post(
        &pool,
        entry(
            "IFRS",
            "JE",
            vec![line("6501000000", dec!(100000)).dim("COST_CENTER", "OPS0000001"), line("2401000000", dec!(-100000))],
        ),
    )
    .await
    .unwrap_err();
    assert!(rejection(err).contains("requires JOINT_ARRANGEMENT"));

    let posted = engine::post(
        &pool,
        entry(
            "IFRS",
            "JE",
            vec![
                line("6501000000", dec!(100000))
                    .dim("COST_CENTER", "OPS0000001")
                    .dim("JOINT_ARRANGEMENT", "JV00000012")
                    .dim("EQUITY_GROUP", "EG0001")
                    .dim("RECOVERABILITY", "BL")
                    .dim("AFE", "AFE-2026-00031")
                    .dim("FIELD_WELL", "FLD0003-WL0021"),
                line("2401000000", dec!(-100000)),
            ],
        ),
    )
    .await
    .unwrap();
    let d = reports::get_entry(&pool, posted.id).await.unwrap();
    let dims = &d.lines[0].dimensions;
    assert_eq!(dims["JOINT_ARRANGEMENT"], "JV00000012");
    assert_eq!(dims["EQUITY_GROUP"], "EG0001");
    assert_eq!(dims["RECOVERABILITY"], "BL");
    assert_eq!(dims["SEGMENT"], "SEGEN1");
}

#[sqlx::test(migrator = "erp_db::MIGRATOR")]
async fn flexible_tags_share_one_dimension_set(pool: PgPool) {
    seed(&pool).await;
    sqlx::raw_sql(
        "insert into dimension_type (code, name, source) values ('CAMPAIGN', 'Marketing campaign', 'TAG');
         insert into dimension_value (dimension_type_id, code, name, valid_from)
         select id, 'BF26', 'Black Friday 2026', '2020-01-01' from dimension_type where code = 'CAMPAIGN';",
    )
    .execute(&pool)
    .await
    .unwrap();
    for _ in 0..2 {
        engine::post(
            &pool,
            entry(
                "IFRS",
                "JE",
                vec![
                    line("6210100000", dec!(10)).dim("COST_CENTER", "MKT0000010").dim("CAMPAIGN", "BF26"),
                    line("2401000000", dec!(-10)),
                ],
            ),
        )
        .await
        .unwrap();
    }
    let (sets, tagged): (i64, i64) = sqlx::query_as(
        "select (select count(*) from dimension_set), (select count(*) from journal_line where dimension_set_id is not null)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((sets, tagged), (1, 2));
}
