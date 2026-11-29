//! Master-data lookups used by the UI.

use serde::Serialize;
use sqlx::{FromRow, PgPool};

use crate::DbError;

#[derive(Debug, Serialize, FromRow)]
pub struct EntityInfo {
    pub code: String,
    pub name: String,
    pub country: String,
    pub local_currency: String,
}

pub async fn entities(pool: &PgPool) -> Result<Vec<EntityInfo>, DbError> {
    Ok(sqlx::query_as(
        "select code, name, country::text as country, local_currency::text as local_currency
         from entity order by code",
    )
    .fetch_all(pool)
    .await?)
}

#[derive(Debug, Serialize, FromRow)]
pub struct LedgerInfo {
    pub code: String,
    pub name: String,
    pub kind: String,
    pub standard: String,
    pub base_ledger: Option<String>,
}

pub async fn ledgers(pool: &PgPool) -> Result<Vec<LedgerInfo>, DbError> {
    Ok(sqlx::query_as(
        "select l.code, l.name, l.kind::text as kind, l.standard::text as standard, b.code as base_ledger
         from ledger l left join ledger b on b.id = l.base_ledger_id order by l.kind, l.code",
    )
    .fetch_all(pool)
    .await?)
}

#[derive(Debug, Serialize, FromRow)]
pub struct AccountInfo {
    pub code: String,
    pub name: String,
    pub account_type: String,
    pub control_source: Option<String>,
    pub tax_rule: String,
    pub is_cash: bool,
}

pub async fn accounts(pool: &PgPool) -> Result<Vec<AccountInfo>, DbError> {
    Ok(sqlx::query_as(
        "select a.code, a.name, a.account_type::text as account_type, a.control_source::text as control_source,
                a.tax_rule::text as tax_rule, a.is_cash
         from account a join group_config g on g.operational_chart_id = a.chart_id
         where a.is_posting and not a.is_blocked order by a.code",
    )
    .fetch_all(pool)
    .await?)
}

#[derive(Debug, Serialize, FromRow)]
pub struct DimensionValueInfo {
    pub dimension: String,
    pub code: String,
    pub name: String,
}

/// All selectable dimension values (value-list dimensions and partners by role).
pub async fn dimension_values(pool: &PgPool) -> Result<Vec<DimensionValueInfo>, DbError> {
    Ok(sqlx::query_as(
        "select t.code as dimension, v.code, v.name
         from dimension_value v join dimension_type t on t.id = v.dimension_type_id
         where not v.is_blocked
         union all
         select t.code, p.code, p.name
         from business_partner p
         join business_partner_role r on r.partner_id = p.id
         join dimension_type t on t.source = 'PARTNER' and t.partner_role = r.role
         where not p.is_blocked
         union all
         select 'JOINT_ARRANGEMENT', code, name from joint_arrangement
         union all
         select 'CASH_FLOW_CATEGORY', code, name from cash_flow_category
         order by 1, 2",
    )
    .fetch_all(pool)
    .await?)
}
