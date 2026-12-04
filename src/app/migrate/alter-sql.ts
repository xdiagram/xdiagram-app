/**
 * A schema diff as a migration script for PostgreSQL, MySQL or SQL Server. The script is shown,
 * copied or saved, never run. Statements come in an order that works: foreign keys and
 * constraints that go away are dropped first, then enums, columns and tables change, then new
 * tables, columns, constraints and foreign keys are added. Anything that may lose data or fail
 * on existing rows is marked with a comment and listed in the header.
 */
import { translateExpr } from "../export/ddl-translate";
import { sqlComment } from "../export/sql-comment";
import { quoteIdent } from "../export/sql-quote";
import { classifyType, convertType, type SqlDialect } from "../export/type-map";
import type { Op, SchemaDiff } from "./diff";
import { DEFAULT_SCHEMA, type MCheck, type MColumn, type MEnum, type MIndex, type MRef, type MTable, type SchemaModel } from "./schema-model";

export type MigrationDialect = "postgres" | "mysql" | "mssql";

export const MIGRATION_DIALECTS: { value: MigrationDialect; label: string }[] = [
  { value: "postgres", label: "PostgreSQL" },
  { value: "mysql", label: "MySQL" },
  { value: "mssql", label: "SQL Server" },
];

export interface MigrationOptions {
  target: MigrationDialect;
  /** The dialect the DBML's types are written in (null: unknown, types are kept). */
  source: SqlDialect | null;
  fromLabel: string;
  toLabel: string;
  now?: Date;
  /** What the script changes that the linked code still uses (see `impact.ts`). */
  codeImpact?: string[];
}

export interface Migration {
  sql: string;
  /** Statements that may lose data or fail, and things left out: also in the script's header. */
  warnings: string[];
  statements: number;
}

/**
 * Whether a type change can neither fail nor lose data: a longer varchar, varchar to text, a
 * wider integer, or a decimal with more digits before and after the point.
 */
export function isWidening(before: string, after: string, source: SqlDialect | null): boolean {
  const a = classifyType(before, source);
  const b = classifyType(after, source);
  if (!a || !b) return false;
  const ints = ["smallint", "int", "bigint"];
  if (ints.includes(a.kind) && ints.includes(b.kind)) return ints.indexOf(b.kind) >= ints.indexOf(a.kind);
  if (a.kind === "varchar" && b.kind === "text") return true;
  if (a.kind === "varchar" && b.kind === "varchar") return b.length === undefined || (a.length !== undefined && b.length >= a.length);
  if (a.kind === "decimal" && b.kind === "decimal" && a.precision !== undefined && b.precision !== undefined) {
    const as = a.scale ?? 0;
    const bs = b.scale ?? 0;
    return bs >= as && b.precision - bs >= a.precision - as;
  }
  return false;
}

const INT_TYPES =/^(smallint|int|int2|int4|int8|integer|bigint|serial|bigserial|smallserial|mediumint|tinyint)\b/i;

/** Splits a `schema.name` id (the schema never contains a dot). */
function splitId(id: string): { schema: string; name: string } {
  const dot = id.indexOf(".");
  return { schema: id.slice(0, dot), name: id.slice(dot + 1) };
}

