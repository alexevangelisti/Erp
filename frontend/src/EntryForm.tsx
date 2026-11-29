import { useMemo, useState } from "react";
import { api, type EntryDraft, type PostedEntry } from "./api";
import type { Masters } from "./App";
import { money, sumAmounts, today } from "./format";

// Pilot: document types stand in for the source modules (AR, AP, payments…)
// that will post through the same engine later.
const DOC_TYPES: [string, string][] = [
  ["JE", "Manual journal entry"],
  ["AC", "Accrual / deferral"],
  ["SI", "Sales invoice (AR)"],
  ["PI", "Purchase invoice (AP)"],
  ["PY", "Payment"],
  ["OB", "Opening balance"],
];

const QUICK_DIMS = ["COST_CENTER", "CUSTOMER", "SUPPLIER", "ITEM"] as const;

interface LineForm {
  account: string;
  debit: string;
  credit: string;
  tax_code: string;
  dims: Record<string, string>;
  other: string; // "TYPE=CODE; TYPE=CODE"
}

const emptyLine = (): LineForm => ({ account: "", debit: "", credit: "", tax_code: "", dims: {}, other: "" });

interface Template { label: string; doc: string; text: string; lines: Partial<LineForm>[] }

const TEMPLATES: Template[] = [
  {
    label: "Purchase invoice",
    doc: "PI",
    text: "Agency invoice – Black Friday campaign",
    lines: [
      { account: "6210100000", debit: "1000", dims: { COST_CENTER: "MKT0000010" } },
      { account: "1501000000", debit: "220", tax_code: "V22" },
      { account: "2101000000", credit: "1220", dims: { SUPPLIER: "P00000000123" } },
    ],
  },
  {
    label: "Sales invoice",
    doc: "SI",
    text: "10 licenses to Retail Italia",
    lines: [
      { account: "1401000000", debit: "12200", dims: { CUSTOMER: "P00000004512" }, other: "LOCATION=MIL0000001" },
      { account: "4101000000", credit: "10000", dims: { CUSTOMER: "P00000004512", ITEM: "SW-CORE-ENT-01" }, other: "LOCATION=MIL0000001" },
      { account: "2302000000", credit: "2200", tax_code: "V22", dims: { CUSTOMER: "P00000004512" } },
    ],
  },
  {
    label: "Supplier payment",
    doc: "PY",
    text: "Payment Agenzia Creativa",
    lines: [
      { account: "2101000000", debit: "1220", dims: { SUPPLIER: "P00000000123" } },
      { account: "1102010000", credit: "1220", other: "HOUSE_BANK=BNK0000001" },
    ],
  },
  {
    label: "JV operating cost",
    doc: "JE",
    text: "Drilling services well A-3",
    lines: [
      {
        account: "6501000000",
        debit: "100000",
        dims: { COST_CENTER: "OPS0000001" },
        other: "JOINT_ARRANGEMENT=JV00000012; EQUITY_GROUP=EG0001; RECOVERABILITY=BL; AFE=AFE-2026-00031",
      },
      { account: "2401000000", credit: "100000" },
    ],
  },
];

function parseOther(other: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const part of other.split(/[;,]/)) {
    const [k, v] = part.split("=").map((s) => s.trim());
    if (k && v) out[k.toUpperCase()] = v;
  }
  return out;
}

interface Props { masters: Masters; entity: string; ledger: string; currency: string; onPosted: () => void }

