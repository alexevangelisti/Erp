//! Posting engine (design D2, 5.5). Every journal write goes through here:
//!
//! 1. domain validation (balance, conversion, signs)
//! 2. resolve entity, ledger, document type, fiscal period and its status
//! 3. account controls (posting/blocked/validity, control accounts, currency, tax, IC)
//! 4. resolve dimension codes to IDs
//! 5. derive dimensions from master data, propagate the profit center, set cash-flow category
//! 6. enforce dimension rules (narrowest account range wins)
//! 7. gapless entry number, insert header + all lines in one statement
//!
//! The database re-checks balance, period and immutability at commit, so a
//! bug here cannot corrupt the books.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use chrono::NaiveDate;
use erp_domain::codes::CurrencyCode;
use erp_domain::journal::{CurrencyContext, EntryDraft, ValidatedEntry};
use erp_domain::PostingError;
use serde::Serialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use sqlx::{FromRow, PgPool, Postgres, Transaction};

use crate::DbError;

pub const POSTING_RULE_VERSION: &str = "2026.1";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PostedEntry {
    pub id: i64,
    pub entity: String,
    pub ledger: String,
    pub fiscal_year: i32,
    pub period_no: i16,
    pub entry_number: i64,
    /// True when an earlier posting with the same idempotency key was returned.
    pub replayed: bool,
}

// ---------------------------------------------------------------------------
// Rows loaded from the database
// ---------------------------------------------------------------------------

#[derive(FromRow)]
struct EntityRow {
    id: i64,
    local_currency: String,
    local_minor: i16,
}

#[derive(FromRow)]
struct GroupRow {
    group_currency: String,
    group_minor: i16,
    operational_chart_id: Option<i64>,
}

#[derive(FromRow)]
struct DocTypeRow {
    source_module: String,
    reason_required: bool,
}

#[derive(FromRow, Clone)]
struct AccountRow {
    id: i64,
    code: String,
    is_posting: bool,
    is_blocked: bool,
    control_source: Option<String>,
    fixed_currency: Option<String>,
    tax_rule: String,
    ic_partner_required: bool,
    is_cash: bool,
    cf_category_id: Option<i64>,
    valid_from: NaiveDate,
    valid_to: Option<NaiveDate>,
    active_for_entity: bool,
    blocked_for_entity: bool,
}

#[derive(FromRow, Clone)]
struct DimTypeRow {
    id: i64,
    code: String,
    source: String,
    partner_role: Option<String>,
    line_column: Option<String>,
    value_pattern: String,
}

#[derive(FromRow)]
struct RuleRow {
    from_code: String,
    to_code: String,
    dimension: String,
    rule: String,
}

/// A dimension value resolved to what goes on the line.
#[derive(Debug, Clone)]
enum Resolved {
    Id { id: i64, attributes: Value },
    Text(String),
}

impl Resolved {
    fn attributes(&self) -> Option<&Value> {
        match self {
            Resolved::Id { attributes, .. } => Some(attributes),
            Resolved::Text(_) => None,
        }
    }
    fn json(&self) -> Value {
        match self {
            Resolved::Id { id, .. } => json!(id),
            Resolved::Text(t) => json!(t),
        }
    }
}

/// Where a line's dimension value came from, for the derivation trace.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "source", rename_all = "snake_case")]
enum Origin {
    Entered,
    Derived { from: String, value: String },
    Propagated,
    CashFlowOffset,
}

#[derive(Debug, Clone)]
struct LineDims {
    values: BTreeMap<String, (String, Resolved, Origin)>, // type code -> (value code, resolved, origin)
    tags: BTreeMap<String, (String, i64)>,                // tag type -> (value code, dimension_value id)
}

/// Attribute-driven derivations: (source dimension, attribute key, target dimension).
const DERIVATIONS: &[(&str, &str, &str)] = &[
    ("COST_CENTER", "profit_center", "PROFIT_CENTER"),
    ("COST_CENTER", "functional_area", "FUNCTIONAL_AREA"),
    ("ITEM", "item_category", "ITEM_CATEGORY"),
    ("ITEM", "profit_center", "PROFIT_CENTER"),
    ("PROFIT_CENTER", "segment", "SEGMENT"),
    ("PROFIT_CENTER", "business_unit", "BUSINESS_UNIT"),
    ("CUSTOMER", "customer_group", "CUSTOMER_GROUP"),
    ("SUPPLIER", "supplier_group", "SUPPLIER_GROUP"),
];

/// Dimensions that travel with the profit center when it is propagated.
const PROPAGATED: &[&str] = &["PROFIT_CENTER", "SEGMENT", "BUSINESS_UNIT"];

// ---------------------------------------------------------------------------
// Context shared by one posting
// ---------------------------------------------------------------------------

struct Ctx {
    entity_id: i64,
    posting_date: NaiveDate,
    dim_types: HashMap<String, DimTypeRow>,
    cache: HashMap<(String, String), Resolved>,
}

