-- 0004 Joint arrangements (operator / non-operator).
-- See design note section 6.

create type jv_role as enum ('OPERATOR', 'NON_OPERATOR');
create type jv_classification as enum ('JOINT_OPERATION', 'JOINT_VENTURE');
create type jv_industry as enum ('OIL_GAS', 'CONSTRUCTION', 'REAL_ESTATE', 'ENERGY', 'OTHER');
create type recoverability as enum ('BL', 'NB', 'OH', 'SR');   -- billable, non-billable, operator overhead, sole risk

create table joint_arrangement (
    id                  bigint generated always as identity primary key,
    code                text        not null unique check (code ~ '^[A-Z0-9]{1,10}$'),
    name                text        not null,
    entity_id           bigint      not null references entity (id),   -- our entity holding the interest
    our_role            jv_role     not null,
    operator_partner_id bigint references business_partner (id),      -- null when we are the operator
    industry            jv_industry not null,
    valid_from          date        not null,
    valid_to            date,
    check ((our_role = 'OPERATOR') = (operator_partner_id is null))
);

-- IFRS 11 classification can differ per ledger (local GAAP / tax may treat it differently).
create table joint_arrangement_classification (
    arrangement_id bigint            not null references joint_arrangement (id),
    ledger_id      bigint            not null references ledger (id),
    classification jv_classification not null,
    valid_from     date              not null,
    primary key (arrangement_id, ledger_id, valid_from)
);

create table equity_group (
    id             bigint generated always as identity primary key,
    arrangement_id bigint not null references joint_arrangement (id),
    code           text   not null check (code ~ '^[A-Z0-9]{1,6}$'),
    name           text   not null,
    unique (arrangement_id, code)
);

-- Shares per equity group, effective-dated. partner_id null = our own share.
create table equity_share (
    id              bigint generated always as identity primary key,
    equity_group_id bigint       not null references equity_group (id),
    partner_id      bigint references business_partner (id),
    share_pct       numeric(9,6) not null check (share_pct > 0 and share_pct <= 100),
    valid_from      date         not null
);

create unique index equity_share_unique
    on equity_share (equity_group_id, coalesce(partner_id, 0), valid_from);

-- Shares valid on each date must total 100%.
create function equity_share_check_total() returns trigger language plpgsql as $$
declare
    d date;
    total numeric;
begin
    for d in select distinct valid_from from equity_share where equity_group_id = new.equity_group_id loop
        select sum(s.share_pct) into total
        from equity_share s
        where s.equity_group_id = new.equity_group_id
          and s.valid_from = (
              select max(s2.valid_from) from equity_share s2
              where s2.equity_group_id = s.equity_group_id
                and coalesce(s2.partner_id, 0) = coalesce(s.partner_id, 0)
                and s2.valid_from <= d);
        if total <> 100 then
            raise exception 'equity group % shares total % on %, expected 100', new.equity_group_id, total, d;
        end if;
    end loop;
    return null;
end $$;

create constraint trigger equity_share_check_total
    after insert or update on equity_share
    deferrable initially deferred
    for each row execute function equity_share_check_total();

-- Billing rules (overhead, frequency) per arrangement.
create table jv_billing_rule (
    arrangement_id   bigint       not null references joint_arrangement (id),
    valid_from       date         not null,
    billing_currency char(3)      not null references currency (code),
    frequency        text         not null default 'MONTHLY' check (frequency in ('MONTHLY', 'QUARTERLY')),
    overhead_pct     numeric(9,6) not null default 0,
    primary key (arrangement_id, valid_from)
);
