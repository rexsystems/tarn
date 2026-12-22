// Daily mixes: a few playlists made on this device from your own listen log,
// skips and likes. Nothing is sent anywhere and nothing is written to
// YouTube Music. The same day always gives the same mixes; tomorrow's differ.
import type { Track } from './types';
import type { Listen } from './stats';

export type MixId = 'daily' | 'morning' | 'night' | 'rediscover';

export interface Mix {
  id: MixId;
  tracks: Track[];
}

export interface MixInput {
  /** Oldest first, as the backend gives them. */
  listens: Listen[];
  skips: { at: number; id: string }[];
  liked: Track[];
  disliked: string[];
  now?: Date;
}

/** Playlist id of a mix inside the app ("mix:morning"). */
export const MIX_PREFIX = 'mix:';
export const isMixId = (id: string | null | undefined): boolean => !!id && id.startsWith(MIX_PREFIX);

const DAY = 86400;
/** How far back the log is read. */
export const MIX_DAYS = 365;
const SIZE = 30;
/** Fewer songs than this isn't a mix. */
const MIN = 10;
const PER_ARTIST = 3;

const inMorning = (h: number) => h >= 5 && h < 12;
const inNight = (h: number) => h >= 21 || h < 4;

function rng(seed: string): () => number {
  // FNV-1a into mulberry32.
  let a = 2166136261;
  for (let i = 0; i < seed.length; i++) a = Math.imul(a ^ seed.charCodeAt(i), 16777619);
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const artistOf = (t: Track) => (t.artist_ids?.[0] || t.artists?.[0] || t.id).toLowerCase();
/** The same song from two uploads. */
const songOf = (t: Track) => `${(t.artists?.[0] ?? '').toLowerCase()}|${t.title.toLowerCase().replace(/[([].*?[)\]]/g, '').replace(/[^\p{L}\p{N}]/gu, '')}`;

interface Song {
  track: Track;
  /** Plays that count: recent ones more, half-heard ones less. */
  score: number;
  plays: number;
  last: number;
}

/**
 * Pick up to SIZE songs, better scores more likely (weighted draw, so the
 * list changes from day to day), at most PER_ARTIST each, then order them so
 * an artist doesn't come twice in a row when that can be avoided.
 */
function draw(pool: { track: Track; score: number }[], rand: () => number): Track[] {
  const keyed = pool
    .filter((s) => s.score > 0)
    .map((s) => ({ t: s.track, k: Math.pow(Math.max(rand(), 1e-9), 1 / s.score) }))
    .sort((a, b) => b.k - a.k);
  const perArtist = new Map<string, number>();
  const songs = new Set<string>();
  const picked: Track[] = [];
  for (const { t } of keyed) {
    if (picked.length >= SIZE) break;
    const a = artistOf(t);
    const n = perArtist.get(a) ?? 0;
    const s = songOf(t);
    if (n >= PER_ARTIST || songs.has(s)) continue;
    perArtist.set(a, n + 1);
    songs.add(s);
    picked.push(t);
  }
  const out: Track[] = [];
  while (picked.length) {
    const prev = out.length ? artistOf(out[out.length - 1]) : '';
    const i = picked.findIndex((t) => artistOf(t) !== prev);
    out.push(...picked.splice(Math.max(0, i), 1));
  }
  return out;
}

/** Today's mixes, the one for this time of day first. */
export function dailyMixes(input: MixInput): Mix[] {
  const now = input.now ?? new Date();
  const t0 = Math.floor(now.getTime() / 1000);
  const day = `${now.getFullYear()}-${now.getMonth() + 1}-${now.getDate()}`;
  const banned = new Set(input.disliked);
  // Skips fade: one from two months ago weighs half of today's.
  const skipped = new Map<string, number>();
  for (const s of input.skips) skipped.set(s.id, (skipped.get(s.id) ?? 0) + Math.pow(0.5, (t0 - s.at) / (60 * DAY)));
  const usable = (t: Track) => !!t.id && !!t.title && !t.is_episode && !banned.has(t.id);
  /** 1 = never skipped, down to 0 for songs you keep skipping. */
  const keep = (id: string, plays: number) => {
    const n = skipped.get(id) ?? 0;
    return n >= 2 && n > plays ? 0 : 1 / (1 + n);
  };

  const collect = (when: (h: number) => boolean, halfLife: number): Map<string, Song> => {
    const m = new Map<string, Song>();
    for (const l of input.listens) {
      const t = l.track;
      if (!usable(t) || !when(new Date(l.at * 1000).getHours())) continue;
      const part = t.duration && t.duration > 0 ? Math.min(1, l.secs / t.duration) : 1;
      const w = (0.3 + 0.7 * part) * Math.pow(0.5, Math.max(0, t0 - l.at) / (halfLife * DAY));
      const s = m.get(t.id);
      if (s) {
        s.score += w; s.plays++; s.last = Math.max(s.last, l.at); s.track = t;
      } else m.set(t.id, { track: t, score: w, plays: 1, last: l.at });
    }
    for (const s of m.values()) s.score *= keep(s.track.id, s.plays);
    return m;
  };

  const all = collect(() => true, 30);
  const artists = new Map<string, number>();
  for (const s of all.values()) artists.set(artistOf(s.track), (artists.get(artistOf(s.track)) ?? 0) + s.score);

  /** Likes by the artists in `m`, for variety beyond what was played then. */
  const withLikes = (m: Map<string, Song>, weight: number) => {
    const here = new Map<string, number>();
    for (const s of m.values()) here.set(artistOf(s.track), (here.get(artistOf(s.track)) ?? 0) + s.score);
    const pool = [...m.values()].map((s) => ({ track: s.track, score: s.score }));
    for (const t of input.liked) {
      if (!usable(t) || m.has(t.id)) continue;
      const a = here.get(artistOf(t));
      if (a) pool.push({ track: t, score: weight * Math.min(1, a) * keep(t.id, 0) });
    }
    return pool;
  };

  const mixes: Mix[] = [];
  const add = (id: MixId, pool: { track: Track; score: number }[], enough = true) => {
    if (!enough) return;
    const tracks = draw(pool, rng(`${id}|${day}`));
    if (tracks.length >= MIN) mixes.push({ id, tracks });
  };

  const morning = collect(inMorning, 45);
  const night = collect(inNight, 45);
  add('daily', withLikes(all, 0.5));
  // A handful of plays at that hour says nothing about it yet.
  add('morning', withLikes(morning, 0.25), morning.size >= 6);
  add('night', withLikes(night, 0.25), night.size >= 6);

  // Songs you had on repeat (or liked) and haven't heard for a month or more.
  const oldest = input.listens[0]?.at ?? t0;
  const logged = t0 - oldest;
  const back: { track: Track; score: number }[] = [];
  const ever = collect(() => true, 100000);
  for (const s of ever.values()) {
    if (s.plays >= 2 && t0 - s.last > 30 * DAY) back.push({ track: s.track, score: Math.min(6, s.score) });
  }
  // Never-played likes only mean "forgotten" once the log covers a month.
  if (logged > 30 * DAY) {
    for (const t of input.liked) {
      if (usable(t) && !ever.has(t.id)) back.push({ track: t, score: 0.6 * keep(t.id, 0) * (artists.has(artistOf(t)) ? 1.5 : 1) });
    }
  }
  add('rediscover', back);

  const h = now.getHours();
  const first: MixId | null = inMorning(h) ? 'morning' : inNight(h) ? 'night' : null;
  return first ? [...mixes.filter((m) => m.id === first), ...mixes.filter((m) => m.id !== first)] : mixes;
}

export const MIX_NAMES: Record<MixId, { name: string; hint: string }> = {
  daily: { name: 'Daily mix', hint: 'What you love lately, a new pick every day' },
  morning: { name: 'Morning', hint: 'What you usually play in the morning' },
  night: { name: 'Late night', hint: 'What you usually play late at night' },
  rediscover: { name: 'Rediscover', hint: "Favourites you haven't heard in a while" },
};
