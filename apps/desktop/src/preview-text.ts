/** Most text a preview puts on the page. Copy, paste and search always use the whole clip. */
export const PREVIEW_CHAR_LIMIT = 100_000;
/** Coloured code makes an element for every word, so it stops sooner. */
export const CODE_PREVIEW_CHAR_LIMIT = 30_000;

export function clampPreview(text: string, limit = PREVIEW_CHAR_LIMIT): { text: string; note: string | null } {
  if (text.length <= limit) return { text, note: null };
  return {
    text: text.slice(0, limit),
    note: `Showing the first ${limit.toLocaleString()} of ${text.length.toLocaleString()} characters. Copy still copies everything.`,
  };
}
