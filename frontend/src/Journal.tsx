import { useEffect, useState } from "react";
import { api, type EntryDetail, type EntrySummary } from "./api";
import { money, today } from "./format";

interface Props { entity: string; ledger: string; version: number; onChanged: () => void }

export function Journal({ entity, ledger, version, onChanged }: Props) {
  const [entries, setEntries] = useState<EntrySummary[]>([]);
  const [selected, setSelected] = useState<EntryDetail | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    api.entries(entity, ledger).then(setEntries).catch((e: Error) => setError(e.message));
  }, [entity, ledger, version]);

  const open = (id: number) => api.entry(id).then(setSelected).catch((e: Error) => setError(e.message));

  const reverse = async (e: EntryDetail) => {
    const reason = window.prompt(`Reason for reversing entry ${e.entry_number}?`, "ERROR");
    if (!reason) return;
    try {
      const r = await api.reverse(e.id, today(), reason, "pilot-user");
      onChanged();
      await open(r.id);
    } catch (err) {
      setError((err as Error).message);
    }
  };

  return (
    <section className="grid-2">
      <div className="panel">
        <h2>Journal entries · {ledger}</h2>
        {error && <p className="error">{error}</p>}
        {entries.length === 0 ? (
          <p className="muted">No entries yet.</p>
        ) : (
          <div className="table-wrap">
            <table className="clickable">
              <thead>
                <tr><th>No.</th><th>Type</th><th>Posting date</th><th>Period</th><th>Text</th><th className="num">Amount</th></tr>
              </thead>
              <tbody>
                {entries.map((e) => (
                  <tr key={e.id} onClick={() => open(e.id)} className={selected?.id === e.id ? "selected" : ""}>
                    <td className="mono">{e.ledger}-{e.fiscal_year}-{e.entry_number}</td>
                    <td>
                      {e.document_type}
                      {e.reversed_by_entry_id && <span className="tag">reversed</span>}
                    </td>
                    <td>{e.posting_date}</td>
                    <td>{e.period_no}</td>
                    <td>{e.header_text ?? <span className="muted">{e.reason_code}</span>}</td>
                    <td className="num">{money(e.total_debit)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </div>

      <div className="panel">
        {!selected ? (
          <p className="muted">Select an entry to see its lines and dimensions.</p>
        ) : (
          <>
            <div className="row-between">
              <h2>Entry {selected.ledger}-{selected.fiscal_year}-{selected.entry_number}</h2>
              {!selected.reversed_by_entry_id && !selected.reversal_of_entry_id && (
                <button onClick={() => reverse(selected)}>Reverse</button>
              )}
            </div>
            <p className="muted">
              {selected.document_type} · posted {selected.posting_date} (P{selected.period_no}) by {selected.created_by}
              {selected.reversal_of_entry_id && <> · reversal of entry #{selected.reversal_of_entry_id}</>}
              {selected.reversed_by_entry_id && <> · reversed by entry #{selected.reversed_by_entry_id}</>}
            </p>
            {selected.lines.map((l) => (
              <div className="line-card" key={l.line_no}>
                <div className="row-between">
                  <div>
                    <span className="mono">{l.account_code}</span> {l.account_name}
                  </div>
                  <div className={`num ${l.dc === "D" ? "debit" : "credit"}`}>
                    {l.dc === "D" ? "Dr" : "Cr"} {money(Math.abs(Number(l.amount_local)))}
                  </div>
                </div>
                <div className="dims">
                  {Object.entries(l.dimensions).sort().map(([k, v]) => {
                    const origin = l.derivation_trace?.[k]?.origin;
                    const title = origin
                      ? origin.source === "derived"
                        ? `Derived from ${origin.from} ${origin.value}`
                        : origin.source === "propagated"
                          ? "Propagated from the entry's profit center"
                          : "From the offsetting account's cash-flow category"
                      : "Entered";
                    return (
                      <span key={k} className={`dim ${origin ? "derived" : ""}`} title={title}>
                        {k.toLowerCase().replace(/_/g, " ")}: <b>{v}</b>
                      </span>
                    );
                  })}
                  {l.tax_code && <span className="dim">tax: <b>{l.tax_code}</b></span>}
                </div>
              </div>
            ))}
            <p className="muted small">Dashed outline = filled in by the posting engine (hover for source).</p>
          </>
        )}
      </div>
    </section>
  );
}
