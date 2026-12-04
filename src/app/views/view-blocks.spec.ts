import { loadDbmlCore } from "../core/dbml";
import { type ViewAwareSchema, viewBlocks, withViewBlocks, withoutViews } from "./view-blocks";

const col = (name: string, type = "int4") => ({
  name,
  type: { type_name: type, schemaName: null },
  dbdefault: null,
  not_null: false,
  increment: false,
  note: { value: "" },
});

const schema = (): ViewAwareSchema => ({
  tables: [
    { name: "users", schemaName: "public", note: { value: "" } },
    { name: "v_one", schemaName: "public", note: { value: "" } },
    { name: "m_two", schemaName: "reports", note: { value: "" } },
  ],
  fields: { "public.users": [col("id"), col("email", "text")], "public.v_one": [col("id")], "reports.m_two": [col("id"), col("n", "int8")] },
  enums: [],
  tableConstraints: { "public.users": { id: { pk: true, checks: [] } } },
  refs: [],
  indexes: {},
  checks: {},
  relationKinds: { "reports.m_two": "materialized_view", "public.v_one": "view" },
  viewDeps: [
    { view: "public.v_one", dependsOn: "public.users" },
    { view: "reports.m_two", dependsOn: "public.v_one" },
    { view: "reports.m_two", dependsOn: "public.gone" },
  ],
});

describe("view blocks", () => {
  it("writes Metadata and Dep blocks like the Rust writer", () => {
    // Same text as `view_blocks_mark_views_and_their_lineage` in crates/xdiagram-core/tests/dbml.rs.
    expect(viewBlocks(schema())).toBe(
      "\nMetadata Table \"v_one\" { kind: 'view' }\nMetadata Table \"reports\".\"m_two\" { kind: 'materialized_view' }\n\n" +
        'Dep: "users" -> "v_one"\nDep: "v_one" -> "reports"."m_two"\n',
    );
    expect(viewBlocks({ ...schema(), relationKinds: {}, viewDeps: [] })).toBe("");
    expect(withViewBlocks("Table a {}", { tables: [], fields: {} })).toBe("Table a {}");
  });

  it("gives DBML that @dbml/core reads back, views marked", async () => {
    const { importer, Parser } = await loadDbmlCore();
    const s = schema();
    const dbml = withViewBlocks(importer.generateDbml(s), s);
    const n = new Parser().parse(dbml, "dbmlv2").normalize() as unknown as {
      tables: Record<string, { name: string; metadata?: { kind?: { value: string } } }>;
      depEdges: Record<string, { upstream: { tableName: string }; downstream: { tableName: string } }>;
    };
    const kinds = Object.fromEntries(Object.values(n.tables).map((t) => [t.name, t.metadata?.kind?.value ?? null]));
    expect(kinds).toEqual({ users: null, v_one: "view", m_two: "materialized_view" });
    expect(Object.values(n.depEdges).map((e) => `${e.upstream.tableName}->${e.downstream.tableName}`)).toEqual(["users->v_one", "v_one->m_two"]);
  });

  it("leaves views out when they are not wanted", () => {
    const s = withoutViews(schema());
    expect(s.tables.map((t) => t.name)).toEqual(["users"]);
    expect(Object.keys(s.fields)).toEqual(["public.users"]);
    expect(viewBlocks(s)).toBe("");
  });
});
