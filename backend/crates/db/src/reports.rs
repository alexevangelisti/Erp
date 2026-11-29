//! Real-time reporting straight from the journal (design D5).
//! No batch job: every posted entry is visible to the next query.

use std::collections::HashMap;

use chrono::{DateTime, NaiveDate, Utc};
use rust_decimal::Decimal;
use serde::Serialize;
use serde_json::Value;
use sqlx::{FromRow, PgPool};

use crate::DbError;

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct TrialBalanceRow {
    pub account_code: String,
    pub account_name: String,
    pub account_type: String,
    pub debit: Decimal,
    pub credit: Decimal,
    pub balance: Decimal,
}

/// Trial balance in local currency for a reporting ledger (extension ledgers
/// include the leading ledger) over a range of periods.
pub async fn trial_balance(
    pool: &PgPool,
    entity: &str,
    ledger: &str,
    fiscal_year: i32,
    period_from: i16,
    period_to: i16,
) -> Result<Vec<TrialBalanceRow>, DbError> {
    Ok(sqlx::query_as(
        "select a.code as account_code, a.name as account_name, a.account_type::text as account_type,
                sum(pb.debit_local) as debit, sum(pb.credit_local) as credit, sum(pb.balance_local) as balance
         from period_balance pb
         join account a on a.id = pb.account_id
         join entity e on e.id = pb.entity_id
         join ledger l on l.id = pb.ledger_id
         where e.code = $1 and l.code = $2 and pb.fiscal_year = $3 and pb.period_no between $4 and $5
         group by a.code, a.name, a.account_type
         order by a.code",
    )
    .bind(entity)
    .bind(ledger)
    .bind(fiscal_year)
    .bind(period_from)
    .bind(period_to)
    .fetch_all(pool)
    .await?)
}

/// Headline P&L and balance sheet, year to date up to `period_to`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct StatementSummary {
    pub revenue: Decimal,
    pub expenses: Decimal,
    pub net_income: Decimal,
    pub assets: Decimal,
    pub liabilities: Decimal,
    pub equity: Decimal,
    /// assets = liabilities + equity + current-year result
    pub balanced: bool,
}

pub async fn statement_summary(
    pool: &PgPool,
    entity: &str,
    ledger: &str,
    fiscal_year: i32,
    period_to: i16,
) -> Result<StatementSummary, DbError> {
    let rows = trial_balance(pool, entity, ledger, fiscal_year, 1, period_to).await?;
    Ok(summarize(&rows))
}

