-- Development / pilot seed data. Not a migration: load with
--   psql "$DATABASE_URL" -f seeds/dev_seed.sql
-- Codes follow docs/design/accounting/01-ledger-coa-dimensions.md.

begin;

insert into currency (code, name, minor_units) values
    ('EUR', 'Euro', 2), ('USD', 'US dollar', 2), ('GBP', 'Pound sterling', 2), ('CHF', 'Swiss franc', 2);

insert into chart (code, name, kind, country) values
    ('OPCOA', 'Operational chart of accounts', 'OPERATIONAL', null),
    ('ITSTAT', 'Italian statutory chart', 'STATUTORY', 'IT'),
    ('GRPCOA', 'Group reporting chart', 'GROUP', null);

insert into group_config (group_currency, operational_chart_id)
select 'EUR', id from chart where code = 'OPCOA';

insert into entity (code, name, country, local_currency, valid_from) values
    ('IT0001', 'Italia Energia S.p.A.', 'IT', 'EUR', '2020-01-01'),
    ('US0002', 'Energy Americas Inc.',  'US', 'USD', '2020-01-01');

insert into ledger (code, name, kind, standard) values ('IFRS', 'IFRS (leading)', 'LEADING', 'IFRS');
insert into ledger (code, name, kind, standard, base_ledger_id)
select v.code, v.name, 'EXTENSION', v.std::accounting_standard, l.id
from (values ('ITGAAP', 'Italian GAAP (OIC)', 'LOCAL_GAAP'),
             ('TAX',    'Tax',                'TAX'),
             ('MGMT',   'Management',         'MANAGEMENT')) as v(code, name, std)
cross join ledger l where l.code = 'IFRS';

-- Fiscal year 2026, calendar months + special period 13, all open in all ledgers.
insert into fiscal_year (entity_id, fiscal_year, start_date, end_date)
select id, 2026, '2026-01-01', '2026-12-31' from entity;

insert into fiscal_period (entity_id, fiscal_year, period_no, start_date, end_date, is_special)
select e.id, 2026, m, make_date(2026, m, 1), (make_date(2026, m, 1) + interval '1 month - 1 day')::date, false
from entity e cross join generate_series(1, 12) m
union all
select e.id, 2026, 13, '2026-12-31', '2026-12-31', true from entity e;

insert into period_ledger_status (entity_id, fiscal_year, period_no, ledger_id, status, changed_by)
select p.entity_id, p.fiscal_year, p.period_no, l.id, 'OPEN', 'seed'
from fiscal_period p cross join ledger l;

-- Cash-flow categories
insert into cash_flow_category (code, name, section, sort_order) values
    ('OPR010', 'Receipts from customers',        'OPERATING', 10),
    ('OPR020', 'Payments to suppliers',          'OPERATING', 20),
    ('OPR030', 'Payments to employees',          'OPERATING', 30),
    ('OPR040', 'Taxes paid',                     'OPERATING', 40),
    ('OPR050', 'JV partner settlements',         'OPERATING', 50),
    ('INV010', 'Purchase of PP&E',               'INVESTING', 10),
    ('FIN010', 'Proceeds from borrowings',       'FINANCING', 10),
    ('FIN020', 'Equity contributions',           'FINANCING', 20);

-- Operational COA (10-digit numeric)
with c as (select id from chart where code = 'OPCOA')
insert into account (chart_id, code, name, account_type, normal_balance, control_source, manual_allowed,
                     open_item, tax_rule, is_cash, valid_from)
select c.id, v.code, v.name, v.t::account_type, v.nb, v.ctl::control_source, v.manual, v.oi,
       v.tax::field_rule, v.cash, '2020-01-01'