impl Ctx {
    async fn resolve(
        &mut self,
        tx: &mut Transaction<'_, Postgres>,
        line: usize,
        dim: &str,
        code: &str,
        jv_on_line: Option<&str>,
    ) -> Result<Resolved, DbError> {
        let key = (dim.to_owned(), format!("{code}|{}", jv_on_line.unwrap_or("")));
        if let Some(r) = self.cache.get(&key) {
            return Ok(r.clone());
        }
        let t = self
            .dim_types
            .get(dim)
            .cloned()
            .ok_or_else(|| PostingError::line(line, format!("unknown dimension type {dim}")))?;
        let not_found = || PostingError::line(line, format!("{} '{code}' not found", t.code));
        let pattern_ok: bool =
            sqlx::query_scalar("select $1 ~ $2").bind(code).bind(&t.value_pattern).fetch_one(&mut **tx).await?;
        if !pattern_ok {
            return Err(PostingError::line(
                line,
                format!("{} code '{code}' does not match mask {}", t.code, t.value_pattern),
            )
            .into());
        }

        let resolved = match t.source.as_str() {
            "VALUE" | "TAG" => {
                let row: Option<(i64, Value, bool, NaiveDate, Option<NaiveDate>)> = sqlx::query_as(
                    "select id, attributes, is_blocked, valid_from, valid_to from dimension_value
                     where dimension_type_id = $1 and code = $2",
                )
                .bind(t.id)
                .bind(code)
                .fetch_optional(&mut **tx)
                .await?;
                let (id, attributes, blocked, from, to) = row.ok_or_else(not_found)?;
                check_valid(line, &t.code, code, blocked, from, to, self.posting_date)?;
                Resolved::Id { id, attributes }
            }
            "PARTNER" => {
                let row: Option<(i64, Value, bool, NaiveDate, Option<NaiveDate>, bool)> = sqlx::query_as(
                    "select p.id, p.attributes, p.is_blocked, p.valid_from, p.valid_to,
                            exists (select 1 from business_partner_role r
                                    where r.partner_id = p.id and r.role::text = $2)
                     from business_partner p where p.code = $1",
                )
                .bind(code)
                .bind(t.partner_role.as_deref().unwrap_or(""))
                .fetch_optional(&mut **tx)
                .await?;
                let (id, attributes, blocked, from, to, has_role) = row.ok_or_else(not_found)?;
                check_valid(line, &t.code, code, blocked, from, to, self.posting_date)?;
                if !has_role {
                    return Err(PostingError::line(
                        line,
                        format!("partner {code} does not have role {}", t.partner_role.as_deref().unwrap_or("?")),
                    )
                    .into());
                }
                Resolved::Id { id, attributes }
            }
            "ENTITY" => {
                let id: Option<i64> = sqlx::query_scalar("select id from entity where code = $1")
                    .bind(code)
                    .fetch_optional(&mut **tx)
                    .await?;
                let id = id.ok_or_else(not_found)?;
                if id == self.entity_id {
                    return Err(PostingError::line(line, "trading partner cannot be the posting entity").into());
                }
                Resolved::Id { id, attributes: Value::Null }
            }
            "JV" => {
                let id: Option<i64> =
                    sqlx::query_scalar("select id from joint_arrangement where code = $1 and entity_id = $2")
                        .bind(code)
                        .bind(self.entity_id)
                        .fetch_optional(&mut **tx)
                        .await?;
                Resolved::Id { id: id.ok_or_else(not_found)?, attributes: Value::Null }
            }
            "EQUITY_GROUP" => {
                let jv = jv_on_line
                    .ok_or_else(|| PostingError::line(line, "EQUITY_GROUP needs JOINT_ARRANGEMENT on the same line"))?;
                let id: Option<i64> = sqlx::query_scalar(
                    "select g.id from equity_group g join joint_arrangement j on j.id = g.arrangement_id
                     where j.code = $1 and g.code = $2",
                )
                .bind(jv)
                .bind(code)
                .fetch_optional(&mut **tx)
                .await?;
                Resolved::Id { id: id.ok_or_else(not_found)?, attributes: Value::Null }
            }
            "CASH_FLOW" => {
                let id: Option<i64> = sqlx::query_scalar("select id from cash_flow_category where code = $1")
                    .bind(code)
                    .fetch_optional(&mut **tx)
                    .await?;
                Resolved::Id { id: id.ok_or_else(not_found)?, attributes: Value::Null }
            }
            "CODE" | "COUNTRY" => Resolved::Text(code.to_owned()),
            other => return Err(PostingError::line(line, format!("unsupported dimension source {other}")).into()),
        };
        self.cache.insert(key, resolved.clone());
        Ok(resolved)
    }
}

fn check_valid(
    line: usize,
    dim: &str,
    code: &str,
    blocked: bool,
    from: NaiveDate,
    to: Option<NaiveDate>,
    on: NaiveDate,
) -> Result<(), PostingError> {
    if blocked {
        return Err(PostingError::line(line, format!("{dim} '{code}' is blocked")));
    }
    if on < from || to.is_some_and(|t| on > t) {
        return Err(PostingError::line(line, format!("{dim} '{code}' is not valid on {on}")));
    }
    Ok(())
}

