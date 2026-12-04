/**
 * Linked code: what a local code folder does with the database's tables, as the Rust indexer
 * (`xdiagram-core/src/code`) reports it, and the summaries the app shows.
 */

export type UsageKind = "read" | "write" | "model" | "migration" | "reference";
export type UsageVia = "sql" | "prisma" | "typeorm" | "django" | "sqlalchemy" | "efcore" | "jpa" | "doctrine" | "ecto" | "name";
export type Confidence = "low" | "medium" | "high";

/** A place in the code that uses a table, or one of its columns. */
export interface CodeUsage {
  /** Relative to the linked folder, `/`-separated. */
  file: string;
  line: number;
  col: number;
  /** The table's id on the diagram (`schema.table`). */
  table: string;
  column?: string;
  kind: UsageKind;
  via: UsageVia;
  confidence: Confidence;
  snippet: string;
}

export interface ModelMap {
  file: string;
  line: number;
  class: string;
  table: string;
  fields: { field: string; column: string; line: number }[];
  via: UsageVia;
}

export interface CodeIndex {
  root: string;
  filesScanned: number;
  truncated: boolean;
  usages: CodeUsage[];
  models: ModelMap[];
  /** Milliseconds since the epoch. */
  builtAt: number;
}

/** A table the indexer looks for, with its columns. */
export interface CodeTableNames {
  schema: string;
  name: string;
  columns: string[];
}

export type OpenCodeIn = "vscode" | "jetbrains" | "system";
export const OPEN_CODE_IN: OpenCodeIn[] = ["vscode", "jetbrains", "system"];

export const KIND_LABEL: Record<UsageKind, string> = {
  read: "reads",
  write: "writes",
  model: "model",
  migration: "migration",
  reference: "mentions",
};

export const VIA_LABEL: Record<UsageVia, string> = {
  sql: "SQL",
  prisma: "Prisma",
  typeorm: "TypeORM",
  django: "Django",
  sqlalchemy: "SQLAlchemy",
  efcore: "EF Core",
  jpa: "JPA",
  doctrine: "Doctrine",
  ecto: "Ecto",
  name: "name",
};

/** Usages worth showing: low-confidence ones (a short or common table name in a string) only when asked. */
export function visible(usages: readonly CodeUsage[], weak: boolean): CodeUsage[] {
  return weak ? [...usages] : usages.filter((u) => u.confidence !== "low");
}

/** Usages per table id. */
export function byTable(usages: readonly CodeUsage[]): Map<string, CodeUsage[]> {
  const out = new Map<string, CodeUsage[]>();
  for (const u of usages) {
    const list = out.get(u.table);
    if (list) list.push(u);
    else out.set(u.table, [u]);
  }
  return out;
}

/** A table's code in short: how many files read, write, map or migrate it. */
export interface TableCodeSummary {
  files: number;
  /** Files that run code against the table (reads or writes, not models or migrations). */
  codeFiles: number;
  reads: number;
  writes: number;
}

export function summarize(usages: readonly CodeUsage[]): TableCodeSummary {
  const files = new Set<string>();
  const code = new Set<string>();
  const reads = new Set<string>();
  const writes = new Set<string>();
  for (const u of usages) {
    files.add(u.file);
    if (u.kind === "read" || u.kind === "write") code.add(u.file);
    if (u.kind === "read") reads.add(u.file);
    if (u.kind === "write") writes.add(u.file);
  }
  return { files: files.size, codeFiles: code.size, reads: reads.size, writes: writes.size };
}

/** A table's usages grouped by file, files with writes first, then by path. */
export interface FileUsages {
  file: string;
  kinds: UsageKind[];
  usages: CodeUsage[];
}

const KIND_ORDER: UsageKind[] = ["write", "read", "model", "migration", "reference"];

export function groupByFile(usages: readonly CodeUsage[]): FileUsages[] {
  const files = new Map<string, CodeUsage[]>();
  for (const u of usages) {
    const list = files.get(u.file);
    if (list) list.push(u);
    else files.set(u.file, [u]);
  }
  const rank = (g: FileUsages) => Math.min(...g.kinds.map((k) => KIND_ORDER.indexOf(k)));
  return [...files.entries()]
    .map(([file, list]) => ({
      file,
      usages: [...list].sort((a, b) => a.line - b.line || a.col - b.col),
      kinds: KIND_ORDER.filter((k) => list.some((u) => u.kind === k)),
    }))
    .sort((a, b) => rank(a) - rank(b) || a.file.localeCompare(b.file));
}

/**
 * The columns of a table no code names. A model that maps the column counts; a migration that
 * created it does not. Only a hint: code that builds column names at run time, or selects `*`,
 * is not seen.
 */
export function unreferencedColumns(columns: readonly string[], usages: readonly CodeUsage[]): string[] {
  const named = new Set(usages.filter((u) => u.column && u.kind !== "migration").map((u) => u.column!));
  return columns.filter((c) => !named.has(c));
}

/** An action flow saved in the linked folder's `docs/flows/` (by an agent, or by hand). */
export interface FlowInfo {
  name: string;
  title: string;
  /** As saved: `schema.table`, or a bare name. */
  tables: string[];
  summary: string;
  savedBy: string;
  /** Relative to the code folder. */
  file: string;
}

export interface Flow extends FlowInfo {
  mermaid: string;
}

/**
 * The diagram's tables a flow names: by id (`schema.table`), else by a bare name that only one
 * table has. Unknown names are returned apart.
 */
export function flowTables(names: readonly string[], tables: readonly { id: string; name: string }[]): { ids: string[]; unknown: string[] } {
  const byId = new Map(tables.map((t) => [t.id.toLowerCase(), t.id]));
  const byName = new Map<string, string[]>();
  for (const t of tables) byName.set(t.name.toLowerCase(), [...(byName.get(t.name.toLowerCase()) ?? []), t.id]);
  const ids: string[] = [];
  const unknown: string[] = [];
  for (const n of names) {
    const lower = n.toLowerCase();
    const bare = byName.get(lower.slice(lower.lastIndexOf(".") + 1)) ?? [];
    const id = byId.get(lower) ?? (bare.length === 1 ? bare[0] : undefined);
    if (id === undefined) unknown.push(n);
    else if (!ids.includes(id)) ids.push(id);
  }
  return { ids, unknown };
}
