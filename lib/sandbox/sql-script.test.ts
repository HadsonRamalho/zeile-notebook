import initSqlJs, { type Database, type SqlJsStatic } from "sql.js";
import { beforeAll, beforeEach, describe, expect, it } from "vitest";
import {
  MAX_CELLS,
  MAX_ROWS,
  MAX_TEXT_LENGTH,
  runSqlScript,
} from "./sql-script";

const NUMBERS = (count: number) =>
  `with recursive n(i) as (select 1 union all select i + 1 from n where i < ${count})`;

let SQL: SqlJsStatic;
let db: Database;

beforeAll(async () => {
  SQL = await initSqlJs();
});

beforeEach(() => {
  db = new SQL.Database();
});

describe("runSqlScript", () => {
  it.each([
    "",
    "-- só um comentário",
    ";; select 1 as a;; select 2 as b;",
    "select 1 as a; -- fim",
    "create table t (a, b); insert into t values (1, 'x'), (null, 2.5); select * from t; select b from t where a = 9; select count(*) from t",
    "create table t (a); insert into t values (1), (2) returning a * 10 as dez; update t set a = 0; select * from t",
    "select x'00ff' as dados, 'olá;mundo' as texto",
    "pragma user_version = 3; pragma user_version;",
  ])("devolve o mesmo que a execução direta: %s", (script) => {
    const expected = new SQL.Database().exec(script);
    expect(runSqlScript(db, script)).toEqual({
      tables: expected,
      truncated: false,
    });
  });

  it("mantém o que rodou antes do erro e continua utilizável", () => {
    db.run("create table t (a unique)");

    expect(() =>
      runSqlScript(
        db,
        "insert into t values (1); select * from t; insert into t values (1); insert into t values (2);",
      ),
    ).toThrow("UNIQUE constraint failed: t.a");
    expect(() => runSqlScript(db, "select * from nada")).toThrow(
      "no such table: nada",
    );

    expect(runSqlScript(db, "select * from t").tables[0]?.values).toEqual([
      [1],
    ]);
    runSqlScript(db, "drop table t");
  });

  it("corta as linhas acima do limite e roda o resto do script", () => {
    const { tables, truncated } = runSqlScript(
      db,
      `${NUMBERS(MAX_ROWS + 5)} select i from n; create table depois (a); select 1;`,
    );

    expect(truncated).toBe(true);
    expect(tables).toHaveLength(1);
    expect(tables[0]?.values).toHaveLength(MAX_ROWS);
    expect(runSqlScript(db, "select count(*) from depois").tables).toHaveLength(
      1,
    );
  });

  it("não corta um resultado exatamente no limite", () => {
    const { tables, truncated } = runSqlScript(
      db,
      `${NUMBERS(MAX_ROWS)} select i from n`,
    );
    expect(tables[0]?.values).toHaveLength(MAX_ROWS);
    expect(truncated).toBe(false);
  });

  it("termina uma consulta sem fim que devolve linhas", () => {
    const { tables, truncated } = runSqlScript(
      db,
      "with recursive n(i) as (select 1 union all select i + 1 from n) select i from n",
    );
    expect(tables[0]?.values).toHaveLength(MAX_ROWS);
    expect(truncated).toBe(true);
  });

  it("aplica todas as alterações de um comando com resultado cortado", () => {
    runSqlScript(
      db,
      `create table t (a); ${NUMBERS(MAX_ROWS + 50)} insert into t select i from n returning a`,
    );
    expect(
      runSqlScript(db, "select count(*) from t").tables[0]?.values,
    ).toEqual([[MAX_ROWS + 50]]);
  });

  it("limita as células e o texto", () => {
    const columns = Array.from({ length: 100 }, (_, index) => `i as c${index}`);
    const wide = runSqlScript(
      db,
      `${NUMBERS(MAX_ROWS)} select ${columns.join(", ")} from n`,
    );
    expect(wide.tables[0]?.values).toHaveLength(MAX_CELLS / 100);
    expect(wide.truncated).toBe(true);

    const long = runSqlScript(
      db,
      `select 'começo' as a, hex(zeroblob(${MAX_TEXT_LENGTH})) as b, zeroblob(10) as c`,
    );
    const [first, second, third] = long.tables[0]?.values[0] ?? [];
    expect(first).toBe("começo");
    expect(String(second)).toHaveLength(MAX_TEXT_LENGTH - "começo".length);
    expect(third).toHaveLength(0);
    expect(long.truncated).toBe(true);
  });
});
