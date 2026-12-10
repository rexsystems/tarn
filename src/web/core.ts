// Web build of '@tauri-apps/api/core': commands go to tarn-server over HTTP.
import { openWebSignIn } from './signin';
import { requireLogin } from './gate';

export async function invoke<T = unknown>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  // The desktop app opens a Google sign-in window; the browser can't, so
  // the server takes the session from a pasted cookie export instead.
  if (cmd === 'open_login') {
    openWebSignIn();
    return undefined as T;
  }
  const r = await fetch(`/api/invoke/${encodeURIComponent(cmd)}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    credentials: 'same-origin',
    body: JSON.stringify(args ?? {}),
  });
  if (r.status === 401) {
    requireLogin();
    throw 'Not logged in to Tarn Server';
  }
  const text = await r.text();
  const body = text ? JSON.parse(text) : null;
  // Same as Tauri: a command error rejects with the error value.
  if (!r.ok) throw body?.error ?? `HTTP ${r.status}`;
  return body as T;
}

export function convertFileSrc(path: string, protocol = 'asset'): string {
  if (protocol === 'tarncover') return `/api/cover/${encodeURIComponent(path)}`;
  if (protocol === 'tarnvideo') return `/api/video/${encodeURIComponent(path)}`;
  return path;
}

/** Only the desktop RPM updater uses Channel; keep the type around. */
export class Channel<T = unknown> {
  onmessage: (m: T) => void = () => {};
}

export function isTauri(): boolean {
  return false;
}
