// Used while the page origin is unknown (server render). Both schemes are
// needed because "https:a.png" is relative on an https page only.
const PLACEHOLDER_ORIGINS = ["http://zeile.invalid", "https://zeile.invalid"];

const INLINE_PROTOCOLS = new Set(["data:", "blob:"]);

// Host of an image served by another origin, or null when the image belongs
// to the page itself (same origin, data: or blob:).
export function externalImageHost(
  src: string,
  pageOrigin: string | null,
): string | null {
  const bases = pageOrigin ? [pageOrigin] : PLACEHOLDER_ORIGINS;
  for (const base of bases) {
    if (!URL.canParse(src, base)) return null;
    const url = new URL(src, base);
    if (INLINE_PROTOCOLS.has(url.protocol)) return null;
    if (url.origin !== base) return url.host || url.protocol;
  }
  return null;
}
