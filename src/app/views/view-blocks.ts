/**
 * Views in the DBML of a database. `generateDbml` writes a view like a table; the schema JSON
 * from the Rust side says which tables are views (`relationKinds`) and what each view reads
 * (`viewDeps`), and this adds that as DBML 12 blocks:
 *
 * ```
 * Metadata Table "s"."v" { kind: 'view' }
 * Dep: "s"."base" -> "s"."v"
 * ```
 *
 * The text matches `xdiagram_core::dbml::view_blocks` (Rust) exactly.
 */

export type RelationKind = "view" | "materialized_view";

/** The parts of the schema JSON this module reads (the rest stays opaque). */
export interface ViewAwareSchema {
  tables: { name: string; schemaName?: string; [key: string]: unknown }[];
  fields: Record<string, unknown>;
  relationKinds?: Record<string, RelationKind | string>;
  viewDeps?: { view: string; dependsOn: string }[];
  [key: string]: unknown;
}

const DEFAULT_SCHEMA = "public";

/** The key the schema JSON's dictionaries use: `schema.table`, or `table` without a schema. */
export function tableKey(schemaName: string | undefined, name: string): string {
  return schemaName ? `${schemaName}.${name}` : name;
}

/** `"schema"."table"`, or `"table"` in the default schema: the style `generateDbml` writes. */
function dbmlName(schemaName: string | undefined, name: string): string {
  const schema = schemaName || DEFAULT_SCHEMA;
  return (schema === DEFAULT_SCHEMA ? "" : `"${schema}".`) + `"${name}"`;
}

/** Rust's `BTreeMap` order (by UTF-8 bytes), so both sides list views alike. */
function byteOrder(a: string, b: string): number {
  const enc = new TextEncoder();
  const x = enc.encode(a);
  const y = enc.encode(b);
  for (let i = 0; i < Math.min(x.length, y.length); i++) if (x[i] !== y[i]) return x[i] - y[i];
  return x.length - y.length;
}

/** The `Metadata` and `Dep` blocks, or "" when the schema has no views. */
export function viewBlocks(schema: ViewAwareSchema): string {
  const kinds = schema.relationKinds ?? {};
  const keys = Object.keys(kinds).sort(byteOrder);
  if (!keys.length) return "";
  const names = new Map(schema.tables.map((t) => [tableKey(t.schemaName, t.name), dbmlName(t.schemaName, t.name)]));
  let out = "\n";
  for (const key of keys) {
    const name = names.get(key);
    if (name) out += `Metadata Table ${name} { kind: '${kinds[key]}' }\n`;
  }
  const deps = (schema.viewDeps ?? []).flatMap((d) => {
    const from = names.get(d.dependsOn);
    const to = names.get(d.view);
    return from && to ? [`Dep: ${from} -> ${to}\n`] : [];
  });
  if (deps.length) out += "\n" + deps.join("");
  return out;
}

/** `generateDbml`'s text followed by the view blocks. */
export function withViewBlocks(dbml: string, schema: ViewAwareSchema): string {
  const views = viewBlocks(schema);
  if (!views) return dbml;
  return dbml + (dbml === "" || dbml.endsWith("\n") ? "" : "\n") + views;
}

/** The schema without its views (the "Show views" setting is off). */
export function withoutViews<T extends ViewAwareSchema>(schema: T): T {
  const kinds = schema.relationKinds ?? {};
  if (!Object.keys(kinds).length) return schema;
  const fields = Object.fromEntries(Object.entries(schema.fields).filter(([k]) => !(k in kinds)));
  const tables = schema.tables.filter((t) => !(tableKey(t.schemaName, t.name) in kinds));
  return { ...schema, tables, fields, relationKinds: {}, viewDeps: [] };
}
