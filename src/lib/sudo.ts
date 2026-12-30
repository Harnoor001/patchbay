/**
 * Whether the line up to the cursor is a program asking for this user's own password, as sudo does.
 * Not for the prompt of another machine: "ada@inner's password:" is ssh, asking for a different one.
 */
export function asksPassword(before: string, after: string, user: string): boolean {
  // tmux draws a line between its panes, and only this side of it counts.
  const line = before.split("\u2502").pop()!.trim();
  if (after.split("\u2502")[0].trim() || !/[:\uff1a]$/.test(line)) return false;
  if (/^password:$/i.test(line)) return true; // macOS, and systemctl when it asks by itself.
  const sudo = /^\[sudo\b[^\]]*\]\s*(.*)$/.exec(line);
  // sudo names the user, in any language. It names someone else if it wants their password.
  if (sudo) return /^password:$/i.test(sudo[1]) || sudo[1].split(/[\s:\uff1a]+/).includes(user);
  return line.startsWith(`doas (${user}@`);
}
