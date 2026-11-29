-- 0003 Business partner master and dimensions.
-- See design note sections 4 and 5.

-- ---------------------------------------------------------------------------
-- Business partners: one per legal / natural person, with roles.
-- ---------------------------------------------------------------------------
create table business_partner (
    id                bigint generated always as identity primary key,
    code              text    not null unique check (code ~ '^[A-Z0-9]{1,12}$'),
    name              text    not null,
    legal_name        text,
    country           char(2) check (country ~ '^[A-Z]{2}$'),
    vat_number        text,
    tax_id            text,
    is_natural_person boolean not null default false,
    entity_id         bigint references entity (id),   -- set when the partner is a group entity
    attributes        jsonb   not null default '{}',   -- e.g. {"customer_group":"RETAIL"}
    is_blocked        boolean not null default false,
    valid_from        date    not null,
    valid_to          date
);

create type partner_role as enum (
    'CUSTOMER', 'SUPPLIER', 'EMPLOYEE', 'GROUP_ENTITY', 'JV_PARTNER',
    'SHAREHOLDER', 'INVESTEE', 'BANK', 'TAX_AUTHORITY', 'GOVERNMENT'
);

create table business_partner_role (
    partner_id bigint       not null references business_partner (id),
    role       partner_role not null,
    primary key (partner_id, role)
);

-- ---------------------------------------------------------------------------
-- Dimension types: every segment that can appear on a journal line.
-- source tells where its values live; line_column is the journal_line column.
-- ---------------------------------------------------------------------------
create type dimension_source as enum (
    'VALUE',        -- dimension_value table
    'PARTNER',      -- business_partner
    'ENTITY',       -- entity (trading partner)
    'JV',           -- joint_arrangement
    'EQUITY_GROUP', -- equity_group
    'CASH_FLOW',    -- cash_flow_category
    'CODE',         -- fixed code list (enum on the line)
    'COUNTRY',      -- ISO 3166 alpha-2
    'TAG'           -- flexible tag, stored in a dimension set
);

create table dimension_type (
    id              bigint generated always as identity primary key,
    code            text             not null unique check (code ~ '^[A-Z0-9_]{1,30}$'),
    name            text             not null,
    source          dimension_source not null,
    partner_role    partner_role,                 -- for PARTNER source
    line_column     text unique,                  -- null for TAG
    value_pattern   text             not null default '^[A-Z0-9-]{1,20}$',
    is_hierarchical boolean          not null default false,
    check ((source = 'TAG') = (line_column is null)),
    check ((source = 'PARTNER') = (partner_role is not null))
);

create table dimension_value (
    id                bigint generated always as identity primary key,
    dimension_type_id bigint  not null references dimension_type (id),
    code              text    not null,
    name              text    not null,
    parent_id         bigint,
    attributes        jsonb   not null default '{}',  -- derivation sources, e.g. {"profit_center":"PC00000100"}
    is_blocked        boolean not null default false,
    valid_from        date    not null,
    valid_to          date,
    unique (dimension_type_id, code),
    unique (id, dimension_type_id),
    foreign key (parent_id, dimension_type_id) references dimension_value (id, dimension_type_id),
    check (valid_to is null or valid_to >= valid_from)
);

create function dimension_value_check_code() returns trigger language plpgsql as $$
declare
    t dimension_type%rowtype;
begin
    select * into t from dimension_type where id = new.dimension_type_id;
    if t.source not in ('VALUE', 'TAG') then
        raise exception 'dimension % does not store its values in dimension_value', t.code;
    end if;
    if new.code !~ t.value_pattern then
        raise exception 'code % does not match mask % of dimension %', new.code, t.value_pattern, t.code;
    end if;
    return new;
end $$;

create trigger dimension_value_check_code before insert or update on dimension_value
    for each row execute function dimension_value_check_code();

-- Flexible tags: each unique combination stored once (design 5.4).
create table dimension_set (
    id   bigint generated always as identity primary key,
    hash text not null unique   -- sha256 of sorted "TYPE=VALUE" pairs
);

create table dimension_set_entry (
    set_id             bigint not null references dimension_set (id),
    dimension_type_id  bigint not null,
    dimension_value_id bigint not null,
    primary key (set_id, dimension_type_id),
    foreign key (dimension_value_id, dimension_type_id) references dimension_value (id, dimension_type_id)
);

-- Dimension rules by account range; the narrowest matching range wins.
create table account_dimension_rule (
    id                bigint generated always as identity primary key,
    chart_id          bigint     not null references chart (id),
    from_code         text       not null,
    to_code           text       not null,
    dimension_type_id bigint     not null references dimension_type (id),
    rule              field_rule not null,
    check (from_code <= to_code),
    unique (chart_id, from_code, to_code, dimension_type_id)
);