/// Modules allowed to post to a control account. Payments clear AR/AP open items.
fn control_modules(control_source: &str) -> &'static [&'static str] {
    match control_source {
        "AR" => &["AR", "PAY"],
        "AP" => &["AP", "PAY"],
        "FA" => &["FA"],
        "INV" => &["INV"],
        "PAY" => &["PAY"],
        "JV" => &["JV"],
        _ => &[],
    }
}

/// Narrowest matching range wins for each dimension.
fn rules_for(account_code: &str, rules: &[RuleRow]) -> HashMap<String, String> {
    let mut best: HashMap<String, (u128, String)> = HashMap::new();
    for r in rules {
        if r.from_code.len() != account_code.len() || r.to_code.len() != account_code.len() {
            continue;
        }
        if account_code < r.from_code.as_str() || account_code > r.to_code.as_str() {
            continue;
        }
        let width = r.to_code.parse::<u128>().unwrap_or(u128::MAX) - r.from_code.parse::<u128>().unwrap_or(0);
        match best.get(&r.dimension) {
            Some((w, _)) if *w <= width => {}
            _ => {
                best.insert(r.dimension.clone(), (width, r.rule.clone()));
            }
        }
    }
    best.into_iter().map(|(k, (_, v))| (k, v)).collect()
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// Post a journal entry. Returns the posted entry, or the earlier one when the
/// idempotency key was already used.
pub async fn post(pool: &PgPool, draft: EntryDraft) -> Result<PostedEntry, DbError> {
    let mut tx = pool.begin().await?;

    if let Some(key) = &draft.idempotency_key {
        if let Some(existing) = find_by_idempotency_key(&mut tx, key).await? {
            return Ok(existing);
        }
    }

    let entity: EntityRow = sqlx::query_as(
        "select e.id, e.local_currency::text as local_currency, c.minor_units as local_minor
         from entity e join currency c on c.code = e.local_currency where e.code = $1",
    )
    .bind(draft.entity.as_str())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| PostingError::NotFound { kind: "entity", code: draft.entity.to_string() })?;

    let group: GroupRow = sqlx::query_as(
        "select g.group_currency::text as group_currency, c.minor_units as group_minor, g.operational_chart_id
         from group_config g join currency c on c.code = g.group_currency",
    )
    .fetch_one(&mut *tx)
    .await?;
    let chart_id =
        group.operational_chart_id.ok_or_else(|| PostingError::Entry("no operational chart configured".into()))?;

    let ledger_id: i64 = sqlx::query_scalar("select id from ledger where code = $1")
        .bind(draft.ledger.as_str())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| PostingError::NotFound { kind: "ledger", code: draft.ledger.to_string() })?;

    let doc: DocTypeRow = sqlx::query_as(
        "select source_module::text as source_module, reason_required from document_type where code = $1",
    )
    .bind(draft.document_type.as_str())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| PostingError::NotFound { kind: "document type", code: draft.document_type.to_string() })?;

    if doc.reason_required && draft.reason_code.is_none() {
        return Err(PostingError::Entry(format!("document type {} requires a reason code", draft.document_type)).into());
    }

    // Currencies used must exist.
    let mut currencies: BTreeSet<String> = BTreeSet::from([draft.currency.to_string()]);
    currencies.extend(draft.lines.iter().filter_map(|l| l.currency.as_ref().map(|c| c.to_string())));
    let known: Vec<String> = sqlx::query_scalar("select code::text from currency where code = any($1)")
        .bind(currencies.iter().cloned().collect::<Vec<_>>())
        .fetch_all(&mut *tx)
        .await?;
    if let Some(missing) = currencies.iter().find(|c| !known.contains(c)) {
        return Err(PostingError::NotFound { kind: "currency", code: missing.clone() }.into());
    }

    let ctx = CurrencyContext {
        local: CurrencyCode::new(entity.local_currency.clone())?,
        group: CurrencyCode::new(group.group_currency.clone())?,
        local_minor_units: entity.local_minor as u32,
        group_minor_units: group.group_minor as u32,
    };
    let validated = draft.validate(&ctx)?;
    let header = validated.header();

    let (fiscal_year, period_no) =
        find_period(&mut tx, entity.id, ledger_id, header.posting_date, header.special_period, header.ledger.as_str())
            .await?;

    // Accounts
    let codes: Vec<String> = validated.lines().iter().map(|l| l.draft().account.to_string()).collect();
    let accounts: Vec<AccountRow> = sqlx::query_as(
        "select a.id, a.code, a.is_posting, a.is_blocked, a.control_source::text as control_source,
                a.fixed_currency::text as fixed_currency, a.tax_rule::text as tax_rule,
                a.ic_partner_required, a.is_cash, a.cf_category_id, a.valid_from, a.valid_to,
                (ea.account_id is not null) as active_for_entity,
                coalesce(ea.is_blocked, false) as blocked_for_entity
         from account a
         left join entity_account ea on ea.account_id = a.id and ea.entity_id = $2
         where a.chart_id = $1 and a.code = any($3)",
    )
    .bind(chart_id)
    .bind(entity.id)
    .bind(&codes)
    .fetch_all(&mut *tx)
    .await?;
    let accounts: HashMap<String, AccountRow> = accounts.into_iter().map(|a| (a.code.clone(), a)).collect();

    let dim_types: Vec<DimTypeRow> = sqlx::query_as(
        "select id, code, source::text as source, partner_role::text as partner_role, line_column, value_pattern
         from dimension_type",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut c = Ctx {
        entity_id: entity.id,
        posting_date: header.posting_date,
        dim_types: dim_types.into_iter().map(|t| (t.code.clone(), t)).collect(),
        cache: HashMap::new(),
    };

    let rules: Vec<RuleRow> = sqlx::query_as(
        "select r.from_code, r.to_code, t.code as dimension, r.rule::text as rule
         from account_dimension_rule r join dimension_type t on t.id = r.dimension_type_id
         where r.chart_id = $1",
    )
    .bind(chart_id)
    .fetch_all(&mut *tx)
    .await?;

    // Step 3 + 4: account controls and dimension resolution
    let mut line_accounts = Vec::new();
    let mut line_dims = Vec::new();
    let mut line_rules = Vec::new();
    for (idx, line) in validated.lines().iter().enumerate() {
        let no = idx + 1;
        let code = line.draft().account.as_str();
        let a = accounts
            .get(code)
            .cloned()
            .ok_or_else(|| PostingError::line(no, format!("account {code} not found in the operational chart")))?;
        check_account(
            no,
            &a,
            header.posting_date,
            &doc.source_module,
            line.currency().as_str(),
            line.draft().tax_code.is_some(),
        )?;

        let jv =
            line.draft().dimensions.iter().find(|(k, _)| k.as_str() == "JOINT_ARRANGEMENT").map(|(_, v)| v.to_string());
        let mut dims = LineDims { values: BTreeMap::new(), tags: BTreeMap::new() };
        for (dim, value) in &line.draft().dimensions {
            let resolved = c.resolve(&mut tx, no, dim.as_str(), value.as_str(), jv.as_deref()).await?;
            let is_tag = c.dim_types.get(dim.as_str()).is_some_and(|t| t.source == "TAG");
            if is_tag {
                if let Resolved::Id { id, .. } = resolved {
                    dims.tags.insert(dim.to_string(), (value.to_string(), id));
                }
            } else {
                dims.values.insert(dim.to_string(), (value.to_string(), resolved, Origin::Entered));
            }
        }
        if a.ic_partner_required && !dims.values.contains_key("TRADING_PARTNER") {
            return Err(PostingError::line(no, format!("account {code} requires a trading partner")).into());
        }
        line_rules.push(rules_for(code, &rules));
        line_accounts.push(a);
        line_dims.push(dims);
    }

    // Step 5: derivation, propagation, cash flow
    for (idx, dims) in line_dims.iter_mut().enumerate() {
        derive(&mut c, &mut tx, idx + 1, dims, &line_rules[idx]).await?;
    }
    propagate_profit_center(&mut c, &mut tx, &mut line_dims, &line_rules).await?;
    assign_cash_flow(&mut tx, &line_accounts, &mut line_dims).await?;

    // Step 6: rules
    for (idx, dims) in line_dims.iter().enumerate() {
        for (dim, rule) in &line_rules[idx] {
            let present = dims.values.contains_key(dim) || dims.tags.contains_key(dim);
            match rule.as_str() {
                "REQUIRED" if !present => {
                    return Err(PostingError::line(
                        idx + 1,
                        format!("account {} requires {dim}", line_accounts[idx].code),
                    )
                    .into())
                }
                "FORBIDDEN" if present => {
                    return Err(PostingError::line(
                        idx + 1,
                        format!("{dim} is not allowed on account {}", line_accounts[idx].code),
                    )
                    .into())
                }
                _ => {}
            }
        }
    }

    // Step 7: number and insert
    let entry_number: i64 = sqlx::query_scalar("select next_entry_number($1, $2, $3)")
        .bind(entity.id)
        .bind(ledger_id)
        .bind(fiscal_year)
        .fetch_one(&mut *tx)
        .await?;

    let entry_id: i64 = sqlx::query_scalar(
        "insert into journal_entry (entity_id, ledger_id, fiscal_year, period_no, entry_number, document_type,
             source_module, reason_code, document_date, posting_date, vat_date, external_reference,
             idempotency_key, transaction_currency, rate_to_local, rate_to_group, header_text, created_by,
             posting_rule_version)
         values ($1, $2, $3, $4, $5, $6, cast($7 as source_module), $8, $9, $10, $11, $12, $13, $14, $15, $16,
                 $17, $18, $19)
         returning id",
    )
    .bind(entity.id)
    .bind(ledger_id)
    .bind(fiscal_year)
    .bind(period_no)
    .bind(entry_number)
    .bind(header.document_type.as_str())
    .bind(&doc.source_module)
    .bind(&header.reason_code)
    .bind(header.document_date)
    .bind(header.posting_date)
    .bind(header.vat_date)
    .bind(&header.external_reference)
    .bind(&header.idempotency_key)
    .bind(header.currency.as_str())
    .bind(header.rate_to_local)
    .bind(header.rate_to_group)
    .bind(&header.header_text)
    .bind(&header.created_by)
    .bind(POSTING_RULE_VERSION)
    .fetch_one(&mut *tx)
    .await?;

    let mut rows = Vec::new();
    for (idx, line) in validated.lines().iter().enumerate() {
        let set_id = dimension_set(&mut tx, &line_dims[idx]).await?;
        rows.push(line_json(
            entry_id,
            idx,
            &validated,
            entity.id,
            ledger_id,
            fiscal_year,
            period_no,
            &line_accounts[idx],
            &line_dims[idx],
            &c.dim_types,
            set_id,
            line.rounding_adjusted(),
        ));
    }
    insert_lines(&mut tx, &c.dim_types, Value::Array(rows)).await?;

    tx.commit().await?;

    Ok(PostedEntry {
        id: entry_id,
        entity: header.entity.to_string(),
        ledger: header.ledger.to_string(),
        fiscal_year,
        period_no,
        entry_number,
        replayed: false,
    })
}

