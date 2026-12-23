import {
  addQueuedRequest,
  BACKGROUND_SYNC_TAG,
  canBeQueued,
} from "@/lib/background-sync-queue";
import { isDesktopRuntime } from "@/lib/runtime/router";
import { readStorage, removeStorage, writeStorage } from "@/lib/safe-storage";

const USER_KEY = "zeile_session_user";

export function rememberQueueOwner(userId: string) {
  writeStorage(USER_KEY, userId);
}

/** What is still queued waits for the same person to come back. */
export function forgetQueueOwner() {
  removeStorage(USER_KEY);
}

/**
 * Keeps a change that failed for lack of network. Without cookies the new
 * attempt could not be authenticated, unless the token were stored with it.
 */
export async function queueRequest(
  url: string,
  init: RequestInit,
): Promise<void> {
  const userId = readStorage(USER_KEY);
  if (!userId || !canBeQueued(url)) return;

  await addQueuedRequest({
    id: crypto.randomUUID(),
    url,
    method: init.method ?? "GET",
    body: typeof init.body === "string" ? init.body : null,
    userId,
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
