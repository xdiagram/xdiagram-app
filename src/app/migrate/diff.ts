/**
 * The differences between two schema models, as the operations that turn `from` into `to`.
 * Tables are matched by `schema.name` and columns by name: a rename is a drop and an add, with a
 * hint when the two look alike. Views are compared by name only and never migrated.
 */
import type { MCheck, MColumn, MEnum, MIndex, MRef, MTable, SchemaModel } from "./schema-model";

export type ColumnChange = "type" | "notNull" | "default" | "increment";

export type Op =
  | { kind: "createTable"; table: MTable }
  | { kind: "dropTable"; table: MTable }
  | { kind: "addColumn"; table: MTable; column: MColumn }
  | { kind: "dropColumn"; table: MTable; column: MColumn }
  | { kind: "alterColumn"; table: MTable; before: MColumn; after: MColumn; changes: ColumnChange[] }
  | { kind: "addPrimaryKey"; table: MTable; columns: string[]; name: string | null }
  | { kind: "dropPrimaryKey"; table: MTable; columns: string[]; name: string | null }
  | { kind: "addUnique"; table: MTable; column: string }
  | { kind: "dropUnique"; table: MTable; column: string }
  | { kind: "addIndex"; table: MTable; index: MIndex }
  | { kind: "dropIndex"; table: MTable; index: MIndex }
  | { kind: "addCheck"; table: MTable; check: MCheck; column: string | null }
  | { kind: "dropCheck"; table: MTable; check: MCheck; column: string | null }
  | { kind: "addForeignKey"; ref: MRef }
  | { kind: "dropForeignKey"; ref: MRef }
  | { kind: "createEnum"; enum: MEnum }
  | { kind: "dropEnum"; enum: MEnum }
  | { kind: "addEnumValue"; enum: MEnum; value: string }
  | { kind: "removeEnumValue"; enum: MEnum; value: string };

export interface SchemaDiff {
  ops: Op[];
  /** "orders.client_id looks like a rename of orders.customer_id" */
  hints: string[];
  /** Views added, removed or changed: listed, not migrated. */
  views: string[];
  /** Many-to-many relationships present on either side: not migrated. */
  skippedRefs: string[];
}

const byKey = <T>(items: T[], key: (t: T) => string) => new Map(items.map((t) => [key(t), t]));
const sameList = (a: string[], b: string[]) => a.length === b.length && a.every((x, i) => x === b[i]);
const normType = (t: string) => t.toLowerCase().replace(/\s+/g, "");
const defaultText = (c: MColumn) => (c.default ? `${c.default.kind}:${c.default.value}` : "");
const checkKey = (c: MCheck) => `${c.name ?? ""}|${c.expression.replace(/\s+/g, " ").trim()}`;
const indexKey = (i: MIndex) => `${i.unique}|${(i.type ?? "").toLowerCase()}|${i.columns.map((c) => `${c.kind}:${c.value}`).join(",")}`;
/** Indexes match by name when both have one, else by what they cover. */
const sameIndex = (a: MIndex, b: MIndex) => (a.name && b.name ? a.name === b.name && indexKey(a) === indexKey(b) : indexKey(a) === indexKey(b));
const refKey = (r: MRef) =>
  `${r.from.table}(${r.from.columns.join(",")})>${r.to.table}(${r.to.columns.join(",")})|${(r.onDelete ?? "").toLowerCase()}|${(r.onUpdate ?? "").toLowerCase()}`;

/** Same type, keys and nullability: a dropped and an added column with this shape may be a rename. */
const shape = (c: MColumn) => `${normType(c.type)}|${c.pk}|${c.notNull}`;
const tableShape = (t: MTable) => t.columns.map((c) => `${c.name}:${normType(c.type)}`).sort().join(",");