/// Reverse a posted entry with a mirror entry (append-only correction, D5).
pub async fn reverse(
    pool: &PgPool,
    entry_id: i64,
    posting_date: NaiveDate,
    reason_code: &str,
    created_by: &str,
) -> Result<PostedEntry, DbError> {
    if reason_code.trim().is_empty() {
        return Err(PostingError::Entry("a reversal requires a reason code".into()).into());
    }
    let mut tx = pool.begin().await?;

    #[derive(FromRow)]
    struct Orig {
        entity_id: i64,
        entity_code: String,
        ledger_id: i64,
        ledger_code: String,
        posting_date: NaiveDate,
        transaction_currency: String,
        rate_to_local: rust_decimal::Decimal,
        rate_to_group: rust_decimal::Decimal,
        reversed_by_entry_id: Option<i64>,
        reversal_of_entry_id: Option<i64>,
        entry_number: i64,
    }
    let orig: Orig = sqlx::query_as(
        "select j.entity_id, e.code as entity_code, j.ledger_id, l.code as ledger_code, j.posting_date,
                j.transaction_currency::text as transaction_currency, j.rate_to_local, j.rate_to_group,
                j.reversed_by_entry_id, j.reversal_of_entry_id, j.entry_number
         from journal_entry j join entity e on e.id = j.entity_id join ledger l on l.id = j.ledger_id
         where j.id = $1 for update of j",
    )
    .bind(entry_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| DbError::NotFound(format!("journal entry {entry_id}")))?;

    if orig.reversed_by_entry_id.is_some() {
        return Err(PostingError::Entry(format!("entry {} is already reversed", orig.entry_number)).into());
    }
    if orig.reversal_of_entry_id.is_some() {
        return Err(PostingError::Entry("a reversal cannot itself be reversed; post a new entry".into()).into());
    }

    let (fiscal_year, period_no) =
        find_period(&mut tx, orig.entity_id, orig.ledger_id, posting_date, None, &orig.ledger_code).await?;

    let entry_number: i64 = sqlx::query_scalar("select next_entry_number($1, $2, $3)")
        .bind(orig.entity_id)
        .bind(orig.ledger_id)
        .bind(fiscal_year)
        .fetch_one(&mut *tx)
        .await?;

    let new_id: i64 = sqlx::query_scalar(
        "insert into journal_entry (entity_id, ledger_id, fiscal_year, period_no, entry_number, document_type,
             source_module, reason_code, document_date, posting_date, transaction_currency, rate_to_local,
             rate_to_group, reversal_of_entry_id, header_text, created_by, posting_rule_version)
         values ($1, $2, $3, $4, $5, 'RV', 'GL', $6, $7, $7, $8, $9, $10, $11, $12, $13, $14)
         returning id",
    )
    .bind(orig.entity_id)
    .bind(orig.ledger_id)
    .bind(fiscal_year)
    .bind(period_no)
    .bind(entry_number)
    .bind(reason_code)
    .bind(posting_date)
    .bind(&orig.transaction_currency)
    .bind(orig.rate_to_local)
    .bind(orig.rate_to_group)
    .bind(entry_id)
    .bind(format!("Reversal of entry {}", orig.entry_number))
    .bind(created_by)
    .bind(POSTING_RULE_VERSION)
    .fetch_one(&mut *tx)
    .await?;

    // Copy every stored column; override keys, period and negate amounts.
    let columns: Vec<String> = sqlx::query_scalar(
        "select column_name::text from information_schema.columns
         where table_schema = current_schema() and table_name = 'journal_line' and is_generated = 'NEVER'
         order by ordinal_position",
    )
    .fetch_all(&mut *tx)
    .await?;
    let exprs: Vec<String> = columns
        .iter()
        .map(|c| match c.as_str() {
            "entry_id" => "$1".to_owned(),
            "posting_date" => "$2".to_owned(),
            "fiscal_year" => "$3".to_owned(),
            "period_no" => "$4".to_owned(),
            "amount_tx" | "amount_local" | "amount_group" | "quantity" | "tax_base_amount" | "withholding_amount" => {
                format!("-{c}")
            }
            "generated_by_rule" => "'REVERSAL'".to_owned(),
            other => other.to_owned(),
        })
        .collect();
    let sql = format!(
        "insert into journal_line ({}) select {} from journal_line where entry_id = $5 and posting_date = $6",
        columns.join(", "),
        exprs.join(", ")
    );
    sqlx::query(&sql)
        .bind(new_id)
        .bind(posting_date)
        .bind(fiscal_year)
        .bind(period_no)
        .bind(entry_id)
        .bind(orig.posting_date)
        .execute(&mut *tx)
        .await?;

    sqlx::query("update journal_entry set reversed_by_entry_id = $1 where id = $2")
        .bind(new_id)
        .bind(entry_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(PostedEntry {
        id: new_id,
        entity: orig.entity_code,
        ledger: orig.ledger_code,
        fiscal_year,
        period_no,
        entry_number,
        replayed: false,
    })
}

