// Typed client for the Rust API. Amounts travel as strings (exact decimals);
// they are only converted to numbers for display formatting.

export type Amount = string;

export interface Entity { code: string; name: string; country: string; local_currency: string }
export interface Ledger { code: string; name: string; kind: string; standard: string; base_ledger: string | null }
export interface Account {
  code: string; name: string; account_type: string;
  control_source: string | null; tax_rule: string; is_cash: boolean;
}
export interface DimensionValue { dimension: string; code: string; name: string }

export interface TrialBalanceRow {
  account_code: string; account_name: string; account_type: string;
  debit: Amount; credit: Amount; balance: Amount;
}
export interface Summary {
  revenue: Amount; expenses: Amount; net_income: Amount;
  assets: Amount; liabilities: Amount; equity: Amount; balanced: boolean;
}
export interface CashFlowRow { section: string | null; category_code: string | null; category_name: string | null; amount: Amount }

export interface EntrySummary {
  id: number; entity: string; ledger: string; fiscal_year: number; period_no: number;
  entry_number: number; document_type: string; document_date: string; posting_date: string;
  header_text: string | null; reason_code: string | null; total_debit: Amount; currency: string;
  reversal_of_entry_id: number | null; reversed_by_entry_id: number | null;
  created_by: string; posted_at: string;
}
export interface EntryLine {
  line_no: number; account_code: string; account_name: string; dc: "D" | "C";
  amount_tx: Amount; currency_tx: string; amount_local: Amount; amount_group: Amount;
  tax_code: string | null; line_text: string | null;
  dimensions: Record<string, string>;
  derivation_trace: Record<string, { value: string; origin: { source: string; from?: string; value?: string } }> | null;
}
export interface EntryDetail extends EntrySummary { lines: EntryLine[] }

export interface LineDraft {
  account: string; amount: Amount; tax_code?: string; line_text?: string;
  dimensions: Record<string, string>;
}
export interface EntryDraft {
  entity: string; ledger: string; document_type: string;
  document_date: string; posting_date: string; currency: string;
  reason_code?: string; header_text?: string; created_by: string;
  lines: LineDraft[];
}
export interface PostedEntry {
  id: number; entity: string; ledger: string; fiscal_year: number;
  period_no: number; entry_number: number; replayed: boolean;
}

export class ApiError extends Error {}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    ...init,
    headers: { "content-type": "application/json", ...(init?.headers ?? {}) },
  });
  const text = await res.text();
  const body = text ? JSON.parse(text) : null;
  if (!res.ok) throw new ApiError(body?.message ?? `${res.status} ${res.statusText}`);
  return body as T;
}

export interface ReportParams { entity: string; ledger: string; year: number; period_to: number }

const qs = (p: Record<string, string | number | undefined>) =>
  new URLSearchParams(
    Object.entries(p).filter(([, v]) => v !== undefined).map(([k, v]) => [k, String(v)]),
  ).toString();

export const api = {
  entities: () => request<Entity[]>("/api/entities"),
  ledgers: () => request<Ledger[]>("/api/ledgers"),
  accounts: () => request<Account[]>("/api/accounts"),
  dimensionValues: () => request<DimensionValue[]>("/api/dimension-values"),
  trialBalance: (p: ReportParams) =>
    request<TrialBalanceRow[]>(`/api/reports/trial-balance?${qs({ ...p, period_from: 1 })}`),
  summary: (p: ReportParams) => request<Summary>(`/api/reports/summary?${qs({ ...p })}`),
  cashFlow: (p: ReportParams) =>
    request<CashFlowRow[]>(`/api/reports/cash-flow?${qs({ ...p, period_from: 1 })}`),
  entries: (entity: string, ledger?: string) =>
    request<EntrySummary[]>(`/api/journal-entries?${qs({ entity, ledger, limit: 100 })}`),
  entry: (id: number) => request<EntryDetail>(`/api/journal-entries/${id}`),
  post: (draft: EntryDraft) =>
    request<PostedEntry>("/api/journal-entries", { method: "POST", body: JSON.stringify(draft) }),
  reverse: (id: number, posting_date: string, reason_code: string, created_by: string) =>
    request<PostedEntry>(`/api/journal-entries/${id}/reverse`, {
      method: "POST",
      body: JSON.stringify({ posting_date, reason_code, created_by }),
    }),
};
