/**
 * The absolute address of a file the build emits next to the app's code. The
 * bundler may give `new URL(..., import.meta.url)` only as a path.
 */
export function appFileUrl(file: URL): string {
  return new URL(file.href, self.location.origin).href;
}
