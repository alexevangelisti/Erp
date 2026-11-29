-- 0005 Universal journal: header + thick lines (D1, D5, D8).
-- The posting engine is the only writer, but the database enforces the
-- invariants that must never break: balance, open period, immutability,
-- gapless numbering.

create type source_module as enum ('GL', 'AR', 'AP', 'FA', 'INV', 'PAY', 'JV', 'CONS');

create table document_type (
    code           text          primary key check (code ~ '^[A-Z]{2}$'),
    name           text          not null,
    source_module  source_module not null,
    manual_allowed boolean       not null default false,
    reason_required boolean      not null default false
);

insert into document_type (code, name, source_module, manual_allowed, reason_required) values
    ('JE', 'Manual journal entry',      'GL',  true,  true),
    ('RV', 'Reversal',                  'GL',  true,  true),
    ('AC', 'Accrual / deferral',        'GL',  true,  false),
    ('OB', 'Opening balance',           'GL',  true,  true),
    ('YE', 'Year-end close',            'GL',  false, false),
    ('AL', 'Allocation',                'GL',  false, false),
    ('FX', 'FX revaluation',            'GL',  false, false),
    ('SI', 'Sales invoice',             'AR',  false, false),
    ('SC', 'Sales credit note',         'AR',  false, false),
    ('PI', 'Purchase invoice',          'AP',  false, false),
    ('PC', 'Purchase credit note',      'AP',  false, false),
    ('PY', 'Payment',                   'PAY', false, false),
    ('DP', 'Depreciation',              'FA',  false, false),
    ('IM', 'Inventory movement',        'INV', false, false),
    ('JB', 'JV partner distribution',   'JV',  false, false),
    ('CC', 'JV cash call',              'JV',  false, false);

-- ---------------------------------------------------------------------------
-- Gapless numbering per entity + ledger + fiscal year.
-- The counter row is locked until commit; a rollback also rolls back the number.
-- ---------------------------------------------------------------------------
create table entry_number_counter (
    entity_id   bigint not null references entity (id),
    ledger_id   bigint not null references ledger (id),
    fiscal_year int    not null,
    last_number bigint not null,
    primary key (entity_id, ledger_id, fiscal_year)
);

create function next_entry_number(p_entity bigint, p_ledger bigint, p_year int)
returns bigint language sql as $$
    insert into entry_number_counter (entity_id, ledger_id, fiscal_year, last_number)
    values (p_entity, p_ledger, p_year, 1)
    on conflict (entity_id, ledger_id, fiscal_year)
    do update set last_number = entry_number_counter.last_number + 1
    returning last_number;
$$;

-- ---------------------------------------------------------------------------
-- Journal entry header (design 7.1)
-- ---------------------------------------------------------------------------
create table journal_entry (
    id                   bigint generated always as identity primary key,
    entity_id            bigint        not null references entity (id),
    ledger_id            bigint        not null references ledger (id),
    fiscal_year          int           not null,
    period_no            smallint      not null,
    entry_number         bigint        not null,
    document_type        text          not null references document_type (code),
    source_module        source_module not null,
    reason_code          text,
    document_date        date          not null,
    posting_date         date          not null,
    vat_date             date,
    posted_at            timestamptz   not null default now(),
    source_document_type text,
    source_document_id   bigint,
    external_reference   text check (length(external_reference) <= 35),
    einvoice_id          text,
    vat_register         text,
    vat_protocol_number  text,
    batch_id             text,
    idempotency_key      text unique,
    transaction_currency char(3)       not null references currency (code),
    rate_type            text          not null default 'SPOT',
    rate_to_local        numeric(19,10) not null check (rate_to_local > 0),
    rate_to_group        numeric(19,10) not null check (rate_to_group > 0),
    reversal_of_entry_id bigint unique references journal_entry (id),
    reversed_by_entry_id bigint unique references journal_entry (id),
    template_id          bigint,
    header_text          text,
    created_by           text          not null,
    approved_by          text,
    approved_at          timestamptz,
    source_system        text          not null default 'ERP',
    posting_rule_version text,
    foreign key (entity_id, fiscal_year, period_no)
        references fiscal_period (entity_id, fiscal_year, period_no),
    unique (entity_id, ledger_id, fiscal_year, entry_number),
    -- target for the line foreign key: lines must agree with their header
    unique (id, entity_id, ledger_id, fiscal_year, period_no, posting_date),
    check (reversal_of_entry_id is null or reason_code is not null)
);