function diffColumns(before: MTable, after: MTable, ops: Op[], hints: string[]): void {
  const old = byKey(before.columns, (c) => c.name);
  const neu = byKey(after.columns, (c) => c.name);
  const dropped: MColumn[] = [];
  const added: MColumn[] = [];
  for (const c of before.columns) {
    if (!neu.has(c.name)) dropped.push(c);
  }
  for (const c of after.columns) {
    const prev = old.get(c.name);
    if (!prev) {
      added.push(c);
      continue;
    }
    const changes: ColumnChange[] = [];
    if (normType(prev.type) !== normType(c.type)) changes.push("type");
    if (prev.notNull !== c.notNull && !after.primaryKey.includes(c.name)) changes.push("notNull");
    if (defaultText(prev) !== defaultText(c)) changes.push("default");
    if (prev.increment !== c.increment) changes.push("increment");
    if (changes.length) ops.push({ kind: "alterColumn", table: after, before: prev, after: c, changes });

    const pkInline = (t: MTable) => t.primaryKey.length === 1 && t.primaryKey[0] === c.name;
    if (prev.unique !== c.unique && !pkInline(after)) {
      ops.push({ kind: c.unique ? "addUnique" : "dropUnique", table: after, column: c.name });
    }
    const oldChecks = new Set(prev.checks.map(checkKey));
    const newChecks = new Set(c.checks.map(checkKey));
    for (const k of prev.checks) if (!newChecks.has(checkKey(k))) ops.push({ kind: "dropCheck", table: after, check: k, column: c.name });
    for (const k of c.checks) if (!oldChecks.has(checkKey(k))) ops.push({ kind: "addCheck", table: after, check: k, column: c.name });
  }
  for (const c of dropped) ops.push({ kind: "dropColumn", table: before, column: c });
  for (const c of added) ops.push({ kind: "addColumn", table: after, column: c });
  for (const d of dropped) {
    const twin = added.find((a) => shape(a) === shape(d));
    if (twin) hints.push(`${after.name}.${twin.name} looks like a rename of ${before.name}.${d.name}: the script drops and adds it, losing its data`);
  }
}

function diffTable(before: MTable, after: MTable, ops: Op[], hints: string[]): void {
  diffColumns(before, after, ops, hints);
  if (!sameList(before.primaryKey, after.primaryKey)) {
    if (before.primaryKey.length) ops.push({ kind: "dropPrimaryKey", table: before, columns: before.primaryKey, name: before.primaryKeyName });
    if (after.primaryKey.length) ops.push({ kind: "addPrimaryKey", table: after, columns: after.primaryKey, name: after.primaryKeyName });
  }
  for (const ix of before.indexes) if (!after.indexes.some((b) => sameIndex(ix, b))) ops.push({ kind: "dropIndex", table: before, index: ix });
  for (const ix of after.indexes) if (!before.indexes.some((b) => sameIndex(b, ix))) ops.push({ kind: "addIndex", table: after, index: ix });
  const oldChecks = new Set(before.checks.map(checkKey));
  const newChecks = new Set(after.checks.map(checkKey));
  for (const k of before.checks) if (!newChecks.has(checkKey(k))) ops.push({ kind: "dropCheck", table: before, check: k, column: null });
  for (const k of after.checks) if (!oldChecks.has(checkKey(k))) ops.push({ kind: "addCheck", table: after, check: k, column: null });
}

export function diffModels(from: SchemaModel, to: SchemaModel): SchemaDiff {
  const ops: Op[] = [];
  const hints: string[] = [];
  const views: string[] = [];

  const isView = (t: MTable) => t.kind !== "table";
  const oldTables = byKey(from.tables, (t) => t.id);
  const newTables = byKey(to.tables, (t) => t.id);

  // Enums first, so their ops come before the columns that use them.
  const oldEnums = byKey(from.enums, (e) => e.id);
  const newEnums = byKey(to.enums, (e) => e.id);
  for (const e of to.enums) {
    const prev = oldEnums.get(e.id);
    if (!prev) {
      ops.push({ kind: "createEnum", enum: e });
      continue;
    }
    for (const v of e.values) if (!prev.values.includes(v)) ops.push({ kind: "addEnumValue", enum: e, value: v });
    for (const v of prev.values) if (!e.values.includes(v)) ops.push({ kind: "removeEnumValue", enum: e, value: v });
  }
  for (const e of from.enums) if (!newEnums.has(e.id)) ops.push({ kind: "dropEnum", enum: e });

  const droppedTables: MTable[] = [];
  const addedTables: MTable[] = [];
  for (const t of from.tables) {
    const next = newTables.get(t.id);
    if (isView(t) || (next && isView(next))) {
      if (!next) views.push(`${t.id} removed`);
      else if (t.kind !== next.kind || tableShape(t) !== tableShape(next)) views.push(`${t.id} changed`);
      continue;
    }
    if (!next) droppedTables.push(t);
    else diffTable(t, next, ops, hints);
  }
  for (const t of to.tables) {
    if (oldTables.has(t.id)) continue;
    if (isView(t)) views.push(`${t.id} added`);
    else addedTables.push(t);
  }
  for (const t of droppedTables) ops.push({ kind: "dropTable", table: t });
  for (const t of addedTables) ops.push({ kind: "createTable", table: t });
  for (const d of droppedTables) {
    const twin = addedTables.find((a) => tableShape(a) === tableShape(d));
    if (twin) hints.push(`${twin.id} looks like a rename of ${d.id}: the script drops and creates it, losing its data`);
  }

  // Foreign keys: a changed key (columns, target or actions) is dropped and added again.
  const oldRefs = new Set(from.refs.map(refKey));
  const newRefs = new Set(to.refs.map(refKey));
  const viewIds = new Set([...from.tables, ...to.tables].filter(isView).map((t) => t.id));
  const onView = (r: MRef) => viewIds.has(r.from.table) || viewIds.has(r.to.table);
  for (const r of from.refs) if (!newRefs.has(refKey(r)) && !onView(r)) ops.push({ kind: "dropForeignKey", ref: r });
  for (const r of to.refs) if (!oldRefs.has(refKey(r)) && !onView(r)) ops.push({ kind: "addForeignKey", ref: r });

  const skippedRefs = [...new Set([...from.skippedRefs, ...to.skippedRefs])];
  return { ops, hints, views, skippedRefs };
}