export function renderMigration(diff: SchemaDiff, models: { from: SchemaModel; to: SchemaModel }, opts: MigrationOptions): Migration {
  const d = opts.target;
  const q = (name: string) => quoteIdent(name, d);
  const warnings: string[] = [];
  const enums = new Map<string, MEnum>([...models.from.enums, ...models.to.enums].map((e) => [e.id, e]));
  let varCounter = 0;
  const nextVar = (prefix: string) => `@${prefix}${++varCounter}`;

  const qualified = (schema: string, name: string) => (schema === DEFAULT_SCHEMA ? q(name) : `${q(schema)}.${q(name)}`);
  const tableName = (t: MTable | string) => {
    const { schema, name } = typeof t === "string" ? splitId(t) : t;
    return qualified(schema, name);
  };
  /** `N'schema.table'` for SQL Server's OBJECT_ID. */
  const objectId = (t: MTable) => `N'${(t.schema === DEFAULT_SCHEMA ? `[${t.name}]` : `[${t.schema}].[${t.name}]`).replace(/'/g, "''")}'`;
  const nameOf = (t: MTable | string) => (typeof t === "string" ? splitId(t).name : t.name);
  const list = (cols: string[]) => cols.map(q).join(", ");
  const literal = (s: string) => (d === "mssql" ? `N'${s.replace(/'/g, "''")}'` : d === "mysql" ? `'${s.replace(/\\/g, "\\\\").replace(/'/g, "''")}'` : `'${s.replace(/'/g, "''")}'`);

  // ---------------------------------------------------------------- columns

  function columnType(c: MColumn): string {
    const e = c.enumRef ? enums.get(c.enumRef) : undefined;
    if (e) {
      if (d === "postgres") return qualified(e.schema, e.name);
      if (d === "mysql") return `enum(${e.values.map(literal).join(", ")})`;
      return "nvarchar(255)";
    }
    return convertType(c.type, opts.source, d)?.type ?? c.type;
  }

  function expression(expr: string, what: string): string | null {
    const out = translateExpr(expr, opts.source, d);
    if (out === null) warnings.push(`${what} \`${expr}\` has no ${d === "postgres" ? "PostgreSQL" : d === "mysql" ? "MySQL" : "SQL Server"} equivalent and was left out`);
    return out;
  }

  function defaultSql(c: MColumn, where: string): string | null {
    const v = c.default;
    if (!v) return null;
    switch (v.kind) {
      case "string":
        return literal(v.value);
      case "number":
        return v.value;
      case "boolean": {
        const on = v.value.toLowerCase() === "true";
        return d === "mssql" ? (on ? "1" : "0") : on ? "TRUE" : "FALSE";
      }
      default:
        return expression(v.value, `The default of ${where}`);
    }
  }

  function identity(c: MColumn): string {
    if (!c.increment) return "";
    if (d === "postgres") return INT_TYPES.test(columnType(c)) ? " GENERATED BY DEFAULT AS IDENTITY" : "";
    if (d === "mysql") return " AUTO_INCREMENT";
    return " IDENTITY(1,1)";
  }

  /** `name type [identity] [NOT NULL] [DEFAULT x]` (keys and checks are written separately). */
  function columnDef(t: MTable, c: MColumn, { withDefault = true } = {}): string {
    const parts = [`${q(c.name)} ${columnType(c)}${identity(c)}`];
    if (c.notNull || t.primaryKey.includes(c.name)) parts.push("NOT NULL");
    else if (d === "mssql") parts.push("NULL");
    const def = withDefault && !c.increment ? defaultSql(c, `${t.name}.${c.name}`) : null;
    if (def !== null) parts.push(`DEFAULT ${def}`);
    return parts.join(" ");
  }

  /** SQL Server stores an enum column as text: its values become a CHECK. */
  const enumCheck = (c: MColumn): string | null => {
    const e = d === "mssql" && c.enumRef ? enums.get(c.enumRef) : undefined;
    return e ? `CHECK (${q(c.name)} IN (${e.values.map(literal).join(", ")}))` : null;
  };

  const checkSql = (k: MCheck, column: string | null, t: MTable) => {
    const expr = expression(k.expression, `The check on ${t.name}${column ? `.${column}` : ""}`);
    if (expr === null) return null;
    return `${k.name ? `CONSTRAINT ${q(k.name)} ` : ""}CHECK (${expr})`;
  };

  function indexColumns(t: MTable, ix: MIndex): string | null {
    const cols: string[] = [];
    for (const c of ix.columns) {
      if (c.kind === "column") cols.push(q(c.value));
      else if (d === "postgres") cols.push(`(${c.value})`);
      else if (d === "mysql") cols.push(`(${c.value})`);
      else {
        warnings.push(`Index ${ix.name ?? "on " + t.name} uses an expression, which SQL Server indexes cannot: left out`);
        return null;
      }
    }
    return cols.join(", ");
  }

  const indexName = (t: MTable, ix: MIndex) =>
    ix.name ?? `${t.name}_${ix.columns.map((c) => (c.kind === "column" ? c.value : "expr")).join("_")}_${ix.unique ? "key" : "idx"}`.slice(0, 63);

  function createIndex(t: MTable, ix: MIndex): string | null {
    const cols = indexColumns(t, ix);
    if (cols === null) return null;
    const using = d === "postgres" && ix.type && ix.type.toLowerCase() !== "btree" ? ` USING ${ix.type.toLowerCase()}` : "";
    return `CREATE ${ix.unique ? "UNIQUE " : ""}INDEX ${q(indexName(t, ix))} ON ${tableName(t)}${using} (${cols});`;
  }

  const action = (a: string | null) => {
    if (!a) return null;
    const up = a.toUpperCase().replace(/_/g, " ");
    if (up === "NO ACTION") return null;
    if (d === "mssql" && up === "RESTRICT") return null; // SQL Server's default behaves like RESTRICT
    return up;
  };

  function foreignKey(r: MRef): string {
    const del = action(r.onDelete);
    const upd = action(r.onUpdate);
    return (
      `ALTER TABLE ${tableName(r.from.table)} ADD ${r.name ? `CONSTRAINT ${q(r.name)} ` : ""}` +
      `FOREIGN KEY (${list(r.from.columns)}) REFERENCES ${tableName(r.to.table)} (${list(r.to.columns)})` +
      `${del ? ` ON DELETE ${del}` : ""}${upd ? ` ON UPDATE ${upd}` : ""};`
    );
  }

  // ------------------------------------------------- SQL Server: constraints by lookup

  /** Drops the constraint the catalog query finds (SQL Server names unnamed constraints at random). */
  function mssqlDropFound(t: MTable, lookup: string, what: string): string[] {
    const v = nextVar("c");
    return [
      `-- ${what}: SQL Server named it, so look the name up.`,
      `DECLARE ${v} sysname = (${lookup});`,
      `IF ${v} IS NOT NULL EXEC(N'ALTER TABLE ${tableName(t).replace(/'/g, "''")} DROP CONSTRAINT ' + QUOTENAME(${v}));`,
    ];
  }
  const mssqlDropDefault = (t: MTable, column: string) =>
    mssqlDropFound(
      t,
      `SELECT name FROM sys.default_constraints WHERE parent_object_id = OBJECT_ID(${objectId(t)}) ` +
        `AND parent_column_id = COLUMNPROPERTY(OBJECT_ID(${objectId(t)}), N'${column.replace(/'/g, "''")}', 'ColumnId')`,
      `Default of ${t.name}.${column}`,
    );

  // ---------------------------------------------------------------- operations

  const sections: Record<string, string[]> = {
    "Drop foreign keys": [],
    "Drop indexes and constraints": [],
    Enums: [],
    "Change columns": [],
    "Drop columns": [],
    "Drop tables": [],
    "Drop enums": [],
    "Create tables": [],
    "Add columns": [],
    "Add indexes and constraints": [],
    "Add foreign keys": [],
  };
  const emit = (section: keyof typeof sections, ...lines: (string | null)[]) => {
    for (const l of lines) if (l !== null) sections[section].push(l);
  };
  const danger = (section: keyof typeof sections, warning: string) => {
    warnings.push(warning);
    emit(section, `-- ⚠ ${warning}`);
  };
  const unnamed = (what: string) => `-- ${what} has no name in the DBML; the default name is assumed.`;
  const enumsToRewrite = new Set<string>(); // MySQL: enum columns to MODIFY after an enum changed

  function createTable(t: MTable): void {
    const lines = t.columns.map((c) => columnDef(t, c));
    if (t.primaryKey.length) lines.push(`${t.primaryKeyName ? `CONSTRAINT ${q(t.primaryKeyName)} ` : ""}PRIMARY KEY (${list(t.primaryKey)})`);
    for (const c of t.columns) {
      if (c.unique && !(t.primaryKey.length === 1 && t.primaryKey[0] === c.name)) lines.push(`UNIQUE (${q(c.name)})`);
      for (const k of c.checks) lines.push(checkSql(k, c.name, t) ?? "");
      lines.push(enumCheck(c) ?? "");
    }
    for (const k of t.checks) lines.push(checkSql(k, null, t) ?? "");
    emit("Create tables", `CREATE TABLE ${tableName(t)} (\n  ${lines.filter(Boolean).join(",\n  ")}\n);`);
    for (const ix of t.indexes) emit("Create tables", createIndex(t, ix));
  }

  function alterColumn(op: Extract<Op, { kind: "alterColumn" }>): void {
    const { table: t, before, after, changes } = op;
    const where = `${t.name}.${after.name}`;
    if (changes.includes("type") && !isWidening(before.type, after.type, opts.source)) danger("Change columns", `${where}: type ${before.type} → ${after.type} may fail or lose data on existing rows`);
    if (changes.includes("notNull") && after.notNull) danger("Change columns", `${where}: NOT NULL fails if the column holds NULLs`);
    if (changes.includes("increment")) {
      warnings.push(`${where}: increment changed; change it by hand (identity / auto-increment cannot be altered portably)`);
      emit("Change columns", `-- ${where}: increment ${after.increment ? "added" : "removed"}; not migrated, change it by hand.`);
    }
    const rest = changes.filter((c) => c !== "increment");
    if (!rest.length) return;
    const tn = tableName(t);
    const col = q(after.name);
    if (d === "mysql") {
      emit("Change columns", `ALTER TABLE ${tn} MODIFY COLUMN ${columnDef(t, after)};`);
      return;
    }
    if (d === "postgres") {
      if (rest.includes("type")) {
        const ty = columnType(after);
        emit("Change columns", `ALTER TABLE ${tn} ALTER COLUMN ${col} TYPE ${ty} USING ${col}::${ty};`);
      }
      if (rest.includes("notNull")) emit("Change columns", `ALTER TABLE ${tn} ALTER COLUMN ${col} ${after.notNull ? "SET" : "DROP"} NOT NULL;`);
      if (rest.includes("default")) {
        const def = defaultSql(after, where);
        emit("Change columns", def === null ? `ALTER TABLE ${tn} ALTER COLUMN ${col} DROP DEFAULT;` : `ALTER TABLE ${tn} ALTER COLUMN ${col} SET DEFAULT ${def};`);
      }
      return;
    }
    // SQL Server: type and nullability together; a default is a constraint of its own.
    if (rest.includes("type") || rest.includes("notNull")) {
      emit("Change columns", `ALTER TABLE ${tn} ALTER COLUMN ${col} ${columnType(after)} ${after.notNull ? "NOT NULL" : "NULL"};`);
    }
    if (rest.includes("default")) {
      emit("Change columns", ...mssqlDropDefault(t, after.name));
      const def = defaultSql(after, where);
      if (def !== null) emit("Change columns", `ALTER TABLE ${tn} ADD DEFAULT ${def} FOR ${col};`);
    }
  }

  function dropIndex(t: MTable, ix: MIndex): void {
    if (!ix.name) {
      warnings.push(`An unnamed index on ${t.name}(${ix.columns.map((c) => c.value).join(", ")}) was removed: drop it by hand`);
      emit("Drop indexes and constraints", `-- Unnamed index on ${t.name}(${ix.columns.map((c) => c.value).join(", ")}): drop it by hand.`);
      return;
    }
    const name = q(ix.name);
    if (d === "postgres") {
      // A unique index may back a constraint, which must be dropped instead; one of the two is a no-op.
      if (ix.unique) emit("Drop indexes and constraints", `ALTER TABLE ${tableName(t)} DROP CONSTRAINT IF EXISTS ${name};`);
      emit("Drop indexes and constraints", `DROP INDEX IF EXISTS ${t.schema === DEFAULT_SCHEMA ? name : `${q(t.schema)}.${name}`};`);
    } else if (d === "mysql") {
      emit("Drop indexes and constraints", `DROP INDEX ${name} ON ${tableName(t)};`);
    } else if (ix.unique) {
      emit(
        "Drop indexes and constraints",
        `IF EXISTS (SELECT 1 FROM sys.key_constraints WHERE parent_object_id = OBJECT_ID(${objectId(t)}) AND name = N'${ix.name.replace(/'/g, "''")}')`,
        `  ALTER TABLE ${tableName(t)} DROP CONSTRAINT ${name};`,
        `ELSE DROP INDEX ${name} ON ${tableName(t)};`,
      );
    } else {
      emit("Drop indexes and constraints", `DROP INDEX ${name} ON ${tableName(t)};`);
    }
  }

  function dropCheck(t: MTable, k: MCheck, column: string | null): void {
    const tn = tableName(t);
    if (k.name) {
      emit("Drop indexes and constraints", d === "mysql" ? `ALTER TABLE ${tn} DROP CHECK ${q(k.name)};` : `ALTER TABLE ${tn} DROP CONSTRAINT ${q(k.name)};`);
      return;
    }
    if (d === "postgres" && column) {
      emit("Drop indexes and constraints", unnamed(`The check on ${t.name}.${column}`), `ALTER TABLE ${tn} DROP CONSTRAINT IF EXISTS ${q(`${t.name}_${column}_check`)};`);
      return;
    }
    warnings.push(`An unnamed check on ${t.name} (\`${k.expression}\`) was removed: drop it by hand`);
    emit("Drop indexes and constraints", sqlComment(`Unnamed check on ${t.name} (${k.expression}): drop it by hand.`));
  }

  function dropForeignKey(r: MRef): void {
    const t = tableName(r.from.table);
    const from = nameOf(r.from.table);
    if (r.name) {
      emit("Drop foreign keys", d === "mysql" ? `ALTER TABLE ${t} DROP FOREIGN KEY ${q(r.name)};` : `ALTER TABLE ${t} DROP CONSTRAINT ${q(r.name)};`);
      return;
    }
    if (d === "postgres") {
      emit("Drop foreign keys", unnamed(`The foreign key ${from}(${r.from.columns.join(", ")})`), `ALTER TABLE ${t} DROP CONSTRAINT IF EXISTS ${q(`${from}_${r.from.columns.join("_")}_fkey`)};`);
      return;
    }
    if (d === "mssql") {
      const { schema, name } = splitId(r.from.table);
      const tbl: MTable = { id: r.from.table, schema, name, kind: "table", columns: [], primaryKey: [], primaryKeyName: null, indexes: [], checks: [] };
      emit(
        "Drop foreign keys",
        ...mssqlDropFound(
          tbl,
          `SELECT TOP 1 fk.name FROM sys.foreign_keys fk JOIN sys.foreign_key_columns fc ON fc.constraint_object_id = fk.object_id ` +
            `WHERE fk.parent_object_id = OBJECT_ID(${objectId(tbl)}) AND COL_NAME(fc.parent_object_id, fc.parent_column_id) = N'${r.from.columns[0].replace(/'/g, "''")}' ` +
            `AND fk.referenced_object_id = OBJECT_ID(${objectId({ ...tbl, ...splitId(r.to.table) })})`,
          `Foreign key ${from}(${r.from.columns.join(", ")})`,
        ),
      );
      return;
    }
    warnings.push(`The foreign key ${from}(${r.from.columns.join(", ")}) has no name in the DBML: look it up and drop it by hand`);
    emit(
      "Drop foreign keys",
      `-- Foreign key ${from}(${r.from.columns.join(", ")}) → ${nameOf(r.to.table)} has no name in the DBML; find it with:`,
      `-- SELECT constraint_name FROM information_schema.key_column_usage WHERE table_name = '${from}' AND column_name = '${r.from.columns[0]}' AND referenced_table_name = '${nameOf(r.to.table)}';`,
      `-- ALTER TABLE ${t} DROP FOREIGN KEY <name>;`,
    );
  }

  for (const op of diff.ops) {
    switch (op.kind) {
      case "dropForeignKey":
        dropForeignKey(op.ref);
        break;
      case "addForeignKey":
        emit("Add foreign keys", foreignKey(op.ref));
        break;
      case "dropIndex":
        dropIndex(op.table, op.index);
        break;
      case "addIndex":
        emit("Add indexes and constraints", createIndex(op.table, op.index));
        break;
      case "dropPrimaryKey": {
        const tn = tableName(op.table);
        if (d === "mysql") emit("Drop indexes and constraints", `ALTER TABLE ${tn} DROP PRIMARY KEY;`);
        else if (d === "postgres") {
          if (!op.name) emit("Drop indexes and constraints", unnamed(`The primary key of ${op.table.name}`));
          emit("Drop indexes and constraints", `ALTER TABLE ${tn} DROP CONSTRAINT ${q(op.name ?? `${op.table.name}_pkey`)};`);
        } else if (op.name) emit("Drop indexes and constraints", `ALTER TABLE ${tn} DROP CONSTRAINT ${q(op.name)};`);
        else
          emit(
            "Drop indexes and constraints",
            ...mssqlDropFound(op.table, `SELECT name FROM sys.key_constraints WHERE parent_object_id = OBJECT_ID(${objectId(op.table)}) AND type = 'PK'`, `Primary key of ${op.table.name}`),
          );
        break;
      }
      case "addPrimaryKey":
        emit("Add indexes and constraints", `ALTER TABLE ${tableName(op.table)} ADD ${op.name && d !== "mysql" ? `CONSTRAINT ${q(op.name)} ` : ""}PRIMARY KEY (${list(op.columns)});`);
        break;
      case "dropUnique": {
        const tn = tableName(op.table);
        if (d === "mysql") emit("Drop indexes and constraints", `ALTER TABLE ${tn} DROP INDEX ${q(op.column)};`);
        else if (d === "postgres")
          emit("Drop indexes and constraints", unnamed(`The unique constraint on ${op.table.name}.${op.column}`), `ALTER TABLE ${tn} DROP CONSTRAINT IF EXISTS ${q(`${op.table.name}_${op.column}_key`)};`);
        else
          emit(
            "Drop indexes and constraints",
            ...mssqlDropFound(
              op.table,
              `SELECT TOP 1 kc.name FROM sys.key_constraints kc JOIN sys.index_columns ic ON ic.object_id = kc.parent_object_id AND ic.index_id = kc.unique_index_id ` +
                `WHERE kc.parent_object_id = OBJECT_ID(${objectId(op.table)}) AND kc.type = 'UQ' AND COL_NAME(ic.object_id, ic.column_id) = N'${op.column.replace(/'/g, "''")}' ` +
                `AND (SELECT COUNT(*) FROM sys.index_columns i2 WHERE i2.object_id = kc.parent_object_id AND i2.index_id = kc.unique_index_id) = 1`,
              `Unique constraint on ${op.table.name}.${op.column}`,
            ),
          );
        break;
      }
      case "addUnique":
        emit("Add indexes and constraints", `ALTER TABLE ${tableName(op.table)} ADD UNIQUE (${q(op.column)});`);
        break;
      case "dropCheck":
        dropCheck(op.table, op.check, op.column);
        break;
      case "addCheck": {
        const sql = checkSql(op.check, op.column, op.table);
        if (sql) emit("Add indexes and constraints", `ALTER TABLE ${tableName(op.table)} ADD ${sql};`);
        break;
      }
      case "createEnum":
        if (d === "postgres") emit("Enums", `CREATE TYPE ${qualified(op.enum.schema, op.enum.name)} AS ENUM (${op.enum.values.map(literal).join(", ")});`);
        break;
      case "dropEnum":
        if (d === "postgres") emit("Drop enums", `DROP TYPE ${qualified(op.enum.schema, op.enum.name)};`);
        break;
      case "addEnumValue":
        if (d === "postgres") emit("Enums", `ALTER TYPE ${qualified(op.enum.schema, op.enum.name)} ADD VALUE ${literal(op.value)};`);
        else if (d === "mysql") enumsToRewrite.add(op.enum.id);
        else warnings.push(`Enum ${op.enum.name} gained '${op.value}': update the CHECK constraints of its columns by hand`);
        break;
      case "removeEnumValue":
        if (d === "mysql") {
          enumsToRewrite.add(op.enum.id);
          warnings.push(`Rows holding '${op.value}' in columns of enum ${op.enum.name} fail or are emptied when the value is removed`);
        } else if (d === "postgres") {
          warnings.push(`PostgreSQL cannot remove '${op.value}' from enum ${op.enum.name} in place: recreate the type by hand`);
          emit("Enums", `-- ⚠ '${op.value}' is no longer in enum ${op.enum.name}; PostgreSQL cannot remove an enum value in place.`);
        } else warnings.push(`Enum ${op.enum.name} lost '${op.value}': update the CHECK constraints of its columns by hand`);
        break;
      case "alterColumn":
        alterColumn(op);
        break;
      case "dropColumn":
        danger("Drop columns", `Dropping ${op.table.name}.${op.column.name} deletes its data`);
        if (d === "mssql" && op.column.default) emit("Drop columns", ...mssqlDropDefault(op.table, op.column.name));
        emit("Drop columns", `ALTER TABLE ${tableName(op.table)} DROP COLUMN ${q(op.column.name)};`);
        break;
      case "addColumn": {
        const t = op.table;
        const c = op.column;
        if (c.notNull && !c.default && !c.increment) danger("Add columns", `Adding ${t.name}.${c.name} as NOT NULL without a default fails if the table has rows`);
        const extra: string[] = [];
        if (c.unique && !(t.primaryKey.length === 1 && t.primaryKey[0] === c.name)) extra.push("UNIQUE");
        for (const k of c.checks) {
          const sql = checkSql(k, c.name, t);
          if (sql) extra.push(sql);
        }
        const ec = enumCheck(c);
        if (ec) extra.push(ec);
        const def = [columnDef(t, c), ...extra].join(" ");
        emit("Add columns", `ALTER TABLE ${tableName(t)} ADD ${d === "mssql" ? "" : "COLUMN "}${def};`);
        break;
      }
      case "dropTable":
        danger("Drop tables", `Dropping table ${op.table.name} deletes its data`);
        emit("Drop tables", `DROP TABLE ${tableName(op.table)};`);
        break;
      case "createTable":
        createTable(op.table);
        break;
    }
  }

  // MySQL keeps enum values on the column: rewrite every column of a changed enum.
  if (enumsToRewrite.size) {
    const altered = new Set<string>();
    for (const o of diff.ops) {
      if (o.kind === "alterColumn") altered.add(`${o.table.id}.${o.after.name}`);
      if (o.kind === "addColumn") altered.add(`${o.table.id}.${o.column.name}`);
    }
    for (const t of models.to.tables) {
      for (const c of t.columns) {
        if (c.enumRef && enumsToRewrite.has(c.enumRef) && !altered.has(`${t.id}.${c.name}`)) {
          emit("Change columns", `ALTER TABLE ${tableName(t)} MODIFY COLUMN ${columnDef(t, c)};`);
        }
      }
    }
  }

  for (const h of diff.hints) warnings.push(h);
  for (const v of diff.views) warnings.push(`View ${v}: views are not migrated`);
  for (const r of diff.skippedRefs) warnings.push(`Many-to-many relationship ${r}: not a foreign key, not migrated`);

  const label = MIGRATION_DIALECTS.find((x) => x.value === d)!.label;
  const body: string[] = [];
  let statements = 0;
  for (const [title, lines] of Object.entries(sections)) {
    if (!lines.length) continue;
    body.push(`-- ${title}`, ...lines, "");
    statements += lines.filter((l) => !l.startsWith("--") && /;\s*$/.test(l)).length;
  }
  const header = [
    sqlComment(`${label} migration from ${opts.fromLabel} to ${opts.toLabel}, generated by xdiagram on ${(opts.now ?? new Date()).toISOString().slice(0, 10)}`),
    "-- Review before running; xdiagram never runs it.",
    ...(warnings.length ? ["--", "-- Check before running:", ...[...new Set(warnings)].map((w) => sqlComment(`  • ${w}`))] : []),
    ...(opts.codeImpact?.length ? ["--", "-- ⚠ Still used in code:", ...opts.codeImpact.map((w) => sqlComment(`  • ${w}`))] : []),
    "",
  ];
  const sql = body.length ? header.join("\n") + "\n" + body.join("\n").trimEnd() + "\n" : header.join("\n") + "\n-- No differences.\n";
  return { sql, warnings: [...new Set(warnings)], statements };
}
