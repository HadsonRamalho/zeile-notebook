// This module is bundled into the service worker (app/sw.ts), which has no
// `process` global and gets no NEXT_PUBLIC_* inlining from Next: importing
// anything that reads process.env at module scope breaks the registration.
import { del, get, update } from "idb-keyval";
import { SITE_API } from "@/lib/api/site-api";

export const BACKGROUND_SYNC_QUEUE_KEY = "zeile-background-sync-queue";
export const BACKGROUND_SYNC_TAG = "zeile-retry-queue";

/** Never holds a credential: the session cookies authenticate the new attempt. */
export interface QueuedRequest {
  id: string;
  url: string;
  method: string;
  body: string | null;
  /** Whose change this is. It is only sent while the same person is signed in. */
  userId: string;
}

/** Passwords and one-time codes travel in these bodies. */
const ACCOUNT_ROUTES = `${SITE_API}/user`;

export function canBeQueued(url: string): boolean {
  return (
    url.startsWith(`${SITE_API}/`) &&
    !url.startsWith(ACCOUNT_ROUTES) &&
    !url.endsWith("/ws-ticket")
  );
}

function isCurrent(entry: Partial<QueuedRequest>): entry is QueuedRequest {
  return (
    typeof entry.userId === "string" &&
    !("headers" in entry) &&
    canBeQueued(entry.url ?? "")
  );
}

export async function getQueuedRequests(): Promise<QueuedRequest[]> {
  const stored = await get<Partial<QueuedRequest>[]>(BACKGROUND_SYNC_QUEUE_KEY);
  return (stored ?? []).filter(isCurrent);
}

function change(apply: (current: QueuedRequest[]) => QueuedRequest[]) {
  return update<Partial<QueuedRequest>[]>(BACKGROUND_SYNC_QUEUE_KEY, (stored) =>
    apply((stored ?? []).filter(isCurrent)),
  );
}

/** Earlier versions stored request headers, and so the access token. */
export async function purgeOldEntries(): Promise<void> {
  const stored = await get<Partial<QueuedRequest>[]>(BACKGROUND_SYNC_QUEUE_KEY);
  if (stored && !stored.every(isCurrent)) await change((current) => current);
}

export async function removeQueuedRequest(id: string): Promise<void> {
  await change((current) => current.filter((req) => req.id !== id));
}

export async function clearQueuedRequests(): Promise<void> {
  await del(BACKGROUND_SYNC_QUEUE_KEY);
}

export async function addQueuedRequest(request: QueuedRequest): Promise<void> {
  await change((current) => [...current, request]);
}