/** One line per operation, for the dialog's list. */
export function describeOp(op: Op): string {
  const t = (table: MTable) => table.id;
  switch (op.kind) {
    case "createTable":
      return `Create table ${t(op.table)}`;
    case "dropTable":
      return `Drop table ${t(op.table)}`;
    case "addColumn":
      return `Add column ${t(op.table)}.${op.column.name} (${op.column.type})`;
    case "dropColumn":
      return `Drop column ${t(op.table)}.${op.column.name}`;
    case "alterColumn": {
      const parts = op.changes.map((c) =>
        c === "type"
          ? `type ${op.before.type} → ${op.after.type}`
          : c === "notNull"
            ? op.after.notNull
              ? "NOT NULL"
              : "nullable"
            : c === "default"
              ? `default ${op.before.default?.value ?? "none"} → ${op.after.default?.value ?? "none"}`
              : op.after.increment
                ? "increment"
                : "no increment",
      );
      return `Change column ${t(op.table)}.${op.after.name}: ${parts.join(", ")}`;
    }
    case "addPrimaryKey":
      return `Add primary key ${t(op.table)}(${op.columns.join(", ")})`;
    case "dropPrimaryKey":
      return `Drop primary key ${t(op.table)}(${op.columns.join(", ")})`;
    case "addUnique":
      return `Add unique ${t(op.table)}.${op.column}`;
    case "dropUnique":
      return `Drop unique ${t(op.table)}.${op.column}`;
    case "addIndex":
      return `Add index ${op.index.name ?? ""} on ${t(op.table)}(${op.index.columns.map((c) => c.value).join(", ")})`.replace("  ", " ");
    case "dropIndex":
      return `Drop index ${op.index.name ?? ""} on ${t(op.table)}(${op.index.columns.map((c) => c.value).join(", ")})`.replace("  ", " ");
    case "addCheck":
      return `Add check on ${t(op.table)}${op.column ? `.${op.column}` : ""}: ${op.check.expression}`;
    case "dropCheck":
      return `Drop check on ${t(op.table)}${op.column ? `.${op.column}` : ""}: ${op.check.expression}`;
    case "addForeignKey":
      return `Add foreign key ${op.ref.from.table}(${op.ref.from.columns.join(", ")}) → ${op.ref.to.table}(${op.ref.to.columns.join(", ")})`;
    case "dropForeignKey":
      return `Drop foreign key ${op.ref.from.table}(${op.ref.from.columns.join(", ")}) → ${op.ref.to.table}(${op.ref.to.columns.join(", ")})`;
    case "createEnum":
      return `Create enum ${op.enum.id} (${op.enum.values.join(", ")})`;
    case "dropEnum":
      return `Drop enum ${op.enum.id}`;
    case "addEnumValue":
      return `Add value '${op.value}' to enum ${op.enum.id}`;
    case "removeEnumValue":
      return `Remove value '${op.value}' from enum ${op.enum.id}`;
  }
}
