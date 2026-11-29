# Accounting core: ledger, COA and dimensions

Status: **agreed direction** (pilot design). Items marked *Proposed* still need confirmation.
Terminology: **COA** = chart of accounts.

---

## 1. Goals

- Automatic GL posting from every source document (no manual re-keying).
- Real-time P&L, balance sheet and cash flow as transactions are recorded ("continuous close").
- Unlimited legal entities; consolidation delivered as a **separate add-on application**.
- Multiple accounting standards: local GAAP, IFRS, management, reporting standard, tax.
- Pilot volume: thousands of lines/month; design must scale to millions/month.
- Joint venture accounting as **operator** or **non-operator**, for energy, construction,
  real estate and oil & gas.

## 2. Key decisions

| # | Decision | Rationale |
|---|---|---|
| D1 | **Thick universal journal**: one journal-line table is the single book of record, carrying all dimensions. | No GL↔subledger↔CO reconciliation; real-time reporting by any dimension; full drill-down. |
| D2 | Subledgers (AR, AP, FA, inventory, payroll) are **operational documents**, not separate books. They post through **one posting engine**. | One source of truth; consistent validation. |
| D3 | **Leading ledger + extension ledgers** for parallel standards. Extension ledgers hold **only the differences**; balance = leading + deltas. | Avoids duplicating every posting per standard. |
| D4 | Management accounting is mostly **dimensions on the leading ledger**; a management extension ledger only for allocations, transfer-pricing views, imputed costs. | Keeps management figures reconciled to statutory by construction. |
| D5 | Journal is **append-only**; corrections are reversals. Balances are **derived** (incremental aggregates / materialized views). | Auditability; avoids lock contention on balance rows. |
| D6 | Consolidation is **out of the core**. The core must supply: trading partner on IC lines, group currency amount, group COA mapping, stable period-balance read API. | Clean separation; add-on keeps its own consolidation journal. |
| D7 | **PostgreSQL** for pilot and production. Production path: managed Postgres (RDS/Aurora, Azure, Cloud SQL/AlloyDB) → Citus or YugabyteDB/CockroachDB if horizontal scale needed → optional ClickHouse/DuckDB replica for analytics. | ACID, constraints, partitioning, JSONB, free; no engine migration. |
| D8 | Journal partitioned by **fiscal period** from day one. | Cheap now, essential at volume. |
| D9 | Codes are labels; lines reference **internal IDs**. Segment lengths/patterns are **configurable masks**, not hard-coded. | Renaming and re-sizing without touching posted data. |

## 3. Chart of accounts (COA)

### 3.1 Principle
The natural account says only **what** happened. Who/where/what-for lives in separate
dimensions. No concatenated "smart" account strings.

### 3.2 Natural account code: 10 digits, numeric

```
 6   2   10   10   00   00
 │   │   │    │    │    └─ Detail (2)
 │   │   │    │    └────── Sub-account (2)
 │   │   │    └─────────── Account (2)
 │   │   └──────────────── Sub-group (2)
 │   └──────────────────── Group (1)
 └──────────────────────── Class (1)
```

- Example: `6210100000` = Advertising agency services.
- Stored as fixed-length `text` (leading zeros), validated by mask `^[1-9][0-9]{9}$`.
- Digits aid humans and ranges only; **code never parses digits for logic** — behaviour comes
  from account attributes.

| Class | Meaning |
|---|---|
| 1 | Assets |
| 2 | Liabilities |
| 3 | Equity |
| 4 | Revenue |
| 5 | Cost of sales |
| 6 | Operating expenses |
| 7 | Other income / expense (financial, FX) |
| 8 | Income taxes |
| 9 | Statistical / memo |

### 3.3 Account attributes
- Identity: code, multilingual name, validity dates, status.
- Classification: type (asset/liability/equity/revenue/expense/statistical), normal balance,
  BS/P&L, posting vs header.
- Posting control: control account source (AR/AP/FA/INV), manual posting allowed, open-item management.
- Currency: fixed currency, FX revaluation flag and rate type.
- Tax: tax code required/optional/forbidden.
- Intercompany: trading partner required.
- Close: retained-earnings target account.
- Cash flow: default cash-flow category; cash/cash-equivalent flag.
- Dimension rules: per dimension required/optional/forbidden.

### 3.4 Layers
1. **Operational COA** — one global chart all entities post to.
2. **Local statutory COAs** — mappings (many-to-one, per ledger, effective-dated), not separate books.
3. **Group reporting COA** — mapping used by the consolidation add-on.

Per entity: account activation and local overrides (name, block, statutory mapping).

### 3.5 Reporting hierarchies
Configurable trees over accounts/ranges, independent of numbering: P&L by nature / by function
(IAS 1), BS current/non-current, cash flow (indirect by mapping, direct by category),
management P&L, statutory and tax layouts.

