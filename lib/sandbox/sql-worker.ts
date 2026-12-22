import initSqlJs from "sql.js";
import { runSqlScript, type SqlOutput } from "./sql-script";
import { serveTasks } from "./worker-tasks";

serveTasks<string, SqlOutput>(async () => {
  const SQL = await initSqlJs({
    locateFile: () => "https://sql.js.org/dist/sql-wasm.wasm",
  });
  const db = new SQL.Database();
  return (script) => runSqlScript(db, script);
});
