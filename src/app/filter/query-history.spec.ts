import { MAX_QUERIES, type QueryMemory, emptyMemory, forgetQuery, parseMemory, rememberQuery } from "./memory";
import type { GroupNode } from "./model";

const where = (column = "u.email"): GroupNode =>
  ({ t: "group", id: "r", op: "and", items: [{ t: "cond", id: "c", column, op: "contains", args: ["@x"] }] }) as unknown as GroupNode;

const q = (at: string, tables = ["public.orders", "public.users"], extra: Partial<QueryMemory> = {}): QueryMemory => ({
  tables,
  columns: { "public.users": ["email"] },
  where: where(),
  leftJoin: false,
  label: tables.join(" → "),
  at,
  ...extra,
});

describe("query history", () => {
  it("keeps queries newest first, a repeat moving to the top", () => {
    let m = rememberQuery(emptyMemory(), q("1"));
    m = rememberQuery(m, q("2", ["public.users"]));
    m = rememberQuery(m, q("3"));
    expect(m.queries?.map((x) => x.at)).toEqual(["3", "2"]);
    // A different filter or join kind is another query.
    m = rememberQuery(m, q("4", undefined, { leftJoin: true }));
    m = rememberQuery(m, q("5", undefined, { where: where("o.total") }));
    expect(m.queries?.map((x) => x.at)).toEqual(["5", "4", "3", "2"]);
    expect(forgetQuery(m, "4").queries?.map((x) => x.at)).toEqual(["5", "3", "2"]);
  });

  it("keeps the newest fifty", () => {
    let m = emptyMemory();
    for (let i = 0; i < MAX_QUERIES + 5; i++) m = rememberQuery(m, q(String(i), [`public.t${i}`]));
    expect(m.queries?.length).toBe(MAX_QUERIES);
    expect(m.queries?.[0].at).toBe(String(MAX_QUERIES + 4));
  });

  it("reads files with or without a history, dropping broken entries", () => {
    expect(parseMemory(JSON.stringify({ v: 1, tables: {}, history: [] })).queries).toBeUndefined();
    const raw = JSON.stringify({
      v: 1,
      tables: {},
      history: [],
      queries: [q("ok"), { ...q("no-tables"), tables: [] }, { ...q("bad-where"), where: { t: "cond" } }, { ...q("bad-cols"), columns: { a: [1] } }, null],
    });
    const m = parseMemory(raw);
    expect(m.queries?.map((x) => x.at)).toEqual(["ok", "bad-cols"]);
    expect(m.queries?.[1].columns).toEqual({});
  });
});