create index journal_entry_entity_date on journal_entry (entity_id, posting_date);
create index journal_entry_source_doc on journal_entry (source_document_type, source_document_id)
    where source_document_id is not null;

-- Period must be open for this ledger; posting date must fall in the period.
create function journal_entry_check_period() returns trigger language plpgsql as $$
declare
    p fiscal_period%rowtype;
    y fiscal_year%rowtype;
    st period_status;
    dt document_type%rowtype;
begin
    select * into p from fiscal_period
     where entity_id = new.entity_id and fiscal_year = new.fiscal_year and period_no = new.period_no;
    select * into y from fiscal_year
     where entity_id = new.entity_id and fiscal_year = new.fiscal_year;

    if p.is_special then
        if new.posting_date not between y.start_date and y.end_date then
            raise exception 'posting date % outside fiscal year %', new.posting_date, new.fiscal_year;
        end if;
    elsif new.posting_date not between p.start_date and p.end_date then
        raise exception 'posting date % outside period %/%', new.posting_date, new.fiscal_year, new.period_no;
    end if;

    select status into st from period_ledger_status
     where entity_id = new.entity_id and fiscal_year = new.fiscal_year
       and period_no = new.period_no and ledger_id = new.ledger_id;
    if st is null or st = 'CLOSED' then
        raise exception 'period %/% is closed for ledger %', new.fiscal_year, new.period_no, new.ledger_id;
    end if;

    select * into dt from document_type where code = new.document_type;
    if dt.source_module <> new.source_module then
        raise exception 'document type % belongs to module %, not %', dt.code, dt.source_module, new.source_module;
    end if;
    if dt.reason_required and new.reason_code is null then
        raise exception 'document type % requires a reason code', dt.code;
    end if;
    return new;
end $$;

create trigger journal_entry_check_period before insert on journal_entry
    for each row execute function journal_entry_check_period();

-- Posted entries are immutable. The only permitted change is linking the reversal.
create function journal_entry_immutable() returns trigger language plpgsql as $$
begin
    if tg_op = 'DELETE' then
        raise exception 'journal entries cannot be deleted; post a reversal';
    end if;
    if old.reversed_by_entry_id is null and new.reversed_by_entry_id is not null
       and (to_jsonb(old) - 'reversed_by_entry_id') = (to_jsonb(new) - 'reversed_by_entry_id') then
        return new;
    end if;
    raise exception 'journal entries are immutable; post a reversal';
end $$;

create trigger journal_entry_immutable before update or delete on journal_entry
    for each row execute function journal_entry_immutable();