from c, (values
    ('1102010000', 'Bank EUR operating account',         'ASSET',     'D', null,  true,  false, 'FORBIDDEN', true),
    ('1301000000', 'Inventory',                          'ASSET',     'D', 'INV', false, false, 'FORBIDDEN', false),
    ('1401000000', 'Trade receivables',                  'ASSET',     'D', 'AR',  false, true,  'FORBIDDEN', false),
    ('1405000000', 'Receivables from JV partners',       'ASSET',     'D', null,  true,  true,  'FORBIDDEN', false),
    ('1501000000', 'Input VAT receivable',               'ASSET',     'D', null,  true,  false, 'REQUIRED',  false),
    ('1601000000', 'Property, plant and equipment',      'ASSET',     'D', 'FA',  false, false, 'FORBIDDEN', false),
    ('2101000000', 'Trade payables',                     'LIABILITY', 'C', 'AP',  false, true,  'FORBIDDEN', false),
    ('2105000000', 'Payable to JV operator',             'LIABILITY', 'C', null,  true,  true,  'FORBIDDEN', false),
    ('2302000000', 'Output VAT payable',                 'LIABILITY', 'C', null,  true,  false, 'REQUIRED',  false),
    ('2401000000', 'Accrued expenses',                   'LIABILITY', 'C', null,  true,  false, 'FORBIDDEN', false),
    ('2410000000', 'JV cash-call advances',              'LIABILITY', 'C', null,  true,  true,  'FORBIDDEN', false),
    ('3101000000', 'Share capital',                      'EQUITY',    'C', null,  true,  false, 'FORBIDDEN', false),
    ('3301000000', 'Retained earnings',                  'EQUITY',    'C', null,  true,  false, 'FORBIDDEN', false),
    ('3401000000', 'FX translation reserve (CTA)',       'EQUITY',    'C', null,  false, false, 'FORBIDDEN', false),
    ('4101000000', 'Product sales',                      'REVENUE',   'C', null,  true,  false, 'OPTIONAL',  false),
    ('4201000000', 'Service revenue',                    'REVENUE',   'C', null,  true,  false, 'OPTIONAL',  false),
    ('5101000000', 'Cost of goods sold',                 'EXPENSE',   'D', null,  true,  false, 'OPTIONAL',  false),
    ('6101000000', 'Salaries',                           'EXPENSE',   'D', null,  true,  false, 'FORBIDDEN', false),
    ('6210100000', 'Advertising agency services',        'EXPENSE',   'D', null,  true,  false, 'OPTIONAL',  false),
    ('6301000000', 'Rent',                               'EXPENSE',   'D', null,  true,  false, 'OPTIONAL',  false),
    ('6501000000', 'JV operating costs',                 'EXPENSE',   'D', null,  true,  false, 'OPTIONAL',  false),
    ('6501900000', 'JV costs recovered from partners',   'EXPENSE',   'D', null,  true,  false, 'FORBIDDEN', false),
    ('7201000000', 'Interest expense',                   'EXPENSE',   'D', null,  true,  false, 'FORBIDDEN', false),
    ('7301000000', 'FX gains and losses',                'EXPENSE',   'D', null,  true,  false, 'FORBIDDEN', false),
    ('8101000000', 'Current income tax',                 'EXPENSE',   'D', null,  true,  false, 'FORBIDDEN', false),
    ('9101000000', 'Headcount (statistical)',            'STATISTICAL','D', null, true,  false, 'FORBIDDEN', false)
) as v(code, name, t, nb, ctl, manual, oi, tax, cash);

update account a set re_account_id = re.id
from account re
where re.code = '3301000000' and a.account_type in ('REVENUE', 'EXPENSE') and a.chart_id = re.chart_id;

update account a set cf_category_id = cf.id
from cash_flow_category cf, (values
    ('1401000000', 'OPR010'), ('2101000000', 'OPR020'), ('6101000000', 'OPR030'),
    ('1501000000', 'OPR040'), ('2302000000', 'OPR040'), ('1405000000', 'OPR050'),
    ('2105000000', 'OPR050'), ('2410000000', 'OPR050'), ('1601000000', 'INV010'),
    ('3101000000', 'FIN020')) as m(acc, cf)
