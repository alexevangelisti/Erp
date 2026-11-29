-- 0001 Reference data: currencies, entities, ledgers, fiscal calendar.
-- See docs/design/accounting/01-ledger-coa-dimensions.md (D3, D6, D8).

create extension if not exists btree_gist;

-- ---------------------------------------------------------------------------
-- Currencies
-- ---------------------------------------------------------------------------
create table currency (
    code        char(3)  primary key check (code ~ '^[A-Z]{3}$'),
    name        text     not null,
    minor_units smallint not null default 2 check (minor_units between 0 and 4)
);

-- ---------------------------------------------------------------------------
-- Group configuration (single row)
-- ---------------------------------------------------------------------------
create table group_config (
    id             boolean primary key default true check (id),
    group_currency char(3) not null references currency (code)
);

-- ---------------------------------------------------------------------------
-- Legal entities (unlimited)
-- ---------------------------------------------------------------------------
create table entity (
    id             bigint generated always as identity primary key,
    code           text    not null unique check (code ~ '^[A-Z0-9]{1,6}$'),
    name           text    not null,
    country        char(2) not null check (country ~ '^[A-Z]{2}$'),
    local_currency char(3) not null references currency (code),
    valid_from     date    not null,
    valid_to       date,
    check (valid_to is null or valid_to >= valid_from)
);

-- ---------------------------------------------------------------------------
-- Ledgers: one leading ledger + extension ledgers holding only differences (D3)
-- ---------------------------------------------------------------------------
create type ledger_kind as enum ('LEADING', 'EXTENSION');
create type accounting_standard as enum ('IFRS', 'LOCAL_GAAP', 'MANAGEMENT', 'REPORTING', 'TAX');

create table ledger (
    id             bigint generated always as identity primary key,
    code           text                not null unique check (code ~ '^[A-Z0-9_]{1,10}$'),
    name           text                not null,
    kind           ledger_kind         not null,
    standard       accounting_standard not null,
    base_ledger_id bigint references ledger (id),
    check ((kind = 'LEADING') = (base_ledger_id is null))
);

-- Pilot: exactly one leading ledger for the group.
create unique index ledger_single_leading on ledger (kind) where kind = 'LEADING';

create function ledger_check_base() returns trigger language plpgsql as $$
begin
    if new.base_ledger_id is not null and not exists (
        select 1 from ledger where id = new.base_ledger_id and kind = 'LEADING'
    ) then
        raise exception 'extension ledger % must be based on the leading ledger', new.code;
    end if;
    return new;
end $$;

create trigger ledger_check_base before insert or update on ledger
    for each row execute function ledger_check_base();

-- Which posted ledgers count towards each reporting ledger:
-- a ledger always includes itself; an extension also includes its base (leading + deltas).
create view ledger_scope as
select l.id as ledger_id, l.id as source_ledger_id from ledger l
union all
select l.id, l.base_ledger_id from ledger l where l.base_ledger_id is not null;

-- ---------------------------------------------------------------------------
-- Fiscal calendar, per entity. Periods 13-16 are special year-end periods.
-- ---------------------------------------------------------------------------
create table fiscal_year (
    entity_id   bigint not null references entity (id),
    fiscal_year int    not null,
    start_date  date   not null,
    end_date    date   not null,
    primary key (entity_id, fiscal_year),
    check (end_date > start_date)
);

create table fiscal_period (
    entity_id   bigint   not null,
    fiscal_year int      not null,
    period_no   smallint not null check (period_no between 1 and 16),
    start_date  date     not null,
    end_date    date     not null,
    is_special  boolean  not null default false,
    primary key (entity_id, fiscal_year, period_no),
    foreign key (entity_id, fiscal_year) references fiscal_year (entity_id, fiscal_year),
    check (end_date >= start_date),
    check (is_special = (period_no > 12))
);

create type period_status as enum ('OPEN', 'SOFT_CLOSED', 'CLOSED');

-- Status per entity + period + ledger. A missing row means CLOSED.
create table period_ledger_status (
    entity_id   bigint        not null,
    fiscal_year int           not null,
    period_no   smallint      not null,
    ledger_id   bigint        not null references ledger (id),
    status      period_status not null,
    changed_at  timestamptz   not null default now(),
    changed_by  text          not null,
    primary key (entity_id, fiscal_year, period_no, ledger_id),
    foreign key (entity_id, fiscal_year, period_no)
        references fiscal_period (entity_id, fiscal_year, period_no)
);
