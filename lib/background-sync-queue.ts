// This module is bundled into the service worker (app/sw.ts), which has no
// `process` global and gets no NEXT_PUBLIC_* inlining from Next: importing
// anything that reads process.env at module scope breaks the registration.
import { del, get, set } from "idb-keyval";

export const BACKGROUND_SYNC_QUEUE_KEY = "zeile-background-sync-queue";
export const BACKGROUND_SYNC_TAG = "zeile-retry-queue";

export interface QueuedRequest {
  id: string;
  url: string;
  method: string;
  headers: Record<string, string>;
  body: string | null;
}

export async function getQueuedRequests(): Promise<QueuedRequest[]> {
  return (await get<QueuedRequest[]>(BACKGROUND_SYNC_QUEUE_KEY)) ?? [];
}

export async function removeQueuedRequest(id: string): Promise<void> {
  const current = await getQueuedRequests();
  await set(
    BACKGROUND_SYNC_QUEUE_KEY,
    current.filter((req) => req.id !== id),
  );
}

export async function clearQueuedRequests(): Promise<void> {
  await del(BACKGROUND_SYNC_QUEUE_KEY);
}

export async function addQueuedRequest(request: QueuedRequest): Promise<void> {
  const current = await getQueuedRequests();
  await set(BACKGROUND_SYNC_QUEUE_KEY, [...current, request]);
}
