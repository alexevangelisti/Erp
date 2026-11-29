import type { Amount } from "./api";

const fmt = new Intl.NumberFormat(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 2 });

/** Display only: amounts stay exact strings everywhere else. */
export function money(a: Amount | number | null | undefined): string {
  if (a === null || a === undefined || a === "") return "";
  const n = typeof a === "number" ? a : Number(a);
  return Number.isFinite(n) ? fmt.format(n === 0 ? 0 : n) : String(a);
}

export function isZero(a: Amount): boolean {
  return Number(a) === 0;
}

export function today(): string {
  return new Date().toISOString().slice(0, 10);
}

/** Sum decimal strings in integer ten-thousandths to avoid float drift. */
export function sumAmounts(values: string[]): string {
  let total = 0n;
  for (const v of values) {
    const t = v.trim();
    if (!t) continue;
    const m = /^(-?)(\d*)(?:\.(\d{0,4}))?$/.exec(t);
    if (!m) return "NaN";
    const units = BigInt((m[2] || "0") + (m[3] ?? "").padEnd(4, "0"));
    total += m[1] ? -units : units;
  }
  const neg = total < 0n;
  const abs = (neg ? -total : total).toString().padStart(5, "0");
  return `${neg ? "-" : ""}${abs.slice(0, -4)}.${abs.slice(-4)}`.replace(/\.?0+$/, "") || "0";
}
