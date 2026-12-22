import { InterruptibleWorker } from "@/lib/sandbox/interruptible-worker";
import type { SqlOutput } from "@/lib/sandbox/sql-script";

type NotebookDatabase = InterruptibleWorker<string, SqlOutput>;

const databasesByNotebook = new Map<string, NotebookDatabase>();

/**
 * The in-memory database of a notebook, shared by its blocks until the page is
 * reloaded. SQL cannot reach JavaScript, so an ordinary worker is enough: it is
 * there to keep the page responsive and to make a query stoppable.
 */
export function getNotebookDatabase(notebookId: string): NotebookDatabase {
  const existing = databasesByNotebook.get(notebookId);
  if (existing) return existing;

  const database: NotebookDatabase = new InterruptibleWorker(
    () => new Worker(new URL("../lib/sandbox/sql-worker.ts", import.meta.url)),
  );
  databasesByNotebook.set(notebookId, database);
  return database;
}
