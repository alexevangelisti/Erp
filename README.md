# ERP pilot: accounting core

Real-time general ledger: every posting is immediately visible in the trial balance,
P&L, balance sheet and cash flow. Design decisions are in
[`docs/design/accounting/01-ledger-coa-dimensions.md`](docs/design/accounting/01-ledger-coa-dimensions.md).

| Part | Stack | Path |
|---|---|---|
| Database | PostgreSQL 16 | `backend/migrations`, `backend/seeds` |
| Backend | Rust (axum, sqlx, rust_decimal) | `backend/` |
| Frontend | TypeScript, React, Vite | `frontend/` |

## Run it locally

Prerequisites: Rust (stable), Node 20+, and PostgreSQL 16 (or Docker).

```bash
# 1. Database
docker compose up -d                      # or use a local PostgreSQL with user/password erp/erp
export DATABASE_URL=postgres://erp:erp@localhost:5432/erp

# 2. API (runs migrations on start), on http://127.0.0.1:8080
cd backend
cargo run -p erp-api

# 3. Demo data (once, in another terminal)
psql "$DATABASE_URL" -f backend/seeds/dev_seed.sql

# 4. UI on http://localhost:5173 (proxies /api to the backend)
cd frontend
npm install
npm run dev
```

In the UI, open **New entry** and use the example buttons (purchase invoice, sales invoice,
payment, JV cost) to post, then look at **Statements** and **Journal**.

## Tests

```bash
cd backend
DATABASE_URL=postgres://erp:erp@localhost:5432/erp cargo test   # domain + integration tests
cd ../frontend && npm run typecheck
```

Integration tests create a temporary database per test, so the user in `DATABASE_URL`
needs permission to create databases.

## Backend layout

| Crate | Role |
|---|---|
| `erp-domain` | Pure accounting rules: validated codes, journal entry validation, currency conversion and rounding. No I/O. Property-tested. |
| `erp-db` | Posting engine (the only journal writer), reversals, real-time reports, master-data lookups. |
| `erp-api` | HTTP API (axum). |

### API

| Method | Path | Purpose |
|---|---|---|
| GET | `/api/health` | Liveness + database check |
| GET | `/api/entities`, `/api/ledgers`, `/api/accounts`, `/api/dimension-values` | Master data |
| POST | `/api/journal-entries` | Post an entry (body: `EntryDraft`, signed amounts) |
| GET | `/api/journal-entries?entity=&ledger=&limit=` | Recent entries |
| GET | `/api/journal-entries/{id}` | Entry with lines, dimension codes and derivation trace |
| POST | `/api/journal-entries/{id}/reverse` | Reverse (`posting_date`, `reason_code`, `created_by`) |
| GET | `/api/reports/trial-balance?entity=&ledger=&year=&period_from=&period_to=` | Trial balance |
| GET | `/api/reports/summary?entity=&ledger=&year=&period_to=` | P&L and balance sheet headline |
| GET | `/api/reports/cash-flow?entity=&ledger=&year=&period_from=&period_to=` | Direct-method cash flow |

Rejected postings return HTTP 422 with `{"error":"rejected","message":"..."}`.

Example:

```bash
curl -X POST localhost:8080/api/journal-entries -H 'content-type: application/json' -d '{
  "entity": "IT0001", "ledger": "IFRS", "document_type": "PI",
  "document_date": "2026-11-05", "posting_date": "2026-11-05",
  "currency": "EUR", "created_by": "me",
  "lines": [
    {"account": "6210100000", "amount": "1000",  "dimensions": {"COST_CENTER": "MKT0000010"}},
    {"account": "1501000000", "amount": "220",   "tax_code": "V22"},
    {"account": "2101000000", "amount": "-1220", "dimensions": {"SUPPLIER": "P00000000123"}}
  ]}'
```
