/** Playlists pinned to the top of the sidebar (this device only). */
const KEY = 'tarn.pinnedPlaylists.v1';
const bare = (id: string) => (id || '').replace(/^VL/, '');

function load(): string[] {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) || '[]');
    return Array.isArray(v) ? v.filter((x) => typeof x === 'string') : [];
  } catch {
    return [];
  }
}

const pinned = $state<{ ids: string[] }>({ ids: load() });

function persist() {
  try {
    localStorage.setItem(KEY, JSON.stringify(pinned.ids));
  } catch {}
}

export function isPinned(id: string): boolean {
  return pinned.ids.includes(bare(id));
}

export function togglePinned(id: string): boolean {
  const b = bare(id);
  if (pinned.ids.includes(b)) pinned.ids = pinned.ids.filter((x) => x !== b);
  else pinned.ids = [b, ...pinned.ids];
  persist();
  return pinned.ids.includes(b);
}

/** Pinned first (newest pin on top), then the rest in their order. */
export function withPinnedFirst<T extends { id: string }>(list: T[]): T[] {
  if (!pinned.ids.length) return list;
  const rank = new Map(pinned.ids.map((id, i) => [id, i]));
  const top = list.filter((p) => rank.has(bare(p.id))).sort((a, b) => rank.get(bare(a.id))! - rank.get(bare(b.id))!);
  return [...top, ...list.filter((p) => !rank.has(bare(p.id)))];
}
