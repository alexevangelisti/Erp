import { useEffect, useState } from "react";
import { api, type CashFlowRow, type ReportParams, type Summary, type TrialBalanceRow } from "./api";
import { isZero, money, sumAmounts } from "./format";

interface Props { params: ReportParams; version: number; currency?: string }

export function Statements({ params, version, currency }: Props) {
  const [summary, setSummary] = useState<Summary | null>(null);
  const [tb, setTb] = useState<TrialBalanceRow[]>([]);
  const [cf, setCf] = useState<CashFlowRow[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    setError(null);
    Promise.all([api.summary(params), api.trialBalance(params), api.cashFlow(params)])
      .then(([s, t, c]) => {
        if (!live) return;
        setSummary(s);
        setTb(t);
        setCf(c);
      })
      .catch((e: Error) => live && setError(e.message));
    return () => {
      live = false;
    };
  }, [params.entity, params.ledger, params.year, params.period_to, version]);

  if (error) return <p className="error">{error}</p>;
  if (!summary) return <p className="muted">Loading…</p>;

  const cards: [string, string][] = [
    ["Revenue", summary.revenue],
    ["Expenses", summary.expenses],
    ["Net income", summary.net_income],
    ["Assets", summary.assets],
    ["Liabilities", summary.liabilities],
    ["Equity", summary.equity],
  ];
  const totalDebit = sumAmounts(tb.map((r) => r.debit));
  const totalCredit = sumAmounts(tb.map((r) => r.credit));
  const cashChange = sumAmounts(cf.map((r) => r.amount));

  return (
    <section>
      <div className="cards">
        {cards.map(([label, value]) => (
          <div className="card" key={label}>
            <div className="card-label">{label}</div>
            <div className="card-value">{money(value)}</div>
            <div className="card-unit">{currency}</div>
          </div>
        ))}
      </div>
      <p className={summary.balanced ? "ok" : "error"}>
        {summary.balanced
          ? "✓ Balance sheet ties: assets = liabilities + equity + current-year result"
          : "✗ Balance sheet does not tie"}
      </p>

      <div className="grid-2">
        <div className="panel">
          <h2>Trial balance</h2>
          {tb.length === 0 ? (
            <p className="muted">No postings yet.</p>
          ) : (
            <div className="table-wrap">
              <table>
                <thead>
                  <tr><th>Account</th><th>Name</th><th>Type</th><th className="num">Debit</th><th className="num">Credit</th><th className="num">Balance</th></tr>
                </thead>
                <tbody>
                  {tb.filter((r) => !(isZero(r.debit) && isZero(r.credit))).map((r) => (
                    <tr key={r.account_code}>
                      <td className="mono">{r.account_code}</td>
                      <td>{r.account_name}</td>
                      <td className="muted">{r.account_type}</td>
                      <td className="num">{money(r.debit)}</td>
                      <td className="num">{money(r.credit)}</td>
                      <td className="num">{money(r.balance)}</td>
                    </tr>
                  ))}
                </tbody>
                <tfoot>
                  <tr><td colSpan={3}>Total</td><td className="num">{money(totalDebit)}</td><td className="num">{money(totalCredit)}</td><td className="num">{money(sumAmounts(tb.map((r) => r.balance)))}</td></tr>
                </tfoot>
              </table>
            </div>
          )}
        </div>

        <div className="panel">
          <h2>Cash flow (direct method)</h2>
          {cf.length === 0 ? (
            <p className="muted">No cash movements yet.</p>
          ) : (
            <table>
              <thead><tr><th>Section</th><th>Category</th><th className="num">Amount</th></tr></thead>
              <tbody>
                {cf.map((r, i) => (
                  <tr key={i}>
                    <td className="muted">{r.section ?? "—"}</td>
                    <td>{r.category_name ?? "Unclassified"}</td>
                    <td className="num">{money(r.amount)}</td>
                  </tr>
                ))}
              </tbody>
              <tfoot><tr><td colSpan={2}>Net change in cash</td><td className="num">{money(cashChange)}</td></tr></tfoot>
            </table>
          )}
        </div>
      </div>
    </section>
  );
}
