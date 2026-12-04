import type { ColumnHit, FindTable, TableHit } from "../core/tauri-api.service";
import { isView, type VTable } from "../diagram/view-model";
import { type CondNode, type GroupNode, newId, SEARCH_COLUMN } from "../filter/model";

/** What a search looks for, and how. */
export interface FindQuery {
  text: string;
  /** The whole value instead of text that contains it. */
  exact: boolean;
  /** Case-sensitive (contains only). */
  cs: boolean;
}

export interface FindScope {
  /** Views are searched too (they repeat their tables' rows, so not by default). */
  views: boolean;
  /** Only the tables shown on the diagram. */
  visibleOnly: boolean;
}

/**
 * `find ORD-77` (or `find: ORD-77`) typed in the palette: the value to look for in every table.
 * Null when the text is not that (the palette searches as usual).
 */
export function parseFindQuery(text: string): string | null {
  const m = /^\s*find(?::\s*|\s+)(\S.*)$/i.exec(text);
  return m ? m[1].trim() : null;
}

/** The tables a search reads, in diagram order. */
export function findTables(tables: readonly VTable[], hidden: ReadonlySet<string>, scope: FindScope): FindTable[] {
  return tables.filter((t) => (scope.views || !isView(t)) && !(scope.visibleOnly && hidden.has(t.id))).map((t) => ({ schema: t.schema, table: t.name }));
}

/** The diagram's id of a searched table. */
export function hitTableId(hit: Pick<TableHit, "schema" | "table">): string {
  return `${hit.schema}.${hit.table}`;
}

/**
 * The filter that shows a result's rows in the data browser: the value in any column, or in the
 * one column clicked (as the search matched it: equal, or containing). Marked as navigation, so
 * it does not replace the table's remembered filter.
 */
export function hitFilter(query: FindQuery, column?: ColumnHit): GroupNode {
  const cond: CondNode = column
    ? { t: "cond", id: newId(), column: column.name, op: column.equal ? "eq" : "contains", args: [query.text], origin: "nav" }
    : { t: "cond", id: newId(), column: SEARCH_COLUMN, op: "contains", args: [query.text], origin: "nav" };
  if (query.cs && cond.op === "contains") cond.cs = true;
  return { t: "group", id: newId(), op: "and", items: [cond] };
}

/** Tables with matches and tables not searched, apart; searched tables without matches only count. */
export interface FindResults {
  matched: TableHit[];
  /** Timed out or failed. */
  unsearched: TableHit[];
  done: number;
}

export const NO_RESULTS: FindResults = { matched: [], unsearched: [], done: 0 };

/** The results with one more table's outcome. A table searched again replaces its earlier outcome. */
export function addHit(results: FindResults, hit: TableHit): FindResults {
  const id = hitTableId(hit);
  const other = (h: TableHit) => hitTableId(h) !== id;
  const again = results.matched.some((h) => !other(h)) || results.unsearched.some((h) => !other(h));
  const matched = results.matched.filter(other);
  const unsearched = results.unsearched.filter(other);
  if (hit.status === "matched") matched.push(hit);
  else if (hit.status === "timedOut" || hit.status === "failed") unsearched.push(hit);
  return { matched, unsearched, done: results.done + (again ? 0 : 1) };
}

/** "3 rows", "1 row", with thousands separators. */
export function rowsLabel(n: number): string {
  return `${n.toLocaleString("en-US")} ${n === 1 ? "row" : "rows"}`;
}

/** The progress line: "Searched 41 of 212 tables · 2 with matches". */
export function progressLabel(results: FindResults, total: number, running: boolean): string {
  const tables = `${total.toLocaleString("en-US")} ${total === 1 ? "table" : "tables"}`;
  const head = running ? `Searched ${results.done.toLocaleString("en-US")} of ${tables}` : `Searched ${tables}`;
  const found = results.matched.length ? `${results.matched.length} with matches` : running ? "no matches yet" : "no matches";
  const skipped = results.unsearched.length ? ` · ${results.unsearched.length} not searched` : "";
  return `${head} · ${found}${skipped}`;
}
