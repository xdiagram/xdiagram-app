/**
 * A plain model of a DBML schema for comparing two schemas and writing migrations: tables with
 * their columns, keys, indexes and checks, foreign keys and enums. Built from `@dbml/core`'s
 * normalized database (`Database.normalize()`), so it does not depend on the library's classes.
 */

export const DEFAULT_SCHEMA = "public";

export type DefaultKind = "string" | "number" | "boolean" | "expression";

export interface MCheck {
  name: string | null;
  expression: string;
}

export interface MColumn {
  name: string;
  /** As written, with its arguments: `varchar(255)`, `numeric(10,2)`, `status`. */
  type: string;
  /** `schema.name` of the enum this column's type is, or null. */
  enumRef: string | null;
  pk: boolean;
  unique: boolean;
  notNull: boolean;
  increment: boolean;
  default: { kind: DefaultKind; value: string } | null;
  checks: MCheck[];
}

export interface MIndexColumn {
  kind: "column" | "expression";
  value: string;
}

export interface MIndex {
  name: string | null;
  columns: MIndexColumn[];
  unique: boolean;
  type: string | null;
}

export type TableKind = "table" | "view" | "materialized_view";

export interface MTable {
  /** `schema.name` */
  id: string;
  schema: string;
  name: string;
  kind: TableKind;
  columns: MColumn[];
  /** Primary key columns in key order (single-column `[pk]` or a composite `[pk]` index). */
  primaryKey: string[];
  /** Name of a composite primary key index, if it has one. */
  primaryKeyName: string | null;
  /** Indexes other than the primary key. */
  indexes: MIndex[];
  /** Table-level checks (column checks are on the column). */
  checks: MCheck[];
}

export interface MRef {
  name: string | null;
  /** The table holding the foreign key. */
  from: { table: string; columns: string[] };
  /** The referenced table. */
  to: { table: string; columns: string[] };
  onDelete: string | null;
  onUpdate: string | null;
}

export interface MEnum {
  /** `schema.name` */
  id: string;
  schema: string;
  name: string;
  values: string[];
}

export interface SchemaModel {
  tables: MTable[];
  refs: MRef[];
  enums: MEnum[];
  /** Relationships that cannot be a foreign key (many-to-many), as `a ↔ b`. */
  skippedRefs: string[];
}

// The parts of `Database.normalize()` that are read here.
interface NField {
  name: string;
  type: { schemaName: string | null; type_name: string };
  pk?: boolean;
  unique?: boolean;
  not_null?: boolean;
  increment?: boolean;
  dbdefault?: { type: string; value: unknown } | null;
  checkIds?: number[];
  enumId?: number | null;
}
interface NIndex {
  name?: string | null;
  unique?: boolean;
  pk?: boolean;
  type?: string | null;
  columnIds: number[];
}
interface NTable {
  name: string;
  schemaId: number;
  fieldIds: number[];
  indexIds: number[];
  checkIds?: number[];
  metadata?: Record<string, { value?: unknown } | undefined>;
}
interface NEndpoint {
  tableName: string;
  schemaName: string | null;
  fieldNames: string[];
  relation: string;
}
export interface NormalizedDatabase {
  schemas: Record<number, { name: string; tableIds: number[]; enumIds: number[]; refIds: number[] }>;
  tables: Record<number, NTable>;
  fields: Record<number, NField>;
  indexes: Record<number, NIndex>;
  indexColumns: Record<number, { type: string; value: string }>;
  checks?: Record<number, { name?: string | null; expression: string }>;
  refs: Record<number, { name?: string | null; onDelete?: string | null; onUpdate?: string | null; endpointIds: number[] }>;
  endpoints: Record<number, NEndpoint>;
  enums: Record<number, { name: string; valueIds: number[]; schemaId: number }>;
  enumValues: Record<number, { name: string }>;
}

const id = (schema: string | null | undefined, name: string) => `${schema || DEFAULT_SCHEMA}.${name}`;