where a.code = m.acc and cf.code = m.cf;

-- Italian names
insert into account_name_i18n (account_id, lang, name)
select id, 'it', v.name from account join (values
    ('1102010000', 'Banca c/c operativo EUR'), ('1401000000', 'Crediti verso clienti'),
    ('2101000000', 'Debiti verso fornitori'), ('4101000000', 'Ricavi vendita prodotti'),
    ('6210100000', 'Servizi di agenzie pubblicitarie')) v(code, name) using (code);

-- Activate all accounts for all entities
insert into entity_account (entity_id, account_id) select e.id, a.id from entity e cross join account a;

-- Business partners
insert into business_partner (code, name, country, vat_number, attributes, valid_from) values
    ('P00000004512', 'Retail Italia S.r.l.',        'IT', 'IT01234567890', '{"customer_group":"RETAIL"}', '2020-01-01'),
    ('P00000000123', 'Agenzia Creativa S.r.l.',     'IT', 'IT09876543210', '{"supplier_group":"MKTAGENCY"}', '2020-01-01'),
    ('P00000000789', 'Mario Rossi',                 'IT', null,            '{}', '2020-01-01'),
    ('P00000000077', 'Adriatic Partner A S.p.A.',   'IT', 'IT11111111111', '{}', '2020-01-01'),
    ('P00000000078', 'Adriatic Partner B Ltd',      'GB', 'GB222222222',   '{}', '2020-01-01');

insert into business_partner_role (partner_id, role)
select p.id, v.role::partner_role from business_partner p join (values
    ('P00000004512', 'CUSTOMER'), ('P00000000123', 'SUPPLIER'), ('P00000000789', 'EMPLOYEE'),
    ('P00000000077', 'JV_PARTNER'), ('P00000000077', 'CUSTOMER'),
    ('P00000000078', 'JV_PARTNER'), ('P00000000078', 'CUSTOMER')) v(code, role) using (code);

-- Dimension values (attributes drive derivation in the posting engine)
insert into dimension_value (dimension_type_id, code, name, attributes, valid_from)
select t.id, v.code, v.name, v.attrs::jsonb, '2020-01-01'
from dimension_type t join (values
    ('BUSINESS_UNIT',   'BU0010',         'Energy Italy',          '{}'),
    ('SEGMENT',         'SEGEU1',         'Europe commercial',     '{}'),
    ('SEGMENT',         'SEGEN1',         'Upstream energy',       '{}'),
    ('FUNCTIONAL_AREA', 'PROD',           'Production',            '{}'),
    ('FUNCTIONAL_AREA', 'SALE',           'Sales',                 '{}'),
    ('FUNCTIONAL_AREA', 'ADMN',           'Administration',        '{}'),
    ('FUNCTIONAL_AREA', 'RND',            'Research & development','{}'),
    ('PROFIT_CENTER',   'PC00000100',     'Commercial Italy',      '{"segment":"SEGEU1","business_unit":"BU0010"}'),
    ('PROFIT_CENTER',   'PC00000200',     'Upstream Adriatic',     '{"segment":"SEGEN1","business_unit":"BU0010"}'),
    ('COST_CENTER',     'MKT0000010',     'Marketing',             '{"profit_center":"PC00000100","functional_area":"SALE"}'),
    ('COST_CENTER',     'ADM0000001',     'Administration',        '{"profit_center":"PC00000100","functional_area":"ADMN"}'),
    ('COST_CENTER',     'OPS0000001',     'Upstream operations',   '{"profit_center":"PC00000200","functional_area":"PROD"}'),
    ('ITEM_CATEGORY',   'SOFTWARE',       'Software',              '{}'),
    ('ITEM_CATEGORY',   'ENERGY',         'Energy products',       '{}'),
    ('ITEM',            'SW-CORE-ENT-01', 'Core software license', '{"item_category":"SOFTWARE","profit_center":"PC00000100"}'),
    ('ITEM',            'GAS-NAT-SMC',    'Natural gas (Smc)',     '{"item_category":"ENERGY","profit_center":"PC00000200"}'),
    ('CUSTOMER_GROUP',  'RETAIL',         'Retail customers',      '{}'),
    ('SUPPLIER_GROUP',  'MKTAGENCY',      'Marketing agencies',    '{}'),
    ('LOCATION',        'MIL0000001',     'Milan HQ',              '{}'),
    ('WAREHOUSE',       'WH00000012',     'Milan warehouse',       '{}'),
    ('REGION',          'LOM',            'Lombardia',             '{}'),
    ('HOUSE_BANK',      'BNK0000001',     'Main bank EUR',         '{}'),
    ('PROJECT',         'PRJ-2026-00014', 'Website relaunch',      '{}'),
    ('AFE',             'AFE-2026-00031', 'Well A-3 drilling',     '{}'),
    ('FIELD_WELL',      'FLD0003-WL0021', 'Field 3 well 21',       '{}')
) v(type_code, code, name, attrs) on t.code = v.type_code;