## 4. Business partner master

One partner per legal/natural person. Code: **12 alphanumeric** (`P00000004512`).
Roles: customer, supplier, employee, group entity (trading partner), JV partner,
investor/shareholder, investee, bank, tax authority/government.

## 5. Dimensions (posting key)

All lengths are configurable maxima. Codes: uppercase `A–Z`, `0–9`; `-` allowed only where noted.

### 5.1 Core and standard dimensions

| # | Group | Segment | Max len | Type | Example | Rule |
|---|---|---|---|---|---|---|
| 1 | Organization | Entity | 6 | Alnum | `IT0001` | Always |
| 2 | | Business unit | 6 | Alnum | `BU0010` | Always (derived) |
| 3 | Account | Natural account | 10 | **Numeric** | `4101000000` | Always |
| 4 | Responsibility | Cost center | 10 | Alnum | `MKT0000010` | Required for expense classes |
| 5 | | Profit center | 10 | Alnum | `PC00000100` | Derived |
| 6 | | Segment (IFRS 8) | 6 | Alnum | `SEGEU1` | Derived |
| 7 | | Functional area | 4 | Alnum | `PROD`, `SALE`, `ADMN`, `RND` | Derived; needed for P&L by function |
| 8 | Partner | Customer | 12 | Partner code | `P00000004512` | Customer-related accounts |
| 9 | | Supplier | 12 | Partner code | `P00000000123` | Supplier-related accounts |
| 10 | | Employee | 12 | Partner code | `P00000000789` | Payroll, expenses |
| 11 | | Trading partner (IC) | 6 | Entity format | `US0002` | IC accounts |
| 12 | | Shareholder / investee | 12 | Partner code | `P00000000901` | Equity & investment accounts |
| 13 | Product | Item / product | 20 | Alnum + `-` | `SW-CORE-ENT-01` | Revenue, COGS, inventory |
| 14 | | Service / activity | 10 | Alnum | `SRV0000020` | Service revenue/cost |
| 15 | Location | Location / site | 10 | Alnum | `MIL0000001` | Sites, offices |
| 16 | | Warehouse | 10 | Alnum | `WH00000012` | Inventory |
| 17 | | Country / region | 3 + 6 | ISO 3166 + code | `ITA` / `LOM` | Derived |
| 18 | Project & asset | Project / work order | 15 | Alnum + `-` | `PRJ-2026-00014` | Optional / by account |
| 19 | | Fixed asset | 12 | Alnum | `FA0000004521` | FA accounts |
| 20 | | Contract | 15 | Alnum + `-` | `CTR-2026-00088` | IFRS 15 / IFRS 16 |
| 21 | | Performance obligation | 15 | Alnum + `-` | `POB-2026-00088-01` | IFRS 15 |
| 22 | Categories (derived, stored) | Customer group | 10 | Alnum | `RETAIL` | From customer |
| 23 | | Supplier group | 10 | Alnum | `MKTAGENCY` | From supplier |
| 24 | | Item category | 10 | Alnum | `SOFTWARE` | From item |
| 25 | Cash | House bank / bank account | 10 | Alnum | `BNK0000003` | Cash accounts |
| 26 | | Cash-flow category | 6 | Alnum | `OPR010` | Derived on cash lines |
| 27 | Other | Sales channel / market | 6 | Alnum | `WEB001` | Optional |
| 28 | | Grant / public funding | 12 | Alnum | `GRT000000004` | IAS 20 |

### 5.2 Joint venture dimensions

| # | Segment | Max len | Type | Example | Rule |
|---|---|---|---|---|---|
| 29 | Joint arrangement (JV) | 10 | Alnum | `JV00000012` | All JV lines |
| 30 | JV partner | 12 | Partner code | `P00000000077` | Partner share, billing, cash calls |
| 31 | Equity group | 6 | Alnum | `EG0001` | Derived from JV + cost type, or entered |
| 32 | Recoverability | 2 | Code list | `BL` billable, `NB` non-billable, `OH` operator overhead, `SR` sole risk | JV cost lines |
| 33 | AFE / budget authorization | 15 | Alnum + `-` | `AFE-2026-00031` | JV capex |

### 5.3 Industry dimensions (*Proposed*, to confirm)

| Industry | Segment | Max len | Example | Why |
|---|---|---|---|---|
| Construction | WBS element | 24 | `PRJ-2026-00014.02.03` | Cost-to-complete, IFRS 15 over-time revenue, consortium billing |
| Real estate | Property / building / unit | 15 | `PRP0012-B01-U014` | Rent roll, service charges, IAS 40, co-investment splits |
| Energy | Plant / generation asset | 12 | `PLT000000007` | Jointly-owned plants, SPVs, capacity shares, PPAs |
| Oil & gas | Field / license / well | 15 | `FLD0003-WL0021` | JIB, lifting entitlements, decommissioning |
| All | Production / volume (quantity + UoM) | — | `MWh`, `bbl`, `m²` | Unit cost, entitlement, allocations |

