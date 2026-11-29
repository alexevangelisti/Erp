import { useEffect, useState } from "react";
import { api, type Account, type DimensionValue, type Entity, type Ledger } from "./api";
import { Statements } from "./Statements";
import { Journal } from "./Journal";
import { EntryForm } from "./EntryForm";

type Tab = "statements" | "journal" | "new";

export interface Masters {
  entities: Entity[];
  ledgers: Ledger[];
  accounts: Account[];
  dimensionValues: DimensionValue[];
}

export function App() {
  const [masters, setMasters] = useState<Masters | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [entity, setEntity] = useState("IT0001");
  const [ledger, setLedger] = useState("IFRS");
  const [year, setYear] = useState(2026);
  const [periodTo, setPeriodTo] = useState(16);
  const [tab, setTab] = useState<Tab>("statements");
  // Bumped after every posting so all views re-query: the books are always current.
  const [version, setVersion] = useState(0);

  useEffect(() => {
    Promise.all([api.entities(), api.ledgers(), api.accounts(), api.dimensionValues()])
      .then(([entities, ledgers, accounts, dimensionValues]) =>
        setMasters({ entities, ledgers, accounts, dimensionValues }),
      )
      .catch((e: Error) => setError(e.message));
  }, []);

  if (error) return <div className="page"><p className="error">Cannot reach the API: {error}</p></div>;
  if (!masters) return <div className="page"><p className="muted">Loading…</p></div>;

  const params = { entity, ledger, year, period_to: periodTo };
  const currentEntity = masters.entities.find((e) => e.code === entity);
  const currentLedger = masters.ledgers.find((l) => l.code === ledger);

  return (
    <div className="page">
      <header className="topbar">
        <h1>ERP Accounting</h1>
        <div className="filters">
          <label>
            Entity
            <select value={entity} onChange={(e) => setEntity(e.target.value)}>
              {masters.entities.map((e) => (
                <option key={e.code} value={e.code}>{e.code} · {e.name}</option>
              ))}
            </select>
          </label>
          <label>
            Ledger
            <select value={ledger} onChange={(e) => setLedger(e.target.value)}>
              {masters.ledgers.map((l) => (
                <option key={l.code} value={l.code}>{l.code} · {l.name}</option>
              ))}
            </select>
          </label>
          <label>
            Year
            <input type="number" value={year} onChange={(e) => setYear(Number(e.target.value))} />
          </label>
          <label>
            Up to period
            <select value={periodTo} onChange={(e) => setPeriodTo(Number(e.target.value))}>
              {Array.from({ length: 16 }, (_, i) => i + 1).map((p) => (
                <option key={p} value={p}>{p <= 12 ? `P${p}` : `P${p} (special)`}</option>
              ))}
            </select>
          </label>
        </div>
      </header>

      {currentLedger?.kind === "EXTENSION" && (
        <p className="note">
          {currentLedger.code} is an extension ledger: figures are {currentLedger.base_ledger} plus{" "}
          {currentLedger.code}-only adjustments.
        </p>
      )}

      <nav className="tabs">
        {(["statements", "journal", "new"] as Tab[]).map((t) => (
          <button key={t} className={tab === t ? "active" : ""} onClick={() => setTab(t)}>
            {t === "statements" ? "Statements" : t === "journal" ? "Journal" : "New entry"}
          </button>
        ))}
      </nav>

      {tab === "statements" && <Statements params={params} version={version} currency={currentEntity?.local_currency} />}
      {tab === "journal" && (
        <Journal entity={entity} ledger={ledger} version={version} onChanged={() => setVersion((v) => v + 1)} />
      )}
      {tab === "new" && (
        <EntryForm
          masters={masters}
          entity={entity}
          ledger={ledger}
          currency={currentEntity?.local_currency ?? "EUR"}
          onPosted={() => setVersion((v) => v + 1)}
        />
      )}
    </div>
  );
}
