import { type CodeUsage, byTable, flowTables, groupByFile, summarize, unreferencedColumns, visible } from "./code-index";

const use = (file: string, line: number, kind: CodeUsage["kind"], column?: string, confidence: CodeUsage["confidence"] = "high"): CodeUsage => ({
  file,
  line,
  col: 1,
  table: "public.users",
  column,
  kind,
  via: "sql",
  confidence,
  snippet: "",
});

describe("linked code summaries", () => {
  const usages = [
    use("src/a.ts", 9, "read", "email"),
    use("src/a.ts", 3, "write", "nick"),
    use("src/b.py", 1, "read"),
    use("models/user.py", 2, "model", "created_at"),
    use("db/V1__init.sql", 1, "migration", "legacy"),
    use("src/c.ts", 4, "reference", undefined, "low"),
  ];

  it("hides weak matches unless asked", () => {
    expect(visible(usages, false).length).toBe(5);
    expect(visible(usages, true).length).toBe(6);
    expect([...byTable(usages).keys()]).toEqual(["public.users"]);
  });

  it("counts files by what they do", () => {
    expect(summarize(visible(usages, false))).toEqual({ files: 4, codeFiles: 2, reads: 2, writes: 1 });
  });

  it("groups by file, writers first, lines in order", () => {
    const groups = groupByFile(visible(usages, false));
    expect(groups.map((g) => g.file)).toEqual(["src/a.ts", "src/b.py", "models/user.py", "db/V1__init.sql"]);
    expect(groups[0].kinds).toEqual(["write", "read"]);
    expect(groups[0].usages.map((u) => u.line)).toEqual([3, 9]);
  });

  it("lists the columns no code names (a migration does not count)", () => {
    expect(unreferencedColumns(["id", "email", "nick", "created_at", "legacy"], usages)).toEqual(["id", "legacy"]);
  });
});

describe("flow tables", () => {
  const tables = [
    { id: "public.users", name: "users" },
    { id: "public.orders", name: "orders" },
    { id: "billing.orders", name: "orders" },
    { id: "public.stock", name: "stock" },
  ];

  it("resolves ids, unique bare names, and reports the rest", () => {
    expect(flowTables(["public.users", "STOCK", "orders", "billing.orders", "users", "ghost"], tables)).toEqual({
      ids: ["public.users", "public.stock", "billing.orders"],
      unknown: ["orders", "ghost"],
    });
  });
});