export function EntryForm({ masters, entity, ledger, currency, onPosted }: Props) {
  const [docType, setDocType] = useState("JE");
  const [postingDate, setPostingDate] = useState(today());
  const [reason, setReason] = useState("");
  const [text, setText] = useState("");
  const [lines, setLines] = useState<LineForm[]>([emptyLine(), emptyLine()]);
  const [result, setResult] = useState<PostedEntry | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const valuesByDim = useMemo(() => {
    const m: Record<string, { code: string; name: string }[]> = {};
    for (const v of masters.dimensionValues) (m[v.dimension] ??= []).push(v);
    return m;
  }, [masters.dimensionValues]);

  const debit = sumAmounts(lines.map((l) => l.debit));
  const credit = sumAmounts(lines.map((l) => l.credit));
  const difference = sumAmounts([debit, credit.startsWith("-") ? credit.slice(1) : `-${credit}`]);
  const balanced = difference === "0" && debit !== "0";

  const update = (i: number, patch: Partial<LineForm>) =>
    setLines((ls) => ls.map((l, j) => (j === i ? { ...l, ...patch } : l)));

  const applyTemplate = (t: Template) => {
    setDocType(t.doc);
    setText(t.text);
    setReason(t.doc === "JE" ? "PILOT" : "");
    setLines(t.lines.map((l) => ({ ...emptyLine(), ...l, dims: { ...(l.dims ?? {}) } })));
    setResult(null);
    setError(null);
  };

  const submit = async () => {
    setBusy(true);
    setError(null);
    setResult(null);
    const draft: EntryDraft = {
      entity,
      ledger,
      document_type: docType,
      document_date: postingDate,
      posting_date: postingDate,
      currency,
      reason_code: reason || undefined,
      header_text: text || undefined,
      created_by: "pilot-user",
      lines: lines
        .filter((l) => l.account)
        .map((l) => {
          const dims: Record<string, string> = {};
          for (const [k, v] of Object.entries(l.dims)) if (v) dims[k] = v;
          Object.assign(dims, parseOther(l.other));
          return {
            account: l.account,
            amount: l.debit ? l.debit : `-${l.credit}`,
            tax_code: l.tax_code || undefined,
            dimensions: dims,
          };
        }),
    };
    try {
      const r = await api.post(draft);
      setResult(r);
      onPosted();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="panel">
      <div className="row-between">
        <h2>New entry · {entity} · {ledger}</h2>
        <div className="templates">
          <span className="muted">Examples:</span>
          {TEMPLATES.map((t) => (
            <button key={t.label} className="secondary" onClick={() => applyTemplate(t)}>{t.label}</button>
          ))}
        </div>
      </div>

      <div className="form-row">
        <label>
          Document type
          <select value={docType} onChange={(e) => setDocType(e.target.value)}>
            {DOC_TYPES.map(([c, n]) => <option key={c} value={c}>{c} · {n}</option>)}
          </select>
        </label>
        <label>
          Posting date
          <input type="date" value={postingDate} onChange={(e) => setPostingDate(e.target.value)} />
        </label>
        <label>
          Reason code
          <input value={reason} onChange={(e) => setReason(e.target.value.toUpperCase())} placeholder="required for JE" />
        </label>
        <label className="grow">
          Text
          <input value={text} onChange={(e) => setText(e.target.value)} />
        </label>
      </div>

      <datalist id="accounts">
        {masters.accounts.map((a) => (
          <option key={a.code} value={a.code}>{a.name}{a.control_source ? ` (control: ${a.control_source})` : ""}</option>
        ))}
      </datalist>
      {QUICK_DIMS.map((d) => (
        <datalist id={`dim-${d}`} key={d}>
          {(valuesByDim[d] ?? []).map((v) => <option key={v.code} value={v.code}>{v.name}</option>)}
        </datalist>
      ))}

      <div className="table-wrap">
        <table className="entry-lines">
          <thead>
            <tr>
              <th>#</th><th>Account</th><th className="num">Debit</th><th className="num">Credit</th><th>Tax</th>
              {QUICK_DIMS.map((d) => <th key={d}>{d.toLowerCase().replace("_", " ")}</th>)}
              <th>Other dimensions (TYPE=CODE; …)</th><th />
            </tr>
          </thead>
          <tbody>
            {lines.map((l, i) => {
              const acc = masters.accounts.find((a) => a.code === l.account);
              return (
                <tr key={i}>
                  <td className="muted">{i + 1}</td>
                  <td>
                    <input list="accounts" value={l.account} onChange={(e) => update(i, { account: e.target.value })} className="mono w-acc" />
                    <div className="small muted">{acc?.name ?? ""}</div>
                  </td>
                  <td><input className="num w-amt" value={l.debit} onChange={(e) => update(i, { debit: e.target.value, credit: "" })} /></td>
                  <td><input className="num w-amt" value={l.credit} onChange={(e) => update(i, { credit: e.target.value, debit: "" })} /></td>
                  <td><input className="w-tax" value={l.tax_code} onChange={(e) => update(i, { tax_code: e.target.value })} /></td>
                  {QUICK_DIMS.map((d) => (
                    <td key={d}>
                      <input
                        list={`dim-${d}`}
                        className="mono w-dim"
                        value={l.dims[d] ?? ""}
                        onChange={(e) => update(i, { dims: { ...l.dims, [d]: e.target.value } })}
                      />
                    </td>
                  ))}
                  <td><input className="mono w-other" value={l.other} onChange={(e) => update(i, { other: e.target.value })} /></td>
                  <td>
                    <button className="icon" title="Remove line" onClick={() => setLines((ls) => ls.filter((_, j) => j !== i))}>×</button>
                  </td>
                </tr>
              );
            })}
          </tbody>
          <tfoot>
            <tr>
              <td />
              <td><button className="secondary" onClick={() => setLines((ls) => [...ls, emptyLine()])}>+ Line</button></td>
              <td className="num">{money(debit)}</td>
              <td className="num">{money(credit)}</td>
              <td colSpan={QUICK_DIMS.length + 3}>
                <span className={balanced ? "ok" : "error"}>
                  {balanced ? "Balanced" : `Difference ${money(difference)}`}
                </span>
              </td>
            </tr>
          </tfoot>
        </table>
      </div>

      <div className="row-between">
        <p className="muted small">
          Profit center, segment, business unit, functional area, customer/supplier group and cash-flow category
          are derived by the posting engine.
        </p>
        <button disabled={!balanced || busy} onClick={submit}>{busy ? "Posting…" : "Post entry"}</button>
      </div>
      {error && <p className="error">Rejected: {error}</p>}
      {result && (
        <p className="ok">
          Posted entry {result.ledger}-{result.fiscal_year}-{result.entry_number} in period {result.period_no}.
          Statements are already updated.
        </p>
      )}
    </section>
  );
}