// ---------------------------------------------------------------------------
// Steps
// ---------------------------------------------------------------------------

async fn find_by_idempotency_key(
    tx: &mut Transaction<'_, Postgres>,
    key: &str,
) -> Result<Option<PostedEntry>, DbError> {
    let row: Option<(i64, String, String, i32, i16, i64)> = sqlx::query_as(
        "select j.id, e.code, l.code, j.fiscal_year, j.period_no, j.entry_number
         from journal_entry j join entity e on e.id = j.entity_id join ledger l on l.id = j.ledger_id
         where j.idempotency_key = $1",
    )
    .bind(key)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(|(id, entity, ledger, fiscal_year, period_no, entry_number)| PostedEntry {
        id,
        entity,
        ledger,
        fiscal_year,
        period_no,
        entry_number,
        replayed: true,
    }))
}

async fn find_period(
    tx: &mut Transaction<'_, Postgres>,
    entity_id: i64,
    ledger_id: i64,
    posting_date: NaiveDate,
    special_period: Option<i16>,
    ledger_code: &str,
) -> Result<(i32, i16), DbError> {
    let period: Option<(i32, i16)> = match special_period {
        Some(p) => {
            if !(13..=16).contains(&p) {
                return Err(PostingError::Entry("special period must be between 13 and 16".into()).into());
            }
            sqlx::query_as(
                "select p.fiscal_year, p.period_no from fiscal_period p
                 join fiscal_year y on y.entity_id = p.entity_id and y.fiscal_year = p.fiscal_year
                 where p.entity_id = $1 and p.period_no = $2 and $3 between y.start_date and y.end_date",
            )
            .bind(entity_id)
            .bind(p)
            .bind(posting_date)
            .fetch_optional(&mut **tx)
            .await?
        }
        None => {
            sqlx::query_as(
                "select fiscal_year, period_no from fiscal_period
             where entity_id = $1 and not is_special and $2 between start_date and end_date",
            )
            .bind(entity_id)
            .bind(posting_date)
            .fetch_optional(&mut **tx)
            .await?
        }
    };
    let (fiscal_year, period_no) =
        period.ok_or_else(|| PostingError::Entry(format!("no fiscal period defined for {posting_date}")))?;

    let status: Option<String> = sqlx::query_scalar(
        "select status::text from period_ledger_status
         where entity_id = $1 and fiscal_year = $2 and period_no = $3 and ledger_id = $4",
    )
    .bind(entity_id)
    .bind(fiscal_year)
    .bind(period_no)
    .bind(ledger_id)
    .fetch_optional(&mut **tx)
    .await?;
    match status.as_deref() {
        Some("OPEN") | Some("SOFT_CLOSED") => Ok((fiscal_year, period_no)),
        other => Err(PostingError::PeriodNotOpen {
            fiscal_year,
            period_no,
            ledger: ledger_code.to_owned(),
            status: other.unwrap_or("CLOSED").to_lowercase(),
        }
        .into()),
    }
}

