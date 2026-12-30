import type { Key } from "./types";

const YEAR = 365.25 * 24 * 3600 * 1000;

export interface Advice {
  /** For lists. */
  short: string;
  long: string;
  /** Not safe any more, rather than merely due for a change. */
  weak: boolean;
}

/** What is wrong with the kind or age of a key. Nothing is said about keys that are fine. */
export function advice(k: Pick<Key, "algorithm" | "bits" | "createdAt" | "hardware">, now = Date.now()): Advice | null {
  if (/^(DSA|DSS)/i.test(k.algorithm ?? "")) return { short: "Too weak", long: "DSA keys are no longer safe, and current servers refuse them.", weak: true };
  if (k.algorithm === "RSA" && k.bits && k.bits < 2048) return { short: "Too weak", long: `An RSA key of ${k.bits} bits is no longer safe. Use Ed25519, or RSA with 3072 bits or more.`, weak: true };
  const years = k.createdAt ? Math.floor((now - k.createdAt) / YEAR) : 0;
  if (years >= 3 && !k.hardware) return { short: `${years} years old`, long: `This key is ${years} years old. Changing keys now and then limits what a lost copy can open.`, weak: false };
  return null;
}
