import initSqlJs from "sql.js";
import { runSqlScript, type SqlOutput } from "./sql-script";
import { serveTasks } from "./worker-tasks";

// The engine only works with the JavaScript of its own version.
const SQL_WASM_URL =
  "https://cdn.jsdelivr.net/npm/sql.js@1.14.1/dist/sql-wasm.wasm";

serveTasks<string, SqlOutput>(async () => {
  const SQL = await initSqlJs({
    locateFile: () => SQL_WASM_URL,
  });
  const db = new SQL.Database();
  return (script) => runSqlScript(db, script);
});