-- ---------------------------------------------------------------------------
-- Seed the structural dimension types (they mirror journal_line columns).
-- ---------------------------------------------------------------------------
insert into dimension_type (code, name, source, partner_role, line_column, value_pattern, is_hierarchical) values
    ('BUSINESS_UNIT',          'Business unit',                 'VALUE',        null,          'business_unit_id',          '^[A-Z0-9]{1,6}$',    true),
    ('COST_CENTER',            'Cost center',                   'VALUE',        null,          'cost_center_id',            '^[A-Z0-9]{1,10}$',   true),
    ('PROFIT_CENTER',          'Profit center',                 'VALUE',        null,          'profit_center_id',          '^[A-Z0-9]{1,10}$',   true),
    ('SEGMENT',                'Segment (IFRS 8)',              'VALUE',        null,          'segment_id',                '^[A-Z0-9]{1,6}$',    false),
    ('FUNCTIONAL_AREA',        'Functional area',               'VALUE',        null,          'functional_area_id',        '^[A-Z0-9]{1,4}$',    false),
    ('CUSTOMER',               'Customer',                      'PARTNER',      'CUSTOMER',    'customer_id',               '^[A-Z0-9]{1,12}$',   false),
    ('SUPPLIER',               'Supplier',                      'PARTNER',      'SUPPLIER',    'supplier_id',               '^[A-Z0-9]{1,12}$',   false),
    ('EMPLOYEE',               'Employee',                      'PARTNER',      'EMPLOYEE',    'employee_id',               '^[A-Z0-9]{1,12}$',   false),
    ('TRADING_PARTNER',        'Trading partner (intercompany)','ENTITY',       null,          'trading_partner_id',        '^[A-Z0-9]{1,6}$',    false),
    ('SHAREHOLDER',            'Shareholder / investee',        'PARTNER',      'SHAREHOLDER', 'shareholder_id',            '^[A-Z0-9]{1,12}$',   false),
    ('ITEM',                   'Item / product',                'VALUE',        null,          'item_id',                   '^[A-Z0-9-]{1,20}$',  false),
    ('SERVICE',                'Service / activity',            'VALUE',        null,          'service_id',                '^[A-Z0-9]{1,10}$',   false),
    ('LOCATION',               'Location / site',               'VALUE',        null,          'location_id',               '^[A-Z0-9]{1,10}$',   true),
    ('WAREHOUSE',              'Warehouse',                     'VALUE',        null,          'warehouse_id',              '^[A-Z0-9]{1,10}$',   false),
    ('COUNTRY',                'Country',                       'COUNTRY',      null,          'country',                   '^[A-Z]{2}$',         false),
    ('REGION',                 'Region',                        'VALUE',        null,          'region_id',                 '^[A-Z0-9]{1,6}$',    false),
    ('PROJECT',                'Project / work order',          'VALUE',        null,          'project_id',                '^[A-Z0-9-]{1,15}$',  true),
    ('FIXED_ASSET',            'Fixed asset',                   'VALUE',        null,          'fixed_asset_id',            '^[A-Z0-9]{1,12}$',   false),
    ('CONTRACT',               'Contract',                      'VALUE',        null,          'contract_id',               '^[A-Z0-9-]{1,15}$',  false),
    ('PERFORMANCE_OBLIGATION', 'Performance obligation',        'VALUE',        null,          'performance_obligation_id', '^[A-Z0-9-]{1,20}$',  false),
    ('CUSTOMER_GROUP',         'Customer group',                'VALUE',        null,          'customer_group_id',         '^[A-Z0-9]{1,10}$',   false),
    ('SUPPLIER_GROUP',         'Supplier group',                'VALUE',        null,          'supplier_group_id',         '^[A-Z0-9]{1,10}$',   false),
    ('ITEM_CATEGORY',          'Item category',                 'VALUE',        null,          'item_category_id',          '^[A-Z0-9]{1,10}$',   true),
    ('HOUSE_BANK',             'House bank / bank account',     'VALUE',        null,          'house_bank_id',             '^[A-Z0-9]{1,10}$',   false),
    ('CASH_FLOW_CATEGORY',     'Cash-flow category',            'CASH_FLOW',    null,          'cf_category_id',            '^[A-Z0-9]{1,6}$',    false),
    ('SALES_CHANNEL',          'Sales channel / market',        'VALUE',        null,          'sales_channel_id',          '^[A-Z0-9]{1,6}$',    false),
    ('GRANT',                  'Grant / public funding',        'VALUE',        null,          'grant_id',                  '^[A-Z0-9]{1,12}$',   false),
    ('LEASE',                  'Lease',                         'VALUE',        null,          'lease_id',                  '^[A-Z0-9-]{1,15}$',  false),
    ('CONSOLIDATION_UNIT',     'Consolidation / elimination unit','VALUE',      null,          'consolidation_unit_id',     '^[A-Z0-9]{1,10}$',   false),
    ('JOINT_ARRANGEMENT',      'Joint arrangement (JV)',        'JV',           null,          'joint_arrangement_id',      '^[A-Z0-9]{1,10}$',   false),
    ('JV_PARTNER',             'JV partner',                    'PARTNER',      'JV_PARTNER',  'jv_partner_id',             '^[A-Z0-9]{1,12}$',   false),
    ('EQUITY_GROUP',           'Equity group',                  'EQUITY_GROUP', null,          'equity_group_id',           '^[A-Z0-9]{1,6}$',    false),
    ('RECOVERABILITY',         'Recoverability',                'CODE',         null,          'recoverability',            '^(BL|NB|OH|SR)$',    false),
    ('AFE',                    'AFE / budget authorization',    'VALUE',        null,          'afe_id',                    '^[A-Z0-9-]{1,15}$',  false),
    ('WBS_ELEMENT',            'WBS element',                   'VALUE',        null,          'wbs_element_id',            '^[A-Z0-9.-]{1,24}$', true),
    ('PROPERTY',               'Property / building / unit',    'VALUE',        null,          'property_id',               '^[A-Z0-9-]{1,15}$',  true),
    ('PLANT',                  'Plant / generation asset',      'VALUE',        null,          'plant_id',                  '^[A-Z0-9]{1,12}$',   false),
    ('FIELD_WELL',             'Field / license / well',        'VALUE',        null,          'field_well_id',             '^[A-Z0-9-]{1,15}$',  true);
