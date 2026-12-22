import initSqlJs from "sql.js";
import { appFileUrl } from "./app-file";
import { runSqlScript, type SqlOutput } from "./sql-script";
import { serveTasks } from "./worker-tasks";

serveTasks<string, SqlOutput>(async () => {
  const SQL = await initSqlJs({
    // The engine only works with the JavaScript of its own version.
    locateFile: () =>
      appFileUrl(new URL("sql.js/dist/sql-wasm.wasm", import.meta.url)),
  });
  const db = new SQL.Database();
  return (script) => runSqlScript(db, script);
});
