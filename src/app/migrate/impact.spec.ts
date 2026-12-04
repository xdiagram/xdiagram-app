import type { CodeUsage } from "../code/code-index";
import { impactLines, impactOf } from "./impact";
import { compareDbml, migrationSql } from "./migration";

const BEFORE = `
Table users {
  id int [pk]
  email varchar(100)
  nick varchar(50)
  age int
}
Table old_stuff { id int [pk] }
`;

const AFTER = `
Table users {
  id int [pk]
  email varchar(200)
  age text
}
`;

const use = (file: string, line: number, table: string, column: string | undefined, kind: CodeUsage["kind"], confidence: CodeUsage["confidence"] = "high"): CodeUsage => ({
  file,
  line,
  col: 1,
  table,
  column,
  kind,
  via: "sql",
  confidence,
  snippet: "",
});

const CODE: CodeUsage[] = [
  use("src/users.ts", 12, "public.users", "nick", "write"),
  use("src/users.ts", 30, "public.users", "nick", "read"),
  use("api/views.py", 4, "public.users", "nick", "read"),
  use("db/V2__nick.sql", 1, "public.users", "nick", "migration"),
  use("src/users.ts", 40, "public.users", "email", "read"),
  use("src/report.ts", 7, "public.users", "age", "read"),
  use("src/legacy.ts", 3, "public.old_stuff", undefined, "reference", "low"),
];

describe("code impact of a migration", () => {
  it("lists what code uses among dropped and retyped columns and tables", async () => {
    const c = await compareDbml(BEFORE, AFTER);
    const impact = impactOf(c.diff, CODE, "postgres");
    // email only widens; old_stuff is only a weak match; the migration file does not count.
    expect(impact.map((i) => [i.what, i.change, i.files, i.writes])).toEqual([
      ["users.nick", "dropped", 2, 1],
      ["users.age", "type changed", 1, 0],
    ]);
    expect(impactLines(impact)).toEqual([
      "users.nick (dropped) is used in 2 files, written in 1: src/users.ts:12, api/views.py:4",
      "users.age (type changed) is used in 1 file: src/report.ts:7",
    ]);
    const m = migrationSql(c, { target: "postgres", source: "postgres", fromLabel: "a", toLabel: "b", codeImpact: impactLines(impact) });
    expect(m.sql).toContain("-- ⚠ Still used in code:\n--   • users.nick (dropped) is used in 2 files");
  });
});
