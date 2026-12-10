/**
 * Covers the user picked for playlists in Tarn ("Change cover").
 * YouTube Music has no API to upload playlist art, so these stay on this
 * device: a small JPEG data URL per playlist, kept in localStorage.
 */
const KEY = 'tarn.customCovers.v1';
/** Side of the stored square image, px. ~20-40 KB as JPEG. */
const SIDE = 400;

const bare = (id: string) => (id || '').replace(/^VL/, '');

function load(): Record<string, string> {
  try {
    return JSON.parse(localStorage.getItem(KEY) || '{}') ?? {};
  } catch {
    return {};
  }
}

const covers = $state<Record<string, string>>(load());

function persist() {
  try {
    localStorage.setItem(KEY, JSON.stringify(covers));
  } catch {
    // Storage full or blocked: the cover still shows for this session.
  }
}

export function customCover(id: string | null | undefined): string | null {
  if (!id) return null;
  return covers[bare(id)] ?? null;
}

export function setCustomCover(id: string, dataUrl: string) {
  covers[bare(id)] = dataUrl;
  persist();
}

export function clearCustomCover(id: string) {
  delete covers[bare(id)];
  persist();
}

/** Center-crop an image file to a SIDE×SIDE JPEG data URL. */
export async function fileToCover(file: File): Promise<string> {
  const url = URL.createObjectURL(file);
  try {
    const img = await new Promise<HTMLImageElement>((ok, bad) => {
      const el = new Image();
      el.onload = () => ok(el);
      el.onerror = () => bad(new Error('Not an image Tarn can read'));
      el.src = url;
    });
    const s = Math.min(img.naturalWidth, img.naturalHeight);
    if (!s) throw new Error('Empty image');
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = SIDE;
    const ctx = canvas.getContext('2d');
    if (!ctx) throw new Error('No canvas');
    ctx.imageSmoothingQuality = 'high';
    ctx.drawImage(
      img,
      (img.naturalWidth - s) / 2,
      (img.naturalHeight - s) / 2,
      s,
      s,
      0,
      0,
      SIDE,
      SIDE,
    );
    return canvas.toDataURL('image/jpeg', 0.86);
  } finally {
    URL.revokeObjectURL(url);
  }
}

/** Open the system file picker for one image; null if cancelled. */
export function pickImage(): Promise<File | null> {
  return new Promise((resolve) => {
    const input = document.createElement('input');
    input.type = 'file';
    input.accept = 'image/png,image/jpeg,image/webp,image/gif';
    input.onchange = () => resolve(input.files?.[0] ?? null);
    input.oncancel = () => resolve(null);
    input.click();
  });
}