/** `1` and `0..1` are the referenced ("one") side of a relationship. */
const isOneSide = (relation: string) => relation === "1" || relation === "0..1";

const tableKind = (metadata: NTable["metadata"]): TableKind => {
  const kind = metadata?.["kind"]?.value;
  return kind === "view" || kind === "materialized_view" ? kind : "table";
};

function defaultOf(d: NField["dbdefault"]): MColumn["default"] {
  if (!d || d.value === null || d.value === undefined) return null;
  const kind: DefaultKind = d.type === "string" || d.type === "number" || d.type === "boolean" ? d.type : "expression";
  return { kind, value: String(d.value) };
}

export function buildSchemaModel(n: NormalizedDatabase): SchemaModel {
  const check = (cid: number): MCheck => ({ name: n.checks?.[cid]?.name || null, expression: n.checks?.[cid]?.expression ?? "" });

  const enums: MEnum[] = [];
  const enumIds = new Map<number, string>();
  for (const s of Object.values(n.schemas)) {
    for (const eid of s.enumIds) {
      const e = n.enums[eid];
      const eId = id(s.name, e.name);
      enumIds.set(eid, eId);
      enums.push({ id: eId, schema: s.name, name: e.name, values: e.valueIds.map((v) => n.enumValues[v].name) });
    }
  }

  const tables: MTable[] = [];
  for (const s of Object.values(n.schemas)) {
    for (const tid of s.tableIds) {
      const t = n.tables[tid];
      const columns: MColumn[] = t.fieldIds.map((fid) => {
        const f = n.fields[fid];
        return {
          name: f.name,
          type: f.type.type_name,
          enumRef: f.enumId !== null && f.enumId !== undefined ? (enumIds.get(f.enumId) ?? null) : null,
          pk: !!f.pk,
          unique: !!f.unique,
          notNull: !!f.not_null,
          increment: !!f.increment,
          default: defaultOf(f.dbdefault),
          checks: (f.checkIds ?? []).map(check),
        };
      });
      let primaryKey = columns.filter((c) => c.pk).map((c) => c.name);
      let primaryKeyName: string | null = null;
      const indexes: MIndex[] = [];
      for (const iid of t.indexIds) {
        const ix = n.indexes[iid];
        const cols = ix.columnIds.map((c) => {
          const col = n.indexColumns[c];
          return { kind: col.type === "expression" ? "expression" : "column", value: col.value } as MIndexColumn;
        });
        if (ix.pk) {
          primaryKey = cols.map((c) => c.value);
          primaryKeyName = ix.name || null;
          continue;
        }
        indexes.push({ name: ix.name || null, columns: cols, unique: !!ix.unique, type: ix.type || null });
      }
      tables.push({
        id: id(s.name, t.name),
        schema: s.name,
        name: t.name,
        kind: tableKind(t.metadata),
        columns,
        primaryKey,
        primaryKeyName,
        indexes,
        checks: (t.checkIds ?? []).map(check),
      });
    }
  }

  const refs: MRef[] = [];
  const skippedRefs: string[] = [];
  for (const s of Object.values(n.schemas)) {
    for (const rid of s.refIds) {
      const r = n.refs[rid];
      const ends = r.endpointIds.map((e) => n.endpoints[e]);
      if (ends.length !== 2) continue;
      // Like @dbml/core's SQL exporters: the first "one" endpoint is referenced, the other holds the key.
      const one = ends.findIndex((e) => isOneSide(e.relation));
      if (one === -1) {
        skippedRefs.push(`${id(ends[0].schemaName, ends[0].tableName)} ↔ ${id(ends[1].schemaName, ends[1].tableName)}`);
        continue;
      }
      const to = ends[one];
      const from = ends[1 - one];
      refs.push({
        name: r.name || null,
        from: { table: id(from.schemaName, from.tableName), columns: from.fieldNames },
        to: { table: id(to.schemaName, to.tableName), columns: to.fieldNames },
        onDelete: r.onDelete || null,
        onUpdate: r.onUpdate || null,
      });
    }
  }
  return { tables, refs, enums, skippedRefs };
}
