// Web build of '@tauri-apps/api/app'.
export async function getVersion(): Promise<string> {
  try {
    const r = await fetch('/api/version');
    if (r.ok) return await r.text();
  } catch {
    /* offline */
  }
  return 'server';
}
