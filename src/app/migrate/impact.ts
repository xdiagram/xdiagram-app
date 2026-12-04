import type { CodeUsage } from "../code/code-index";
import type { SqlDialect } from "../export/type-map";
import { isWidening } from "./alter-sql";
import type { SchemaDiff } from "./diff";

/** A change of the migration that code of the linked folder still relies on. */
export interface CodeImpact {
  /** `users` or `users.nick`. */
  what: string;
  change: "dropped" | "type changed";
  table: string;
  column: string | null;
  /** Files that read or write it (models and migrations count too, weak matches do not). */
  files: number;
  writes: number;
  usages: CodeUsage[];
}

/**
 * What the script drops or retypes that code uses: dropped tables and columns, and type changes
 * that are not a plain widening. Migrations and weak matches are left out.
 */
export function impactOf(diff: SchemaDiff, usages: readonly CodeUsage[], source: SqlDialect | null): CodeImpact[] {
  const live = usages.filter((u) => u.kind !== "migration" && u.confidence !== "low");
  const out: CodeImpact[] = [];
  const add = (table: string, label: string, column: string | null, change: CodeImpact["change"]) => {
    const hits = live.filter((u) => u.table === table && (column === null || u.column === column));
    if (!hits.length) return;
    const files = new Set(hits.map((u) => u.file));
    const writes = new Set(hits.filter((u) => u.kind === "write").map((u) => u.file));
    out.push({ what: column ? `${label}.${column}` : label, change, table, column, files: files.size, writes: writes.size, usages: hits });
  };
  for (const op of diff.ops) {
    if (op.kind === "dropTable") add(op.table.id, op.table.name, null, "dropped");
    else if (op.kind === "dropColumn") add(op.table.id, op.table.name, op.column.name, "dropped");
    else if (op.kind === "alterColumn" && op.changes.includes("type") && !isWidening(op.before.type, op.after.type, source)) {
      add(op.table.id, op.table.name, op.after.name, "type changed");
    }
  }
  // Drops first: they break code for certain.
  return out.sort((a, b) => (a.change === b.change ? 0 : a.change === "dropped" ? -1 : 1));
}

/** One line per impact for the script's header: `users.nick (dropped): src/a.ts:12, … (3 files)`. */
export function impactLines(impacts: readonly CodeImpact[]): string[] {
  return impacts.map((i) => {
    const first = new Map<string, number>();
    for (const u of i.usages) if (!first.has(u.file)) first.set(u.file, u.line);
    const places = [...first].map(([file, line]) => `${file}:${line}`);
    const shown = places.slice(0, 3).join(", ") + (places.length > 3 ? `, +${places.length - 3} more` : "");
    return `${i.what} (${i.change}) is used in ${i.files} file${i.files === 1 ? "" : "s"}${i.writes ? `, written in ${i.writes}` : ""}: ${shown}`;
  });
}