### 5.4 Flexible tags
User-defined dimension types and values, stored as a **dimension set ID** (each unique
combination stored once; line holds the ID). Value max length 20.

### 5.5 Dimension governance (enforced by the posting engine)
1. Account-based rules: required / optional / forbidden per account or range.
2. Defaults from master data (customer → segment, item → product, employee → cost center).
3. Derivation chains (cost center → profit center → segment → functional area).
4. Valid combinations (cross-validation).
5. Effective dating of values.
6. Hierarchies on values for roll-ups.
7. Re-orgs never rewrite posted lines; restatement via dated hierarchies/mappings in reporting.

### 5.6 Storage
- Core + standard dimensions: typed, indexed FK columns on `journal_line`.
- Flexible tags: `dimension_set_id`.
- Real-time balances aggregate core + a chosen subset (entity, ledger, account, profit center,
  segment, customer, item, location, JV). Rare dimensions are queried from lines.
- UI shows only the segments relevant to each account; the concatenated display string
  (`IT0001.4101000000.-.PC00000100…`) is for display/import only, never stored or parsed.

## 6. Joint venture accounting

### 6.1 Master data
- **Joint arrangement**: code, our role (operator / non-operator), operator partner, dates,
  IFRS 11 classification (joint operation / joint venture) **per ledger**.
- **Equity groups**: partner % shares, effective-dated; multiple per JV (e.g. exploration vs production).
- **Billing rules**: overhead rates, frequency, currency, carried interest, sole-risk penalties.
- **AFEs / approved budgets** per JV.

### 6.2 Operator flow
1. Costs posted **gross** (100%) with JV, equity group, recoverability.
2. Posting engine generates the **partner distribution** at the same moment:
   Dr receivable from JV partner (per partner) / Cr cost recovered → net own share visible in real time.
3. **Cash calls**: advances to `24xx Cash-call advances` per JV partner, cleared against billings.
4. **Joint-interest billing statement** per partner from JV + JV partner lines.

### 6.3 Non-operator flow
1. Receive operator billing statement; post **own share** by cost category.
2. Cr payable to operator; clear against own cash-call advances.

### 6.4 Industry specifics (*Proposed*)
- **Oil & gas**: AFEs, overhead schedules, cash calls, carried interest, sole risk,
  over/under-lift of production entitlements, decommissioning provisions.
- **Construction**: consortia / joint contracts (e.g. Italian ATI/RTI), WBS-based cost-to-complete,
  IFRS 15 over-time revenue, retentions, partner billing per contract share.
- **Real estate**: property SPVs and co-investment, rent roll and service charges, IAS 40
  investment property, partner distributions.
- **Energy**: jointly owned plants and SPVs, capacity/offtake shares, PPAs, production-based allocation.

### 6.5 Consolidation link
Ownership % + method per entity per ledger, effective-dated: subsidiary (full + NCI),
joint operation (proportionate), joint venture / associate (equity method), investment (fair value).
Incorporated JVs are separate entities in the system.

## 7. Header / line attributes (non-dimension)
- Dates: document, posting, **VAT date**, value date, **service period start/end**.
- Tax: tax code, jurisdiction, withholding type, reverse charge, e-invoice ID (SDI, Peppol).
- Currencies: transaction, local, group, optional per-ledger; rate type and rate.
- Quantity + unit of measure.
- Open items: payment terms, due date, dunning level, clearing document.
- Audit: source system, user, approval, reason code, reversal link, source document link.

## 8. Example: sales invoice (IT0001, Milan)
10 licenses, €10,000 + 22% VAT, cost €6,000.

| Line | Account | Key dimensions | Debit | Credit |
|---|---|---|---|---|
| 1 | `1401000000` Trade receivables | customer, location, customer group | 12,200 | |
| 2 | `4101000000` Product sales | customer, item, contract, location, groups | | 10,000 |
| 3 | `2302000000` Output VAT | customer, location, VAT code V22 | | 2,200 |
| 4 | `5101000000` COGS | customer, item, location, qty 10 | 6,000 | |
| 5 | `1301000000` Inventory | item, warehouse, qty −10 | | 6,000 |

## 9. Open questions
1. Backend language for the pilot.
2. Confirm industry dimensions in §5.3 (WBS, property, plant, field/well).
3. Operator JV books: inside own entity, or a separate JV entity in the system (per JV)?
4. Leading ledger: IFRS or local GAAP?
5. Need to align class layout with a specific local statutory COA (e.g. Italian piano dei conti)?
