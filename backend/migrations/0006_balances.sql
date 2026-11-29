-- 0006 Real-time balances (derived, D5).
-- Pilot: computed on read from journal lines, so always current and always
-- correct. At volume these views get backed by incrementally maintained
-- aggregate tables without changing their shape.

-- Lines expanded to every reporting ledger they count towards:
-- leading-ledger lines count in all ledgers, extension lines only in their own.
create view ledger_line as
select s.ledger_id as reporting_ledger_id, l.*
from journal_line l
join ledger_scope s on s.source_ledger_id = l.ledger_id;

-- Period balances by entity, reporting ledger, period and account.
create view period_balance as
select
    ll.entity_id,
    ll.reporting_ledger_id as ledger_id,
    ll.fiscal_year,
    ll.period_no,
    ll.account_id,
    sum(case when ll.amount_local > 0 then ll.amount_local else 0 end) as debit_local,
    sum(case when ll.amount_local < 0 then -ll.amount_local else 0 end) as credit_local,
    sum(ll.amount_local) as balance_local,
    sum(ll.amount_group) as balance_group,
    count(*) as line_count
from ledger_line ll
group by 1, 2, 3, 4, 5;