pub fn summarize(rows: &[TrialBalanceRow]) -> StatementSummary {
    // normalize() also turns "-0" into "0" for display.
    let sum = |t: &str| rows.iter().filter(|r| r.account_type == t).map(|r| r.balance).sum::<Decimal>();
    let credit = |t: &str| (-sum(t)).normalize();
    let revenue = credit("REVENUE");
    let expenses = sum("EXPENSE").normalize();
    let net_income = (revenue - expenses).normalize();
    let assets = sum("ASSET").normalize();
    let liabilities = credit("LIABILITY");
    let equity = credit("EQUITY");
    StatementSummary {
        revenue,
        expenses,
        net_income,
        assets,
        liabilities,
        equity,
        balanced: assets == liabilities + equity + net_income,
    }
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct CashFlowRow {
    pub section: Option<String>,
    pub category_code: Option<String>,
    pub category_name: Option<String>,
    pub amount: Decimal,
}

/// Direct-method cash flow: movements on cash accounts by cash-flow category.
/// Rows with no category are reported as unclassified (section = null).
pub async fn cash_flow(
    pool: &PgPool,
    entity: &str,
    ledger: &str,
    fiscal_year: i32,
    period_from: i16,
    period_to: i16,
) -> Result<Vec<CashFlowRow>, DbError> {
    Ok(sqlx::query_as(
        "select cf.section::text as section, cf.code as category_code, cf.name as category_name,
                sum(ll.amount_local) as amount
         from ledger_line ll
         join account a on a.id = ll.account_id and a.is_cash
         join entity e on e.id = ll.entity_id
         join ledger l on l.id = ll.reporting_ledger_id
         left join cash_flow_category cf on cf.id = ll.cf_category_id
         where e.code = $1 and l.code = $2 and ll.fiscal_year = $3 and ll.period_no between $4 and $5
         group by cf.section, cf.code, cf.name, cf.sort_order
         order by cf.section nulls last, cf.sort_order",
    )
    .bind(entity)
    .bind(ledger)
    .bind(fiscal_year)
    .bind(period_from)
    .bind(period_to)
    .fetch_all(pool)
    .await?)
}

#[derive(Debug, Clone, Serialize, FromRow)]
pub struct EntrySummary {
    pub id: i64,
    pub entity: String,
    pub ledger: String,
    pub fiscal_year: i32,
    pub period_no: i16,
    pub entry_number: i64,
    pub document_type: String,
    pub document_date: NaiveDate,
    pub posting_date: NaiveDate,
    pub header_text: Option<String>,
    pub reason_code: Option<String>,
    pub total_debit: Decimal,
    pub currency: String,
    pub reversal_of_entry_id: Option<i64>,
    pub reversed_by_entry_id: Option<i64>,
    pub created_by: String,
    pub posted_at: DateTime<Utc>,
}

const ENTRY_SUMMARY_SQL: &str = "
    select j.id, e.code as entity, l.code as ledger, j.fiscal_year, j.period_no, j.entry_number,
           j.document_type, j.document_date, j.posting_date, j.header_text, j.reason_code,
           coalesce((select sum(amount_local) from journal_line jl
                     where jl.entry_id = j.id and jl.posting_date = j.posting_date and jl.amount_local > 0), 0)
               as total_debit,
           e.local_currency::text as currency, j.reversal_of_entry_id, j.reversed_by_entry_id,
           j.created_by, j.posted_at
    from journal_entry j join entity e on e.id = j.entity_id join ledger l on l.id = j.ledger_id";

pub async fn list_entries(
    pool: &PgPool,
    entity: &str,
    ledger: Option<&str>,
    limit: i64,
) -> Result<Vec<EntrySummary>, DbError> {
    Ok(sqlx::query_as(&format!(
        "{ENTRY_SUMMARY_SQL} where e.code = $1 and ($2::text is null or l.code = $2)
         order by j.posted_at desc, j.id desc limit $3"
    ))
    .bind(entity)
    .bind(ledger)
    .bind(limit.clamp(1, 500))
    .fetch_all(pool)
    .await?)
}

#[derive(Debug, Clone, Serialize)]
pub struct EntryLine {
    pub line_no: i32,
    pub account_code: String,
    pub account_name: String,
    pub dc: String,
    pub amount_tx: Decimal,
    pub currency_tx: String,
    pub amount_local: Decimal,
    pub amount_group: Decimal,
    pub tax_code: Option<String>,
    pub line_text: Option<String>,
    /// Dimension type -> value code, only for dimensions present on the line.
    pub dimensions: HashMap<String, String>,
    /// Which dimensions were derived or propagated by the engine, and from what.
    pub derivation_trace: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct EntryDetail {
    #[serde(flatten)]
    pub header: EntrySummary,
    pub lines: Vec<EntryLine>,
}

pub async fn get_entry(pool: &PgPool, id: i64) -> Result<EntryDetail, DbError> {
    let header: EntrySummary = sqlx::query_as(&format!("{ENTRY_SUMMARY_SQL} where j.id = $1"))
        .bind(id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| DbError::NotFound(format!("journal entry {id}")))?;

    #[derive(FromRow)]
    struct Raw {
        line_no: i32,
        account_code: String,
        account_name: String,
        row: Value,
    }
    let raw: Vec<Raw> = sqlx::query_as(
        "select jl.line_no, a.code as account_code, a.name as account_name, to_jsonb(jl) as row
         from journal_line jl join account a on a.id = jl.account_id
         where jl.entry_id = $1 and jl.posting_date = $2 order by jl.line_no",
    )
    .bind(id)
    .bind(header.posting_date)
    .fetch_all(pool)
    .await?;

    // Translate dimension IDs back to codes, one query per value source.
    let types: Vec<(String, String, String)> =
        sqlx::query_as("select code, source::text, line_column from dimension_type where line_column is not null")
            .fetch_all(pool)
            .await?;
    let lookup = |sql: &'static str| async move {
        let rows: Vec<(i64, String)> = sqlx::query_as(sql).fetch_all(pool).await?;
        Ok::<_, DbError>(rows.into_iter().collect::<HashMap<_, _>>())
    };
    let values = lookup("select id, code from dimension_value").await?;
    let partners = lookup("select id, code from business_partner").await?;
    let entities = lookup("select id, code from entity").await?;
    let jvs = lookup("select id, code from joint_arrangement").await?;
    let groups = lookup("select id, code from equity_group").await?;
    let cfs = lookup("select id, code from cash_flow_category").await?;

    let dec = |v: &Value, k: &str| -> Decimal {
        v.get(k)
            .and_then(|x| x.as_str().map(str::to_owned).or_else(|| x.as_f64().map(|f| f.to_string())))
            .and_then(|s| s.parse().ok())
            .unwrap_or_default()
    };
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);

    let lines = raw
        .into_iter()
        .map(|r| {
            let mut dimensions = HashMap::new();
            for (code, source, column) in &types {
                let Some(v) = r.row.get(column).filter(|v| !v.is_null()) else { continue };
                let resolved = match source.as_str() {
                    "CODE" | "COUNTRY" => v.as_str().map(str::to_owned),
                    _ => {
                        let id = v.as_i64().unwrap_or_default();
                        match source.as_str() {
                            "PARTNER" => partners.get(&id),
                            "ENTITY" => entities.get(&id),
                            "JV" => jvs.get(&id),
                            "EQUITY_GROUP" => groups.get(&id),
                            "CASH_FLOW" => cfs.get(&id),
                            _ => values.get(&id),
                        }
                        .cloned()
                    }
                };
                if let Some(c) = resolved {
                    dimensions.insert(code.clone(), c);
                }
            }
            EntryLine {
                line_no: r.line_no,
                account_code: r.account_code,
                account_name: r.account_name,
                dc: text(&r.row, "dc").unwrap_or_default(),
                amount_tx: dec(&r.row, "amount_tx"),
                currency_tx: text(&r.row, "currency_tx").unwrap_or_default(),
                amount_local: dec(&r.row, "amount_local"),
                amount_group: dec(&r.row, "amount_group"),
                tax_code: text(&r.row, "tax_code"),
                line_text: text(&r.row, "line_text"),
                derivation_trace: r.row.get("derivation_trace").filter(|v| !v.is_null()).cloned(),
                dimensions,
            }
        })
        .collect();

    Ok(EntryDetail { header, lines })
}