-- Dimension rules (narrowest range wins)
insert into account_dimension_rule (chart_id, from_code, to_code, dimension_type_id, rule)
select c.id, v.f, v.t, d.id, v.r::field_rule
from chart c cross join (values
    ('6000000000', '6999999999', 'COST_CENTER',       'REQUIRED'),
    ('1000000000', '3999999999', 'COST_CENTER',       'FORBIDDEN'),
    ('4000000000', '4999999999', 'CUSTOMER',          'REQUIRED'),
    ('4101000000', '4101999999', 'ITEM',              'REQUIRED'),
    ('5101000000', '5101999999', 'ITEM',              'REQUIRED'),
    ('1401000000', '1401999999', 'CUSTOMER',          'REQUIRED'),
    ('2101000000', '2101999999', 'SUPPLIER',          'REQUIRED'),
    ('1405000000', '1405999999', 'JV_PARTNER',        'REQUIRED'),
    ('1405000000', '1405999999', 'JOINT_ARRANGEMENT', 'REQUIRED'),
    ('2105000000', '2105999999', 'JOINT_ARRANGEMENT', 'REQUIRED'),
    ('2410000000', '2410999999', 'JV_PARTNER',        'REQUIRED'),
    ('6501000000', '6501999999', 'JOINT_ARRANGEMENT', 'REQUIRED'),
    ('1102010000', '1102019999', 'HOUSE_BANK',        'REQUIRED')
) v(f, t, dim, r)
join dimension_type d on d.code = v.dim
where c.code = 'OPCOA';

-- Joint arrangement: we operate an oil & gas block at 60%
insert into joint_arrangement (code, name, entity_id, our_role, industry, valid_from)
select 'JV00000012', 'Adriatic Block A', id, 'OPERATOR', 'OIL_GAS', '2024-01-01' from entity where code = 'IT0001';

insert into joint_arrangement_classification (arrangement_id, ledger_id, classification, valid_from)
select j.id, l.id, 'JOINT_OPERATION', '2024-01-01' from joint_arrangement j cross join ledger l;

insert into equity_group (arrangement_id, code, name)
select id, 'EG0001', 'Exploration & development' from joint_arrangement where code = 'JV00000012';

insert into equity_share (equity_group_id, partner_id, share_pct, valid_from)
select g.id, p.id, v.pct, '2024-01-01'
from equity_group g
cross join (values (null, 60.0), ('P00000000077', 30.0), ('P00000000078', 10.0)) v(partner, pct)
left join business_partner p on p.code = v.partner
where g.code = 'EG0001';

insert into jv_billing_rule (arrangement_id, valid_from, billing_currency, overhead_pct)
select id, '2024-01-01', 'EUR', 2.5 from joint_arrangement where code = 'JV00000012';

commit;