-- ---------------------------------------------------------------------------
-- Journal line: the thick universal line (design 5 and 7.2).
-- Signed amounts: positive = debit, negative = credit. dc is derived.
-- Mutable state (clearing, dunning, bank / IC matching) lives in separate tables.
-- ---------------------------------------------------------------------------
create table journal_line (
    entry_id     bigint        not null,
    line_no      int           not null check (line_no > 0),
    -- copied from header, enforced by composite FK; used for partitioning and balances
    entity_id    bigint        not null,
    ledger_id    bigint        not null,
    fiscal_year  int           not null,
    period_no    smallint      not null,
    posting_date date          not null,

    account_id   bigint        not null references account (id),

    -- amounts
    amount_tx    numeric(19,4) not null,
    currency_tx  char(3)       not null references currency (code),
    amount_local numeric(19,4) not null,
    amount_group numeric(19,4) not null,
    dc           char(1) generated always as (
                     case when amount_local > 0 or (amount_local = 0 and amount_tx >= 0) then 'D' else 'C' end
                 ) stored,
    quantity     numeric(19,6),
    uom          text,

    -- tax
    tax_code           text,
    tax_base_amount    numeric(19,4),
    tax_type           text,
    tax_jurisdiction   text,
    reverse_charge     boolean not null default false,
    split_payment      boolean not null default false,
    withholding_type   text,
    withholding_amount numeric(19,4),

    -- open items (immutable part; clearing/dunning state in open_item_state)
    due_date       date,
    payment_terms  text,
    payment_method text,

    -- periods
    service_start date,
    service_end   date,
    value_date    date,

    -- references and traceability
    source_document_line_id bigint,
    assignment              text check (length(assignment) <= 18),
    line_text               text,
    generated_by_rule       text,
    derivation_trace        jsonb,
    jv_distribution         boolean not null default false,
    jv_share_pct            numeric(9,6),
    allocation_run_id       bigint,

    -- organization / responsibility
    business_unit_id          bigint references dimension_value (id),
    cost_center_id            bigint references dimension_value (id),
    profit_center_id          bigint references dimension_value (id),
    segment_id                bigint references dimension_value (id),
    functional_area_id        bigint references dimension_value (id),
    -- partners
    customer_id               bigint references business_partner (id),
    supplier_id               bigint references business_partner (id),
    employee_id               bigint references business_partner (id),
    trading_partner_id        bigint references entity (id),
    shareholder_id            bigint references business_partner (id),
    -- product
    item_id                   bigint references dimension_value (id),
    service_id                bigint references dimension_value (id),
    -- location
    location_id               bigint references dimension_value (id),
    warehouse_id              bigint references dimension_value (id),
    country                   char(2) check (country ~ '^[A-Z]{2}$'),
    region_id                 bigint references dimension_value (id),
    -- project / asset / contract
    project_id                bigint references dimension_value (id),
    fixed_asset_id            bigint references dimension_value (id),
    contract_id               bigint references dimension_value (id),
    performance_obligation_id bigint references dimension_value (id),
    lease_id                  bigint references dimension_value (id),
    -- derived categories
    customer_group_id         bigint references dimension_value (id),
    supplier_group_id         bigint references dimension_value (id),
    item_category_id          bigint references dimension_value (id),
    -- cash
    house_bank_id             bigint references dimension_value (id),
    cf_category_id            bigint references cash_flow_category (id),
    -- other
    sales_channel_id          bigint references dimension_value (id),
    grant_id                  bigint references dimension_value (id),
    consolidation_unit_id     bigint references dimension_value (id),
    -- joint ventures
    joint_arrangement_id      bigint references joint_arrangement (id),
    jv_partner_id             bigint references business_partner (id),
    equity_group_id           bigint references equity_group (id),
    recoverability            recoverability,
    afe_id                    bigint references dimension_value (id),
    -- industry
    wbs_element_id            bigint references dimension_value (id),
    property_id               bigint references dimension_value (id),
    plant_id                  bigint references dimension_value (id),
    field_well_id             bigint references dimension_value (id),
    -- flexible tags
    dimension_set_id          bigint references dimension_set (id),

    primary key (entry_id, line_no, posting_date),
    foreign key (entry_id, entity_id, ledger_id, fiscal_year, period_no, posting_date)
        references journal_entry (id, entity_id, ledger_id, fiscal_year, period_no, posting_date),
    check (service_end is null or service_start is null or service_end >= service_start),
    check (sign(amount_tx) * sign(amount_local) >= 0),
    check (sign(amount_local) * sign(amount_group) >= 0)
) partition by range (posting_date);

-- Yearly partitions; create more with create_journal_line_partition(year).
create function create_journal_line_partition(p_year int) returns void language plpgsql as $$
begin
    execute format(
        'create table if not exists journal_line_%s partition of journal_line for values from (%L) to (%L)',
        p_year, make_date(p_year, 1, 1), make_date(p_year + 1, 1, 1));
end $$;

select create_journal_line_partition(y) from generate_series(2024, 2030) as y;
create table journal_line_default partition of journal_line default;

create index journal_line_balance_idx
    on journal_line (entity_id, ledger_id, fiscal_year, period_no, account_id);
create index journal_line_account_idx on journal_line (account_id, posting_date);
create index journal_line_customer_idx on journal_line (customer_id) where customer_id is not null;
create index journal_line_supplier_idx on journal_line (supplier_id) where supplier_id is not null;
create index journal_line_jv_idx on journal_line (joint_arrangement_id, jv_partner_id)
    where joint_arrangement_id is not null;
