import type { TableHit } from "../core/tauri-api.service";
import type { VTable } from "../diagram/view-model";
import { SEARCH_COLUMN } from "../filter/model";
import { addHit, findTables, hitFilter, hitTableId, NO_RESULTS, parseFindQuery, progressLabel, rowsLabel } from "./find-value";

const table = (id: string, kind?: VTable["kind"]): VTable => {
  const [schema, name] = id.split(".");
  return { id, schema, name, label: name, headerColor: null, note: null, groupId: null, fields: [], primaryKey: [], line: null, endOffset: null, kind };
};

const hit = (table: string, status: TableHit["status"], rows = 0): TableHit => ({ schema: "public", table, status, rows, columns: [], message: null, elapsedMs: 1 });

describe("find a value in all tables", () => {
  it("reads `find <value>` typed in the palette", () => {
    expect(parseFindQuery("find ORD-77")).toBe("ORD-77");
    expect(parseFindQuery("  Find:  a b ")).toBe("a b");
    expect(parseFindQuery("find:x")).toBe("x");
    expect(parseFindQuery("find")).toBeNull();
    expect(parseFindQuery("find ")).toBeNull();
    expect(parseFindQuery("finder x")).toBeNull();
    expect(parseFindQuery("orders")).toBeNull();
  });

  it("picks the tables to search", () => {
    const tables = [table("public.users"), table("public.active_users", "view"), table("audit.log"), table("public.stats", "materialized_view")];
    const hidden = new Set(["audit.log"]);
    expect(findTables(tables, hidden, { views: false, visibleOnly: false })).toEqual([
      { schema: "public", table: "users" },
      { schema: "audit", table: "log" },
    ]);
    expect(findTables(tables, hidden, { views: true, visibleOnly: true }).map((t) => t.table)).toEqual(["users", "active_users", "stats"]);
  });

  it("opens a result with the value in any column, or in the column clicked", () => {
    const any = hitFilter({ text: "Ann", exact: false, cs: true });
    expect(any.items).toHaveLength(1);
    expect(any.items[0]).toMatchObject({ t: "cond", column: SEARCH_COLUMN, op: "contains", args: ["Ann"], cs: true, origin: "nav" });
    const text = hitFilter({ text: "Ann", exact: false, cs: false }, { name: "email", count: 2, equal: false });
    expect(text.items[0]).toMatchObject({ column: "email", op: "contains", args: ["Ann"] });
    expect("cs" in text.items[0]).toBe(false);
    const id = hitFilter({ text: "42", exact: false, cs: true }, { name: "id", count: 1, equal: true });
    expect(id.items[0]).toMatchObject({ column: "id", op: "eq", args: ["42"] });
    expect("cs" in id.items[0]).toBe(false);
  });

  it("collects the outcomes table by table", () => {
    let r = NO_RESULTS;
    r = addHit(r, hit("users", "matched", 2));
    r = addHit(r, hit("logs", "none"));
    r = addHit(r, hit("events", "timedOut"));
    r = addHit(r, hit("counters", "skipped"));
    r = addHit(r, hit("gone", "failed"));
    expect(r.matched.map((h) => h.table)).toEqual(["users"]);
    expect(r.unsearched.map((h) => h.table)).toEqual(["events", "gone"]);
    expect(r.done).toBe(5);
    expect(progressLabel(r, 9, true)).toBe("Searched 5 of 9 tables · 1 with matches · 2 not searched");
    // Searched again with a longer limit: the earlier outcome is replaced, not counted twice.
    r = addHit(r, hit("events", "matched", 7));
    expect(r.matched.map((h) => h.table)).toEqual(["users", "events"]);
    expect(r.unsearched.map((h) => h.table)).toEqual(["gone"]);
    expect(r.done).toBe(5);
    expect(hitTableId(r.matched[1])).toBe("public.events");
  });

  it("labels", () => {
    expect(rowsLabel(1)).toBe("1 row");
    expect(rowsLabel(12345)).toBe("12,345 rows");
    expect(progressLabel(NO_RESULTS, 1, true)).toBe("Searched 0 of 1 table · no matches yet");
    expect(progressLabel({ ...NO_RESULTS, done: 3 }, 3, false)).toBe("Searched 3 tables · no matches");
  });
});