fn check_account(
    line: usize,
    a: &AccountRow,
    on: NaiveDate,
    module: &str,
    currency: &str,
    has_tax_code: bool,
) -> Result<(), PostingError> {
    let code = &a.code;
    if !a.is_posting {
        return Err(PostingError::line(line, format!("account {code} is a header account")));
    }
    if a.is_blocked || a.blocked_for_entity {
        return Err(PostingError::line(line, format!("account {code} is blocked")));
    }
    if !a.active_for_entity {
        return Err(PostingError::line(line, format!("account {code} is not activated for this entity")));
    }
    if on < a.valid_from || a.valid_to.is_some_and(|t| on > t) {
        return Err(PostingError::line(line, format!("account {code} is not valid on {on}")));
    }
    if let Some(cs) = &a.control_source {
        let allowed = control_modules(cs);
        if !allowed.contains(&module) {
            return Err(PostingError::line(
                line,
                format!("account {code} is a control account: only {} can post to it", allowed.join("/")),
            ));
        }
    }
    if let Some(fc) = &a.fixed_currency {
        if fc != currency {
            return Err(PostingError::line(line, format!("account {code} only accepts {fc}")));
        }
    }
    match (a.tax_rule.as_str(), has_tax_code) {
        ("REQUIRED", false) => Err(PostingError::line(line, format!("account {code} requires a tax code"))),
        ("FORBIDDEN", true) => Err(PostingError::line(line, format!("tax code not allowed on account {code}"))),
        _ => Ok(()),
    }
}