create index journal_line_project_idx on journal_line (project_id) where project_id is not null;

-- Lines are append-only.
create function journal_line_immutable() returns trigger language plpgsql as $$
begin
    raise exception 'journal lines are immutable; post a reversal';
end $$;

create trigger journal_line_immutable before update or delete on journal_line
    for each row execute function journal_line_immutable();

create function journal_block_truncate() returns trigger language plpgsql as $$
begin
    raise exception 'the journal cannot be truncated';
end $$;

create trigger journal_line_no_truncate before truncate on journal_line
    for each statement execute function journal_block_truncate();
create trigger journal_entry_no_truncate before truncate on journal_entry
    for each statement execute function journal_block_truncate();

-- Every entry must balance at commit, in local and group currency, and in
-- transaction currency when all lines share one currency.
create function journal_check_balanced(p_entry bigint, p_date date) returns void language plpgsql as $$
declare
    n int;
    s_local numeric;
    s_group numeric;
    s_tx numeric;
    n_ccy int;
begin
    select count(*), coalesce(sum(amount_local), 0), coalesce(sum(amount_group), 0),
           coalesce(sum(amount_tx), 0), count(distinct currency_tx)
      into n, s_local, s_group, s_tx, n_ccy
      from journal_line
     where entry_id = p_entry and posting_date = p_date;

    if n < 2 then
        raise exception 'journal entry % has % line(s); at least 2 required', p_entry, n;
    end if;
    if s_local <> 0 then
        raise exception 'journal entry % does not balance in local currency (difference %)', p_entry, s_local;
    end if;
    if s_group <> 0 then
        raise exception 'journal entry % does not balance in group currency (difference %)', p_entry, s_group;
    end if;
    if n_ccy = 1 and s_tx <> 0 then
        raise exception 'journal entry % does not balance in transaction currency (difference %)', p_entry, s_tx;
    end if;
end $$;

create function journal_entry_check_balanced() returns trigger language plpgsql as $$
begin
    perform journal_check_balanced(new.id, new.posting_date);
    return null;
end $$;

create function journal_line_check_balanced() returns trigger language plpgsql as $$
begin
    perform journal_check_balanced(new.entry_id, new.posting_date);
    return null;
end $$;

-- Header trigger catches entries without lines; line trigger catches lines
-- added later in another transaction.
create constraint trigger journal_entry_balanced
    after insert on journal_entry deferrable initially deferred
    for each row execute function journal_entry_check_balanced();

create constraint trigger journal_line_balanced
    after insert on journal_line deferrable initially deferred
    for each row execute function journal_line_check_balanced();

-- ---------------------------------------------------------------------------
-- Mutable state kept outside the append-only journal.
-- ---------------------------------------------------------------------------
create table open_item_state (
    entry_id            bigint   not null,
    line_no             int      not null,
    posting_date        date     not null,
    cleared_by_entry_id bigint references journal_entry (id),
    clearing_date       date,
    dunning_level       smallint not null default 0,
    dunning_block       text,
    payment_block       text,
    updated_at          timestamptz not null default now(),
    primary key (entry_id, line_no, posting_date),
    foreign key (entry_id, line_no, posting_date) references journal_line (entry_id, line_no, posting_date)
);

create type match_status as enum ('UNMATCHED', 'MATCHED', 'RECONCILED');

create table bank_match (
    entry_id         bigint       not null,
    line_no          int          not null,
    posting_date     date         not null,
    status           match_status not null default 'UNMATCHED',
    statement_ref    text,
    updated_at       timestamptz  not null default now(),
    primary key (entry_id, line_no, posting_date),
    foreign key (entry_id, line_no, posting_date) references journal_line (entry_id, line_no, posting_date)
);

create table ic_match (
    id             bigint generated always as identity primary key,
    status         match_status not null default 'MATCHED',
    created_at     timestamptz  not null default now()
);

create table ic_match_line (
    match_id     bigint not null references ic_match (id),
    entry_id     bigint not null,
    line_no      int    not null,
    posting_date date   not null,
    primary key (match_id, entry_id, line_no, posting_date),
    foreign key (entry_id, line_no, posting_date) references journal_line (entry_id, line_no, posting_date)
);
