// Small text helpers for what terminals and commands produce.

/** Takes out colours and other terminal codes, and settles lines that were drawn over. */
export function plainText(s: string): string {
  return s
    .replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[PX^_][^\x1b]*\x1b\\|\x1b\[[0-?]*[ -/]*[@-~]|\x1b[ -/]*[0-~]/g, "")
    .replace(/\r+\n/g, "\n")
    .replace(/[^\n]*\r/g, "")
    .replace(/[\x00-\x08\x0b-\x1f\x7f]/g, "");
}

/** What a terminal sends by itself: answers to questions, mouse and focus reports. */
export const isReport = (d: string) => /^\x1b(?:\[(?:[?>=][\d;]*[a-zA-Z$]|\d+;\d+R|\d*n|[IO]$|<[\d;]+[Mm]|M)|\]|P)/.test(d);

/** Quotes a path for a POSIX shell. */
export const quote = (s: string) => (/^[\w@%+=:,./-]+$/.test(s) ? s : `'${s.replace(/'/g, "'\\''")}'`);

const UNITS = ["bytes", "KB", "MB", "GB", "TB", "PB"];

/** Sizes as the Finder writes them, in powers of a thousand. */
export function size(n: number): string {
  let i = 0;
  while (n >= 999.5 && i < UNITS.length - 1) {
    n /= 1000;
    i++;
  }
  return `${i > 1 && n < 9.95 ? n.toFixed(1) : Math.round(n)} ${n === 1 && !i ? "byte" : UNITS[i]}`;
}

/** Memory, as servers count it: in powers of 1024. */
export function memory(n: number): string {
  let i = 0;
  while (n >= 1000 && i < UNITS.length - 1) {
    n /= 1024;
    i++;
  }
  return `${i > 1 && n < 9.95 ? n.toFixed(1) : Math.round(n)} ${UNITS[i]}`;
}