/// Fill dimensions from master-data attributes until nothing changes.
/// A derived value that contradicts an entered one is an error.
async fn derive(
    c: &mut Ctx,
    tx: &mut Transaction<'_, Postgres>,
    line: usize,
    dims: &mut LineDims,
    rules: &HashMap<String, String>,
) -> Result<(), DbError> {
    loop {
        let mut changed = false;
        for (from, attr, to) in DERIVATIONS {
            let Some((from_code, resolved, _)) = dims.values.get(*from).cloned() else { continue };
            let Some(target) = resolved.attributes().and_then(|a| a.get(*attr)).and_then(Value::as_str) else {
                continue;
            };
            match dims.values.get(*to) {
                Some((existing, _, _)) if existing == target => {}
                Some((existing, _, _)) => {
                    return Err(PostingError::line(
                        line,
                        format!("{to} {existing} conflicts with {target} derived from {from} {from_code}"),
                    )
                    .into())
                }
                None if rules.get(*to).map(String::as_str) == Some("FORBIDDEN") => {}
                None => {
                    let r = c.resolve(tx, line, to, target, None).await?;
                    dims.values.insert(
                        (*to).to_owned(),
                        (target.to_owned(), r, Origin::Derived { from: (*from).to_owned(), value: from_code }),
                    );
                    changed = true;
                }
            }
        }
        if !changed {
            return Ok(());
        }
    }
}

/// When an entry has exactly one profit center, copy it (with its segment and
/// business unit) to lines without one, so the balance sheet is reportable by
/// profit center and segment too.
async fn propagate_profit_center(
    c: &mut Ctx,
    tx: &mut Transaction<'_, Postgres>,
    lines: &mut [LineDims],
    rules: &[HashMap<String, String>],
) -> Result<(), DbError> {
    let pcs: BTreeSet<String> =
        lines.iter().filter_map(|d| d.values.get("PROFIT_CENTER").map(|v| v.0.clone())).collect();
    if pcs.len() != 1 {
        return Ok(());
    }
    let source = lines.iter().find(|d| d.values.contains_key("PROFIT_CENTER")).cloned().expect("one profit center");
    for (idx, dims) in lines.iter_mut().enumerate() {
        if dims.values.contains_key("PROFIT_CENTER") {
            continue;
        }
        for dim in PROPAGATED {
            if rules[idx].get(*dim).map(String::as_str) == Some("FORBIDDEN") || dims.values.contains_key(*dim) {
                continue;
            }
            if let Some((code, resolved, _)) = source.values.get(*dim) {
                dims.values.insert((*dim).to_owned(), (code.clone(), resolved.clone(), Origin::Propagated));
            }
        }
        derive(c, tx, idx + 1, dims, &rules[idx]).await?;
    }
    Ok(())
}

/// Cash lines without a cash-flow category take the default category of the
/// offsetting accounts when they agree on one.
async fn assign_cash_flow(
    tx: &mut Transaction<'_, Postgres>,
    accounts: &[AccountRow],
    lines: &mut [LineDims],
) -> Result<(), DbError> {
    let offsets: BTreeSet<i64> = accounts.iter().filter(|a| !a.is_cash).filter_map(|a| a.cf_category_id).collect();
    if offsets.len() != 1 {
        return Ok(());
    }
    let cf_id = *offsets.iter().next().expect("one category");
    let code: String = sqlx::query_scalar("select code from cash_flow_category where id = $1")
        .bind(cf_id)
        .fetch_one(&mut **tx)
        .await?;
    for (a, dims) in accounts.iter().zip(lines.iter_mut()) {
        if a.is_cash && !dims.values.contains_key("CASH_FLOW_CATEGORY") {
            dims.values.insert(
                "CASH_FLOW_CATEGORY".into(),
                (code.clone(), Resolved::Id { id: cf_id, attributes: Value::Null }, Origin::CashFlowOffset),
            );
        }
    }
    Ok(())
}

