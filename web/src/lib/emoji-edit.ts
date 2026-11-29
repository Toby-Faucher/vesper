// Adding and deleting custom emoji, and the picture sent: scaled down to fit EMOJI_PX a side, aspect kept, as a still WebP
// (PNG where the browser cannot write WebP). The server takes at most 256 KiB and 128 px, and never decodes a picture.
import { api } from './api';
import type { CustomEmoji } from './gen/CustomEmoji';
import { MAX_PICTURE_FILE, PICTURE_TYPES } from './ui/avatar';

export const EMOJI_PX = 128;
export const EMOJI_NAME = /^[a-z0-9_]{2,32}$/;

/** A name from what someone typed or the file name: lower case, other characters as `_`, at most 32. */
export function emojiName(s: string): string {
  return s
    .replace(/\.[a-z0-9]+$/i, '')
    .toLowerCase()
    .replace(/[^a-z0-9_]+/g, '_')
    .replace(/^_+|_+$/g, '')
    .slice(0, 32);
}

/** The size a w x h picture is drawn at: at most EMOJI_PX a side, never larger than it is, at least 1. */
export function fitSize(w: number, h: number): [number, number] {
  const k = Math.min(1, EMOJI_PX / Math.max(w, h, 1));
  return [Math.max(1, Math.round(w * k)), Math.max(1, Math.round(h * k))];
}

/** The file as a still picture that fits EMOJI_PX. Rejects like squarePicture: 'type', 'large' or 'unreadable'. */
export async function emojiPicture(file: Blob): Promise<Blob> {
  if (!PICTURE_TYPES.includes(file.type)) throw new Error('type');
  if (file.size > MAX_PICTURE_FILE) throw new Error('large');
  const bmp = await createImageBitmap(file).catch(() => {
    throw new Error('unreadable');
  });
  const [w, h] = fitSize(bmp.width, bmp.height);
  const c = document.createElement('canvas');
  c.width = w;
  c.height = h;
  const g = c.getContext('2d');
  if (g && bmp.width) {
    g.imageSmoothingQuality = 'high';
    g.drawImage(bmp, 0, 0, w, h);
  }
  bmp.close();
  if (!g) throw new Error('unreadable');
  const out = await new Promise<Blob | null>((done) => c.toBlob(done, 'image/webp', 0.9));
  if (!out) throw new Error('unreadable');
  return out;
}

export const addEmoji = (name: string, picture: Blob) => api<CustomEmoji>('PUT', `/api/emoji/${name}`, picture);
export const deleteEmoji = (name: string) => api<void>('DELETE', `/api/emoji/${name}`);
