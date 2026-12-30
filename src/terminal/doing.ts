// Notices when a command in a terminal is done, by watching for the prompt to come back.
//
// Nothing has to be installed on the server for this, and it works the same in a shell, in tmux, in
// a container and in a database. What it cannot recognise it leaves alone, so at worst nobody is told.

/** What there is to see of a terminal. */
export interface Screen {
  /** The line with the cursor, up to the cursor. */
  before(): string;
  /** The lines that end at the cursor, newest first. */
  above(most: number): string[];
}

interface Running {
  prompt: string;
  command: string;
  since: number;
  /** Something has arrived since it was started. */
  heard: boolean;
  /** Its name is complete. */
  named: boolean;
  /** The user wants to be told about this one, however short it is. */
  asked: boolean;
}

export interface Done {
  command: string;
  took: number;
  asked: boolean;
  /** Only shells that say so tell how it went. */
  status: number | null;
}

const ENDS = /[$#%>\u276f\u279c\u203a\u00bb\u03bb\u27e9\u2717\u2718\u00b1\u26a1\ue000-\uf8ff]\s*$/u;
const STARTS = /^\s*(?:[\u276f\u279c\u03bb]|\S*[\ue000-\uf8ff])/u;
/** How far something is, which ends like the prompt of zsh. */
const PROGRESS = /(?:^|[\s([|])\d{1,3}(?:\.\d+)?\s?%\s*$/;
const COUNTS = /^In \[\d+\]:\s*$/;
const LONGEST = 200;
const DEEPEST = 6;

export const isPrompt = (line: string) => !!line.trim() && line.length < LONGEST && !PROGRESS.test(line) && (ENDS.test(line) || STARTS.test(line) || COUNTS.test(line));

const who = (s: string) => s.match(/[\w.-]+@[\w.-]+/)?.[0];
const mark = (s: string) => s.match(/^\s*([\u276f\u279c\u03bb])/u)?.[1];

/** Whether two prompts come from the same place. The folder, the time and the branch in them may differ. */
export function samePrompt(a: string, b: string): boolean {
  const [x, y] = [a, b].map((s) => s.trimEnd().replace(/\d+/g, "0"));
  if (x === y) return true;
  if (!isPrompt(a) || !isPrompt(b)) return false;
  return (!!who(a) && who(a) === who(b) && x.at(-1) === y.at(-1)) || (!!mark(a) && mark(a) === mark(b));
}

/**
 * Enough of a command to know it by. Options are left out, because passwords and tokens are
 * sometimes among them, and notifications can be read on a locked screen.
 */
export function brief(command: string): string {
  const words = command.trim().split(/\s+/);
  while (words.length > 1 && (/^\w+=/.test(words[0]) || ["sudo", "nohup", "time", "env", "exec", "command", "nice"].includes(words[0]))) words.shift();
  const out: string[] = [];
  for (const word of words) {
    const w = word.replace(/;$/, "");
    if (out.length === 3 || w.length > 60 || (out.length ? /^-|[=@:?"'`$|&;<>(){}\\]/ : /["'`$|&<>(){}\\=]/).test(w)) break;
    out.push(w.split("/").filter(Boolean).at(-1) ?? w);
    if (w !== word) break;
  }
  return out.join(" ").slice(0, 60) || "The command";
}

export class Doing {
  /** A shell on another server, or a database, runs inside the command that opened it. */
  private stack: Running[] = [];
  private prompt: string | null = null;
  /** The next key starts a new line. */
  private fresh = true;
  private status: number | null = null;
  private last = 0;

  constructor(private screen: Screen, private now: () => number = Date.now) {}

  get busy() {
    return this.stack.length > 0;
  }

  /** The command that is running, if the terminal is not waiting for one. */
  current(): { command: string; since: number; asked: boolean } | null {
    const top = this.stack.at(-1);
    return top && !isPrompt(this.screen.before()) ? top : null;
  }

  /** Tells about this one in any case, or no longer. */
  ask(on: boolean) {
    const top = this.stack.at(-1);
    if (top) top.asked = on;
  }

  /** The user typed. Says whether that started something. */
  typed(d: string): boolean {
    if (this.fresh) {
      const line = this.screen.before();
      this.prompt = isPrompt(line) ? line : null;
      this.fresh = false;
    }
    // A pasted block with line breaks in it waits for Return like anything else.
    if (!d.includes("\r") || d.startsWith("\x1b[200~")) return false;
    this.fresh = true;
    const { prompt } = this;
    if (prompt === null) return false;
    // Back at a prompt from before, so whatever ran there is over.
    const at = this.stack.findIndex((r) => samePrompt(r.prompt, prompt));
    if (at >= 0) this.stack.length = at;
    if (this.stack.length >= DEEPEST) return false;
    const line = this.screen.before();
    this.stack.push({ prompt, command: line.startsWith(prompt) ? line.slice(prompt.length).trim() : "", since: this.now(), heard: false, named: false, asked: false });
    this.last = this.now();
    this.status = null;
    return true;
  }

  /** Something arrived from the server. */
  heard() {
    const top = this.stack.at(-1);
    if (!top) return;
    this.last = this.now();
    top.heard = true;
    if (top.named) return;
    // The last letters may not have been on the screen yet when Return was pressed. They arrive one
    // by one, and the name is complete once the cursor has left that line.
    const prompt = top.prompt.trimEnd();
    const lines = this.screen.above(6);
    top.named = true;
    for (const [up, line] of lines.entries()) {
      const rest = line.startsWith(prompt) ? line.slice(prompt.length).split(/\s{4,}/).find((s) => s.trim())?.trim() : undefined;
      if (!rest) continue;
      if (rest.startsWith(top.command)) top.command = rest;
      top.named = up > 0;
      break;
    }
  }

  /** A shell with its own integration says how a command ended. */
  ended(status: number | null) {
    this.status = status;
  }

  /** Nothing has arrived for a moment. Says what is done, if the prompt is back. */
  rest(): Done | null {
    const top = this.stack.at(-1);
    if (!top?.heard) return null;
    const line = this.screen.before();
    if (!isPrompt(line)) return null;
    let at = this.stack.length - 1;
    while (at >= 0 && !samePrompt(this.stack[at].prompt, line)) at--;
    if (at < 0) return null;
    const r = this.stack[at];
    const asked = this.stack.slice(at).some((x) => x.asked);
    this.stack.length = at;
    return { command: r.command, took: this.last - r.since, asked, status: this.status };
  }

  clear() {
    this.stack = [];
    this.fresh = true;
    this.prompt = null;
  }
}