/// Find or create the dimension set for a line's flexible tags.
async fn dimension_set(tx: &mut Transaction<'_, Postgres>, dims: &LineDims) -> Result<Option<i64>, DbError> {
    if dims.tags.is_empty() {
        return Ok(None);
    }
    let canonical: Vec<String> = dims.tags.iter().map(|(t, (v, _))| format!("{t}={v}")).collect();
    let hash = hex::encode(Sha256::digest(canonical.join("\n").as_bytes()));
    let (id, inserted): (i64, bool) = sqlx::query_as(
        "insert into dimension_set (hash) values ($1)
         on conflict (hash) do update set hash = excluded.hash
         returning id, (xmax = 0)",
    )
    .bind(&hash)
    .fetch_one(&mut **tx)
    .await?;
    if inserted {
        for (tag, (_, value_id)) in &dims.tags {
            sqlx::query(
                "insert into dimension_set_entry (set_id, dimension_type_id, dimension_value_id)
                 select $1, id, $3 from dimension_type where code = $2",
            )
            .bind(id)
            .bind(tag)
            .bind(value_id)
            .execute(&mut **tx)
            .await?;
        }
    }
    Ok(Some(id))
}

#[allow(clippy::too_many_arguments)]
fn line_json(
    entry_id: i64,
    idx: usize,
    entry: &ValidatedEntry,
    entity_id: i64,
    ledger_id: i64,
    fiscal_year: i32,
    period_no: i16,
    account: &AccountRow,
    dims: &LineDims,
    dim_types: &HashMap<String, DimTypeRow>,
    dimension_set_id: Option<i64>,
    rounding_adjusted: bool,
) -> Value {
    let header = entry.header();
    let line = &entry.lines()[idx];
    let d = line.draft();
    let mut m = Map::new();
    let mut put = |k: &str, v: Value| {
        m.insert(k.to_owned(), v);
    };
    put("entry_id", json!(entry_id));
    put("line_no", json!(idx + 1));
    put("entity_id", json!(entity_id));
    put("ledger_id", json!(ledger_id));
    put("fiscal_year", json!(fiscal_year));
    put("period_no", json!(period_no));
    put("posting_date", json!(header.posting_date));
    put("account_id", json!(account.id));
    put("amount_tx", json!(line.amount_tx()));
    put("currency_tx", json!(line.currency().as_str()));
    put("amount_local", json!(line.amount_local()));
    put("amount_group", json!(line.amount_group()));
    put("quantity", json!(d.quantity));
    put("uom", json!(d.uom));
    put("tax_code", json!(d.tax_code));
    put("tax_base_amount", json!(d.tax_base_amount));
    put("reverse_charge", json!(false));
    put("split_payment", json!(false));
    put("jv_distribution", json!(false));
    put("due_date", json!(d.due_date));
    put("service_start", json!(d.service_start));
    put("service_end", json!(d.service_end));
    put("value_date", json!(d.value_date));
    put("assignment", json!(d.assignment));
    put("line_text", json!(d.line_text));
    put("generated_by_rule", json!(if rounding_adjusted { Some("FX_ROUNDING") } else { None }));
    put("dimension_set_id", json!(dimension_set_id));

    let mut trace = Map::new();
    for (dim, (code, resolved, origin)) in &dims.values {
        if let Some(col) = dim_types.get(dim).and_then(|t| t.line_column.as_deref()) {
            put(col, resolved.json());
        }
        if !matches!(origin, Origin::Entered) {
            trace.insert(dim.clone(), json!({ "value": code, "origin": origin }));
        }
    }
    put("derivation_trace", if trace.is_empty() { Value::Null } else { Value::Object(trace) });
    Value::Object(m)
}

/// Insert all lines of an entry in one statement.
async fn insert_lines(
    tx: &mut Transaction<'_, Postgres>,
    dim_types: &HashMap<String, DimTypeRow>,
    rows: Value,
) -> Result<(), DbError> {
    let mut columns: Vec<&str> = vec![
        "entry_id",
        "line_no",
        "entity_id",
        "ledger_id",
        "fiscal_year",
        "period_no",
        "posting_date",
        "account_id",
        "amount_tx",
        "currency_tx",
        "amount_local",
        "amount_group",
        "quantity",
        "uom",
        "tax_code",
        "tax_base_amount",
        "reverse_charge",
        "split_payment",
        "jv_distribution",
        "due_date",
        "service_start",
        "service_end",
        "value_date",
        "assignment",
        "line_text",
        "generated_by_rule",
        "dimension_set_id",
        "derivation_trace",
    ];
    let mut dim_columns: Vec<&str> = dim_types.values().filter_map(|t| t.line_column.as_deref()).collect();
    dim_columns.sort_unstable();
    columns.extend(dim_columns);
    debug_assert!(columns.iter().all(|c| c.chars().all(|ch| ch.is_ascii_lowercase() || ch == '_')));
    let list = columns.join(", ");
    let sql = format!(
        "insert into journal_line ({list}) select {list} from jsonb_populate_recordset(null::journal_line, $1)"
    );
    sqlx::query(&sql).bind(rows).execute(&mut **tx).await?;
    Ok(())
}
