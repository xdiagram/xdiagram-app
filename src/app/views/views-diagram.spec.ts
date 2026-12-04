import { loadDbmlCore } from "../core/dbml";
import { HEADER_H, buildScene, kindTag, tableSize } from "../diagram/geometry";
import { buildViewModel, isView } from "../diagram/view-model";
import { buildDocModel } from "../export/doc-model";
import { RULES, lintSchema } from "../lint/lint";

const DBML = `
Table users { id int [pk]
  email text }
Table orders { id int [pk]
  user_id int }
Table active_users { id int
  email text
  user_id int }
Table "reports"."order_counts" { user_id int
  n bigint }

Metadata Table active_users { kind: 'view' }
Metadata Table "reports"."order_counts" { kind: 'materialized_view' }

Dep: "users" -> "active_users"
Dep: "orders" -> "reports"."order_counts"
`;

async function parse() {
  const { Parser } = await loadDbmlCore();
  return new Parser().parse(DBML, "dbmlv2");
}

describe("views on the diagram", () => {
  it("marks views and reads their lineage", async () => {
    const view = buildViewModel(await parse());
    const kinds = Object.fromEntries(view.tables.map((t) => [t.id, t.kind ?? "table"]));
    expect(kinds).toEqual({
      "public.users": "table",
      "public.orders": "table",
      "public.active_users": "view",
      "reports.order_counts": "materialized_view",
    });
    expect(view.tables.filter(isView).length).toBe(2);
    expect(view.deps?.map((d) => d.id)).toEqual(["public.users->public.active_users", "public.orders->reports.order_counts"]);
    expect(view.refs).toEqual([]);
  });

  it("draws lineage from header to header, base to view", async () => {
    const view = buildViewModel(await parse());
    const positions = { "public.users": { x: 0, y: 0 }, "public.active_users": { x: 400, y: 100 } };
    const scene = buildScene(view, positions, new Set(["public.orders", "reports.order_counts"]));
    expect(scene.edges.length).toBe(1);
    const e = scene.edges[0];
    expect(e.kind).toBe("lineage");
    expect(e.directed).toBe(false);
    expect([e.from.y, e.to.y]).toEqual([HEADER_H / 2, 100 + HEADER_H / 2]);
    expect([e.from.side, e.to.side]).toEqual(["right", "left"]);
  });

  it("leaves room for the VIEW tag", async () => {
    const view = buildViewModel(await parse());
    const t = view.tables.find((x) => x.id === "public.active_users")!;
    expect(kindTag(t)).toBe("VIEW");
    expect(kindTag({ kind: "materialized_view" })).toBe("MAT VIEW");
    expect(kindTag({})).toBeNull();
    const long = { ...t, label: "a_very_long_view_name_that_sets_the_width_of_the_box" };
    expect(tableSize(long).w).toBeGreaterThan(tableSize({ ...long, kind: undefined }).w);
  });

  it("does not ask views for keys", async () => {
    const db = await parse();
    const findings = lintSchema(buildDocModel(db, buildViewModel(db), { title: "t", source: null }), new Set(RULES.map((r) => r.id)));
    const about = (rule: string) => findings.filter((f) => f.rule === rule).map((f) => f.table);
    expect(about("no-primary-key")).toEqual([]);
    // orders.user_id is still suggested; active_users.user_id (a view) is not.
    expect(about("possible-missing-fk")).toEqual(["public.orders"]);
  });
});
