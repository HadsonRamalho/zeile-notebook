import type { Database, SqlValue } from "sql.js";

export const MAX_ROWS = 10_000;
export const MAX_CELLS = 100_000;
export const MAX_TEXT_LENGTH = 4 * 1024 * 1024;

export interface SqlTable {
  columns: string[];
  values: SqlValue[][];
}

export interface SqlOutput {
  /** One table for each statement that returned rows. */
  tables: SqlTable[];
  /** Part of the result went over a limit and was dropped. */
  truncated: boolean;
}

/**
 * Runs every statement of the script, like `Database.exec`, but reads only the
 * rows that fit in the limits. SQLite applies all the changes of a statement
 * before returning its first row, so leaving rows unread does not undo them.
 */
export function runSqlScript(db: Database, script: string): SqlOutput {
  const tables: SqlTable[] = [];
  let truncated = false;
  let rows = 0;
  let cells = 0;
  let text = 0;

  const clip = (value: SqlValue): SqlValue => {
    if (typeof value !== "string" && !(value instanceof Uint8Array)) {
      return value;
    }
    const room = MAX_TEXT_LENGTH - text;
    if (value.length > room) truncated = true;
    const clipped = value.slice(0, room);
    text += clipped.length;
    return clipped;
  };

  for (const statement of db.iterateStatements(script)) {
    try {
      let table: SqlTable | undefined;
      while (statement.step()) {
        if (rows >= MAX_ROWS || cells >= MAX_CELLS || text >= MAX_TEXT_LENGTH) {
          truncated = true;
          break;
        }
        if (!table) {
          table = { columns: statement.getColumnNames(), values: [] };
          tables.push(table);
        }
        const row = statement.get().map(clip);
        table.values.push(row);
        rows += 1;
        cells += row.length;
      }
    } finally {
      statement.free();
    }
  }

  return { tables, truncated };
}
