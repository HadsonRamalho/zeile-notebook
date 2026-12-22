import {
  addQueuedRequest,
  BACKGROUND_SYNC_TAG,
} from "@/lib/background-sync-queue";
import { isDesktopRuntime } from "@/lib/runtime/router";

export async function queueRequest(
  url: string,
  init: RequestInit,
): Promise<void> {
  const headers: Record<string, string> = {};
  if (init.headers) {
    for (const [key, value] of Object.entries(
      init.headers as Record<string, string>,
    )) {
      headers[key] = value;
    }
  }

  await addQueuedRequest({
    id: crypto.randomUUID(),
    url,
    method: init.method ?? "GET",
    headers,
    body: typeof init.body === "string" ? init.body : null,
  });

  if (typeof window === "undefined" || isDesktopRuntime()) return;
  if (!("serviceWorker" in navigator) || !("SyncManager" in window)) return;

  try {
    const registration = await navigator.serviceWorker.ready;
    await (
      registration as unknown as {
        sync: { register: (tag: string) => Promise<void> };
      }
    ).sync.register(BACKGROUND_SYNC_TAG);
  } catch {}
}
