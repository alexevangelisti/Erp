-- 0002 Chart of accounts (COA), account mappings, reporting hierarchies.
-- See design note section 3.

create type chart_kind as enum ('OPERATIONAL', 'STATUTORY', 'GROUP');

create table chart (
    id                   bigint generated always as identity primary key,
    code                 text       not null unique check (code ~ '^[A-Z0-9_]{1,10}$'),
    name                 text       not null,
    kind                 chart_kind not null,
    country              char(2) check (country ~ '^[A-Z]{2}$'),
    -- Configurable code mask (D9). Default: 10-digit numeric, first digit 1-9.
    account_code_pattern text       not null default '^[1-9][0-9]{9}$'
);

-- The single global operational chart all entities post to.
alter table group_config add column operational_chart_id bigint references chart (id);

create type account_type as enum ('ASSET', 'LIABILITY', 'EQUITY', 'REVENUE', 'EXPENSE', 'STATISTICAL');
create type field_rule as enum ('REQUIRED', 'OPTIONAL', 'FORBIDDEN');
create type control_source as enum ('AR', 'AP', 'FA', 'INV', 'PAY', 'JV');
create type cash_flow_section as enum ('OPERATING', 'INVESTING', 'FINANCING');

create table cash_flow_category (
    id         bigint generated always as identity primary key,
    code       text              not null unique check (code ~ '^[A-Z0-9]{1,6}$'),
    name       text              not null,
    section    cash_flow_section not null,
    parent_id  bigint references cash_flow_category (id),
    sort_order int               not null default 0
);

create table account (
    id                  bigint generated always as identity primary key,
    chart_id            bigint       not null references chart (id),
    code                text         not null,
    name                text         not null,
    description         text,
    account_type        account_type not null,
    normal_balance      char(1)      not null check (normal_balance in ('D', 'C')),
    is_posting          boolean      not null default true,   -- false = header / summary
    parent_id           bigint references account (id),
    control_source      control_source,                       -- only that subledger may post
    manual_allowed      boolean      not null default true,
    open_item           boolean      not null default false,
    fixed_currency      char(3) references currency (code),
    fx_reval            boolean      not null default false,
    fx_rate_type        text,
    tax_rule            field_rule   not null default 'OPTIONAL',
    ic_partner_required boolean      not null default false,
    re_account_id       bigint references account (id),       -- year-end close target (P&L accounts)
    cf_category_id      bigint references cash_flow_category (id),
    is_cash             boolean      not null default false,
    is_blocked          boolean      not null default false,
    valid_from          date         not null,
    valid_to            date,
    unique (chart_id, code),
    unique (id, chart_id),
    check (control_source is null or not manual_allowed),
    check (not is_cash or account_type = 'ASSET'),
    check (valid_to is null or valid_to >= valid_from)
);

create table account_name_i18n (
    account_id bigint not null references account (id),
    lang       text   not null check (lang ~ '^[a-z]{2}$'),
    name       text   not null,
    primary key (account_id, lang)
);

create function account_check_code() returns trigger language plpgsql as $$
declare
    pattern text;
begin
    select account_code_pattern into pattern from chart where id = new.chart_id;
    if new.code !~ pattern then
        raise exception 'account code % does not match chart mask %', new.code, pattern;
    end if;
    return new;
end $$;

create trigger account_check_code before insert or update on account
    for each row execute function account_check_code();

-- Activation and local overrides per entity.
create table entity_account (
    entity_id  bigint  not null references entity (id),
    account_id bigint  not null references account (id),
    local_name text,
    is_blocked boolean not null default false,
    primary key (entity_id, account_id)
);

-- Operational -> statutory / group mappings, per ledger and entity, effective-dated.
create table account_mapping (
    id                bigint generated always as identity primary key,
    source_account_id bigint not null references account (id),
    target_account_id bigint not null,
    target_chart_id   bigint not null,
    ledger_id         bigint references ledger (id),   -- null = all ledgers
    entity_id         bigint references entity (id),   -- null = all entities
    valid_from        date   not null,
    valid_to          date,
    foreign key (target_account_id, target_chart_id) references account (id, chart_id),
    check (valid_to is null or valid_to >= valid_from),
    exclude using gist (
        source_account_id with =,
        target_chart_id with =,
        (coalesce(ledger_id, 0)) with =,
        (coalesce(entity_id, 0)) with =,
        daterange(valid_from, valid_to, '[]') with &&
    )
);

-- ---------------------------------------------------------------------------
-- Reporting hierarchies (financial statement versions), independent of numbering.
-- ---------------------------------------------------------------------------
create type report_kind as enum (
    'BALANCE_SHEET', 'PL_BY_NATURE', 'PL_BY_FUNCTION', 'CASH_FLOW', 'MANAGEMENT', 'STATUTORY', 'TAX'
);

create table report_structure (
    id   bigint generated always as identity primary key,
    code text        not null unique,
    name text        not null,
    kind report_kind not null
);

create table report_node (
    id           bigint generated always as identity primary key,
    structure_id bigint  not null references report_structure (id),
    parent_id    bigint references report_node (id),
    code         text    not null,
    name         text    not null,
    sort_order   int     not null default 0,
    sign_flip    boolean not null default false,   -- show credits as positive
    unique (structure_id, code)
);

-- Leaf nodes point to account code ranges of a chart.
create table report_node_account_range (
    node_id   bigint not null references report_node (id),
    chart_id  bigint not null references chart (id),
    from_code text   not null,
    to_code   text   not null,
    primary key (node_id, chart_id, from_code),
    check (from_code <= to_code)
);
