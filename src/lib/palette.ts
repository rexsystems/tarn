// Matching for the command palette (Ctrl+K): forgiving about case, accents
// and typing only parts of words, strict enough to keep the best hit on top.

export interface Command {
  id: string;
  label: string;
  /** Small text on the right ("Settings", "On"). */
  hint?: string;
  icon?: unknown;
  /** Extra words that find it, never shown. */
  keywords?: string;
  /** Only offered once something is typed (playlists, albums...). */
  onType?: boolean;
  run: () => void;
}

export function norm(s: string): string {
  return s.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase().trim();
}

/** 0 = no match; higher is better. Every typed word has to be found. */
export function score(query: string, label: string, keywords = ''): number {
  const q = norm(query);
  if (!q) return 1;
  const l = norm(label);
  if (l === q) return 100;
  if (l.startsWith(q)) return 80 - Math.min(10, l.length / 10);
  const lw = l.split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  const kw = norm(keywords).split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  let total = 0;
  const words = q.split(/\s+/);
  for (const w of words) {
    if (lw.some((x) => x.startsWith(w))) total += 60;
    else if (l.includes(w)) total += 40;
    else if (kw.some((x) => x.startsWith(w))) total += 30;
    else return initials(q, lw);
  }
  return total / words.length - Math.min(10, l.length / 10);
}

/** "ds" finds "Daily something". */
function initials(q: string, words: string[]): number {
  return q.length >= 2 && !q.includes(' ') && words.map((w) => w[0]).join('').startsWith(q) ? 20 : 0;
}

export function search(query: string, list: Command[], max: number): Command[] {
  const q = query.trim();
  if (!q) return list.filter((c) => !c.onType).slice(0, max);
  return list
    .map((c, i) => ({ c, i, s: score(q, c.label, c.keywords) }))
    .filter((x) => x.s > 0)
    .sort((a, b) => b.s - a.s || a.i - b.i)
    .slice(0, max)
    .map((x) => x.c);
}
