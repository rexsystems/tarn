import type { Track } from './types';

export interface ImportRow {
  title: string;
  artist: string;
  /** YouTube video id when the file already has one (our own export). */
  id?: string;
}

function cell(v: string): string {
  return /[",\n\r;]/.test(v) ? `"${v.replace(/"/g, '""')}"` : v;
}

/** Playlist as CSV: Title, Artist, Album, Duration (seconds), Video ID. */
export function tracksToCsv(tracks: Track[]): string {
  const head = ['Title', 'Artist', 'Album', 'Duration', 'Video ID'];
  const rows = tracks.map((t) => [
    t.title ?? '',
    (t.artists ?? []).join('; '),
    t.album ?? '',
    t.duration ? String(t.duration) : '',
    t.id ?? '',
  ]);
  return [head, ...rows].map((r) => r.map(cell).join(',')).join('\r\n') + '\r\n';
}

function splitRows(text: string, delim: string): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let cur = '';
  let quoted = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (quoted) {
      if (c === '"') {
        if (text[i + 1] === '"') { cur += '"'; i++; }
        else quoted = false;
      } else cur += c;
    // Only at the start of a cell: `Blue (12" mix)` isn't quoted.
    } else if (c === '"' && !cur.trim()) quoted = true;
    else if (c === delim) { row.push(cur); cur = ''; }
    else if (c === '\n' || c === '\r') {
      if (c === '\r' && text[i + 1] === '\n') i++;
      row.push(cur); cur = '';
      if (row.some((x) => x.trim())) rows.push(row);
      row = [];
    } else cur += c;
  }
  row.push(cur);
  if (row.some((x) => x.trim())) rows.push(row);
  return rows;
}

function pickDelimiter(first: string): string {
  const counts: Array<[string, number]> = [',', ';', '\t'].map((d) => [d, first.split(d).length - 1]);
  counts.sort((a, b) => b[1] - a[1]);
  return counts[0][1] > 0 ? counts[0][0] : ',';
}

const VIDEO_ID = /^[A-Za-z0-9_-]{11}$/;

/** File bytes to text. Apple Music / iTunes write their .txt exports in UTF-16. */
export function decodeText(bytes: Uint8Array): string {
  const [a, b] = bytes;
  let enc = 'utf-8';
  if (a === 0xff && b === 0xfe) enc = 'utf-16le';
  else if (a === 0xfe && b === 0xff) enc = 'utf-16be';
  else if (bytes.length > 3 && b === 0 && bytes[3] === 0) enc = 'utf-16le';
  else if (bytes.length > 3 && a === 0 && bytes[2] === 0) enc = 'utf-16be';
  return new TextDecoder(enc).decode(bytes);
}

export interface NamedList {
  name: string;
  rows: ImportRow[];
}

/** An Apple Music / iTunes library or playlist saved as XML. */
export const isApplePlist = (text: string): boolean => /^\uFEFF?\s*<\?xml|^\s*<!DOCTYPE plist|^\s*<plist/.test(text.slice(0, 300)) && text.includes('<plist');

type Plist = string | Plist[] | { [k: string]: Plist };

/** Just enough of a plist reader for Apple's exports (works without a DOM). */
function readPlist(xml: string): Plist | null {
  const tok = /<(\/?)([a-zA-Z]+)[^>]*?(\/?)>|([^<]+)/g;
  const unesc = (v: string) => v.replace(/&(#x?[0-9a-fA-F]+|lt|gt|quot|apos|amp);/g, (_, e: string) => {
    if (e[0] === '#') {
      const n = e[1] === 'x' ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10);
      return n > 0 && n <= 0x10ffff ? String.fromCodePoint(n) : '';
    }
    return { lt: '<', gt: '>', quot: '"', apos: "'", amp: '&' }[e] ?? '';
  });
  type Node = { v: Plist[] | { [k: string]: Plist }; key: string };
  const stack: Node[] = [];
  let root: Plist | null = null;
  let leaf: string | null = null;
  let text = '';
  const put = (v: Plist) => {
    const top = stack[stack.length - 1];
    if (!top) { root ??= v; return; }
    if (Array.isArray(top.v)) top.v.push(v);
    else if (top.key) { top.v[top.key] = v; top.key = ''; }
  };
  const start = xml.indexOf('<plist');
  tok.lastIndex = Math.max(0, start);
  for (let m = tok.exec(xml); m; m = tok.exec(xml)) {
    if (m[4] !== undefined) { if (leaf) text += m[4]; continue; }
    const [, close, name, self] = m;
    if (name === 'plist') continue;
    if (name === 'dict' || name === 'array') {
      if (self) put(name === 'array' ? [] : {});
      else if (!close) stack.push({ v: name === 'array' ? [] : {}, key: '' });
      else { const n = stack.pop(); if (n) put(n.v); }
    } else if (self) put(name === 'true' ? '1' : '');
    else if (!close) { leaf = name; text = ''; }
    else if (leaf === name) {
      const v = unesc(text);
      leaf = null;
      const top = stack[stack.length - 1];
      if (name === 'key') { if (top && !Array.isArray(top.v)) top.key = v; }
      else put(v);
    }
  }
  return root;
}

/** Playlists of an Apple Music / iTunes XML export, with their songs. */
export function parseApplePlist(xml: string): NamedList[] {
  const root = readPlist(xml);
  if (!root || typeof root === 'string' || Array.isArray(root)) return [];
  const tracks = root['Tracks'];
  const lists = root['Playlists'];
  if (!tracks || typeof tracks === 'string' || Array.isArray(tracks)) return [];
  const row = (t: Plist | undefined): ImportRow | null => {
    if (!t || typeof t === 'string' || Array.isArray(t)) return null;
    const title = String(t['Name'] ?? '').trim();
    const podcast = t['Podcast'] === '1' || t['Movie'] === '1';
    return title && !podcast ? { title, artist: String(t['Artist'] ?? '').trim() } : null;
  };
  const out: NamedList[] = [];
  for (const l of Array.isArray(lists) ? lists : []) {
    if (typeof l === 'string' || Array.isArray(l)) continue;
    // Built-in lists ("Library", "Downloaded"...) and folders aren't playlists.
    if (l['Master'] === '1' || l['Distinguished Kind'] || l['Folder'] === '1') continue;
    const items = l['Playlist Items'];
    const rows = (Array.isArray(items) ? items : [])
      .map((i) => (typeof i === 'string' || Array.isArray(i) ? null : row(tracks[String(i['Track ID'])])))
      .filter((r): r is ImportRow => !!r);
    if (rows.length) out.push({ name: String(l['Name'] ?? '').trim() || 'Playlist', rows });
  }
  if (!out.length) {
    const rows = Object.values(tracks).map(row).filter((r): r is ImportRow => !!r);
    if (rows.length) out.push({ name: 'Apple Music', rows });
  }
  return out;
}

/** A shared Apple Music playlist or album link. */
export const isAppleLink = (text: string): boolean =>
  /^https:\/\/music\.apple\.com\/\S*\/(playlist|album)\/\S+$/.test(text.trim());

/**
 * Accepts a CSV (our export, or Spotify exports such as Exportify: "Track Name",
 * "Artist Name(s)"), an Apple Music / iTunes .txt export (tab separated) or
 * plain lines like "Artist - Title".
 */
export function parseImport(text: string): ImportRow[] {
  const clean = text.replace(/^﻿/, '').trim();
  if (!clean) return [];
  const firstLine = clean.split(/\r?\n/, 1)[0];
  const delim = pickDelimiter(firstLine);
  const rows = splitRows(clean, delim);
  if (!rows.length) return [];

  const header = rows[0].map((h) => h.trim().toLowerCase());
  // Names are tried in priority order: exact matches first, then prefixes
  // (never a URI/ID column, so "Track URI" is not mistaken for the title).
  const col = (...names: string[]) => {
    for (const n of names) {
      const i = header.indexOf(n);
      if (i >= 0) return i;
    }
    for (const n of names) {
      const i = header.findIndex((h) => h.startsWith(n) && !/\b(uri|url|id)\b/.test(h));
      if (i >= 0) return i;
    }
    return -1;
  };
  // "nume"/"titlu"/"interpret": Apple's exports translate their headers.
  const ti = col('title', 'track name', 'song', 'name', 'track', 'nume', 'titlu');
  const ai = col('artist', 'artist name(s)', 'artist name', 'artists', 'interpret');
  const ii = col('video id', 'videoid', 'id');

  if (ti >= 0 && (ai >= 0 || ii >= 0)) {
    const out: ImportRow[] = [];
    for (const r of rows.slice(1)) {
      const title = (r[ti] ?? '').trim();
      const artist = ai >= 0 ? (r[ai] ?? '').split(/[;,]/)[0].trim() : '';
      const rawId = ii >= 0 ? (r[ii] ?? '').trim() : '';
      if (!title && !rawId) continue;
      out.push({ title, artist, id: VIDEO_ID.test(rawId) ? rawId : undefined });
    }
    return out;
  }

  // Plain list: one song per line, "Artist - Title" or just a title.
  return clean
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean)
    .map((l) => {
      const m = l.match(/^(.+?)\s+[-–—]\s+(.+)$/);
      return m ? { artist: m[1].trim(), title: m[2].trim() } : { artist: '', title: l };
    });
}
