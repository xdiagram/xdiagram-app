import { Injectable, computed, effect, inject, signal, untracked } from "@angular/core";

import {
  BrowseColumn,
  BrowseFilter,
  BrowseResult,
  ColKind,
  ConnectionInput,
  Engine,
  FilterIssue,
  ScanNote,
  TableInfo,
  TableProfile,
  TauriApi,
  ValuesResult,
  errorMessage,
  filterIssues,
} from "../core/tauri-api.service";
import { splitTableId } from "../diagram/canvas-edit";
import type { VRef } from "../diagram/view-model";
import { toCsv, toJson } from "../export/rows-export";
import { kindOf } from "../filter/kinds";
import type { RelContext } from "../filter/expression";
import { labelColumn } from "../filter/label-column";
import { type RelOption, relOptions, relatedTo } from "../filter/relations";
import type { FkRows, FkTarget } from "../filter/pickers";
import { type FilterNode, type GroupNode, LIMITS, newId, type SortKey, type WireNode } from "../filter/model";
import { parseQuick } from "../filter/quick-syntax";
import { type DbMemory, type SavedFilter, deleteNamed, rememberExpression, rememberTable, saveNamed } from "../filter/memory";
import { addNode, emptyRoot, fromEquality, hasActive, reId, removeNode, setColumnFilter, toggleOff, withoutNav } from "../filter/tree";
import { treeIssues } from "../filter/validate";
import { toWire, wireKey } from "../filter/wire";
import { FilterMemoryService } from "../persistence/filter-memory.service";
import { SettingsService } from "../persistence/settings.service";
import { WorkloadStore } from "./workload.store";
import { WorkspaceStore, isCancelled } from "./workspace.store";

/** One step of the browsing trail: a table, its filter, sort and page. */
export interface BrowseLocation {
  tableId: string;
  where: GroupNode;
  sort: SortKey[];
  offset: number;
}

export const PAGE_SIZE = 100;
/** Matching rows are counted up to this many. */
export const COUNT_CAP = 100_000;

export type DrawerMode = "rows" | "profile" | "query";

export type CountState =
  | { state: "idle" }
  | { state: "loading" }
  | { state: "done"; count: number; capped: boolean; scan?: ScanNote }
  | { state: "timedOut"; scan?: ScanNote }
  | { state: "error"; message: string };

/**
 * Read-only data browser. Rows are fetched a page at a time; foreign keys (declared, and the
 * ones X-ray found in queries) become links, so you can walk from a row to the row it
 * references and back to the rows that reference it. Each step of the trail has its own filter
 * tree (see `src/app/filter`) and sort.
 */
@Injectable({ providedIn: "root" })
export class BrowserStore {
  private readonly api = inject(TauriApi);
  private readonly workspace = inject(WorkspaceStore);
  private readonly workload = inject(WorkloadStore);
  private readonly settings = inject(SettingsService);
  private readonly memory = inject(FilterMemoryService);
  /** Operations running now (rows, count, profile), so Cancel can stop them. */
  private readonly running = new Set<string>();
  private rowsOp: string | null = null;
  private countOp: string | null = null;

  readonly open = signal(false);
  readonly history = signal<BrowseLocation[]>([]);
  readonly current = computed(() => this.history().at(-1) ?? null);
  readonly result = signal<BrowseResult | null>(null);
  readonly loading = signal(false);
  readonly error = signal<string | null>(null);
  /** Problems of single conditions (from Rust, or found before sending), by node id. */
  readonly issues = signal<FilterIssue[]>([]);
  /** How many rows match the current filter. */
  readonly count = signal<CountState>({ state: "idle" });
  /** What the drawer shows for the current table: its rows, or column statistics. */
  readonly mode = signal<DrawerMode>("rows");
  /** Column profiles fetched this session, by table id. */
  readonly profiles = signal<ReadonlyMap<string, TableProfile>>(new Map());
  readonly profileLoading = signal(false);
  readonly profileError = signal<string | null>(null);
  /** Columns seen per table this session (their kinds resolve relative dates before a load). */
  private readonly tableColumns = signal<ReadonlyMap<string, BrowseColumn[]>>(new Map());
  /** The current table's columns (known after its first load, kept when a later load fails). */
  readonly columns = computed(() => {
    const id = this.current()?.tableId;
    return (id && this.tableColumns().get(id)) || [];
  });
  private readonly counts = new Map<string, CountState>();
  private seq = 0;
  private countSeq = 0;
  private profileSeq = 0;

  /** Declared relationships plus the ones X-ray found in queries. */
  readonly refs = computed<VRef[]>(() => [...this.workspace.view().refs, ...this.workload.discovered()]);
  /** Relationships where the current table is the referencing side. */
  readonly outgoing = computed(() => {
    const id = this.current()?.tableId;
    return id ? this.refs().filter((r) => r.from.table === id) : [];
  });
  /** Relationships where the current table is the referenced side. */
  readonly incoming = computed(() => {
    const id = this.current()?.tableId;
    return id ? this.refs().filter((r) => r.to.table === id) : [];
  });

  readonly engine = computed<Engine | null>(() => {
    const src = this.workspace.source();
    return src?.kind === "db" ? src.engine : null;
  });

  /** Kind of each column of the current table. */
  readonly kinds = computed(() => {
    const engine = this.engine();
    return new Map(this.columns().map((c) => [c.name, kindOf(c, engine)] as const));
  });

  constructor() {
    // Each table has its own facet columns.
    effect(() => {
      const id = this.currentTable();
      untracked(() => {
        this.chosenFacets.set(null);
        void this.loadFacets(id);
      });
    });
    // A different database (or a file) means the trail no longer applies.
    effect(() => {
      this.workspace.source();
      untracked(() => {
        this.close();
        this.profiles.set(new Map());
        this.tableColumns.set(new Map());
        this.counts.clear();
        this.valueCache.clear();
        this.described.clear();
        this.describedColumns.clear();
        this.expressionHistory.set([]);
      });
    });
  }

  canBrowse(): boolean {
    return this.workspace.source()?.kind === "db";
  }

  /**
   * Opens a table, starting a new trail. Without filters, the table's remembered filter and
   * sort (from the last time it was browsed in this database) come back.
   */
  show(tableId: string, filters: BrowseFilter[] = []): void {
    if (!this.canBrowse()) return;
    this.mode.set("rows");
    this.history.set([{ tableId, where: fromEquality(filters, filters.length ? "nav" : undefined), sort: [], offset: 0 }]);
    this.open.set(true);
    if (filters.length) void this.load();
    else void this.restoreThenLoad(tableId);
  }

  /**
   * Opens a table with a given filter, starting a new trail (a result of "Find a value in all
   * tables"). The table's remembered filter is left alone.
   */
  showWhere(tableId: string, where: GroupNode): void {
    if (!this.canBrowse()) return;
    this.mode.set("rows");
    this.history.set([{ tableId, where, sort: [], offset: 0 }]);
    this.open.set(true);
    void this.load();
  }

  private async restoreThenLoad(tableId: string): Promise<void> {
    const key = this.workspace.databaseKey();
    const remembered = key ? await this.memory.table(key, tableId) : null;
    const cur = this.current();
    // Only if nothing changed meanwhile.
    if (remembered && cur?.tableId === tableId && this.history().length === 1 && !cur.where.items.length && !cur.sort.length) {
      this.history.set([{ ...cur, where: remembered.where ?? cur.where, sort: remembered.sort ?? [] }]);
    }
    void this.load();
  }

  /** Expressions used in this database, newest first (the expression box offers them). */
  readonly expressionHistory = signal<string[]>([]);

  async loadExpressionHistory(): Promise<void> {
    const key = this.workspace.databaseKey();
    const history = key ? (await this.memory.get(key)).history : [];
    if (key === this.workspace.databaseKey()) this.expressionHistory.set(history);
  }

  rememberExpression(text: string): void {
    const key = this.workspace.databaseKey();
    if (!key) return;
    void this.memory.update(key, (m) => {
      const next = rememberExpression(m, text);
      if (key === this.workspace.databaseKey()) this.expressionHistory.set(next.history);
      return next;
    });
  }

  /** Values of a column known without a query (cached profile, the page shown), for suggestions. */
  knownValues(column: string): string[] {
    const id = this.current()?.tableId;
    const fromProfile = (id && this.profiles().get(id)?.columns.find((c) => c.name === column)?.top.map((t) => t.value)) || [];
    const r = this.result();
    const ci = r?.columns.findIndex((c) => c.name === column) ?? -1;
    const fromPage = r && ci >= 0 ? r.rows.map((row) => row[ci]).filter((v): v is string => v !== null && v.length <= 80) : [];
    return [...new Set([...fromProfile, ...fromPage])].slice(0, 40);
  }

  private readonly valueCache = new Map<string, Promise<ValuesResult>>();
  /** The running value count per channel (the picker, each facet). */
  private readonly valuesOps = new Map<string, string>();

  /**
   * A column's values with their counts among the rows the current filter matches, leaving out
   * the condition `exclude` (the one being edited, so its own value does not narrow the list).
   * Cached per filter until Reload; a newer request on the same `channel` cancels the running one.
   */
  async valueCounts(column: string, search = "", exclude: string | null = null, channel = "picker", limit = 50): Promise<ValuesResult> {
    const loc = this.current();
    const conn = await this.workspace.currentConnection();
    if (!loc || !conn) throw new Error("Not connected");
    const where = exclude ? removeNode(loc.where, exclude) : loc.where;
    const filter = this.wireOf(where, loc.tableId);
    const key = [loc.tableId, column, search, limit, wireKey(filter)].join("\u0000");
    const cached = this.valueCache.get(key);
    if (cached) return cached;
    const previous = this.valuesOps.get(channel);
    if (previous) void this.api.cancelOp(previous);
    const op = crypto.randomUUID();
    this.valuesOps.set(channel, op);
    this.running.add(op);
    const { schema, table } = splitTableId(loc.tableId);
    // A picker should answer quickly: a few seconds at most, whatever the query time limit.
    const timeoutSecs = Math.min(this.settings.settings().queryTimeoutSecs, 5);
    const result = this.api.valueCounts(conn.input, { schema, table, column, filter, search: search || undefined, limit, timeoutSecs }, op).finally(() => {
      this.running.delete(op);
      if (this.valuesOps.get(channel) === op) this.valuesOps.delete(channel);
    });
    this.valueCache.set(key, result);
    // Failures, cancellations and timeouts are asked again next time.
    result.then(
      (r) => r.timedOut && this.valueCache.delete(key),
      () => this.valueCache.delete(key),
    );
    return result;
  }

  /** The table a column of the current table references (single-column foreign keys). */
  fkTarget(column: string): FkTarget | null {
    const ref = this.outgoing().find((r) => r.from.fields.length === 1 && r.from.fields[0] === column && r.to.fields.length === 1);
    return ref ? { tableId: ref.to.table, key: ref.to.fields[0] } : null;
  }

  private readonly described = new Map<string, Promise<TableInfo>>();
  private fkOp: string | null = null;

  /** Columns and key of a table (once per session). */
  private describe(input: ConnectionInput, tableId: string): Promise<TableInfo> {
    let info = this.described.get(tableId);
    if (!info) {
      const { schema, table } = splitTableId(tableId);
      info = this.api.describeTable(input, schema, table);
      info.catch(() => this.described.delete(tableId));
      this.described.set(tableId, info);
    }
    return info;
  }

  /**
   * Rows of the table `column` references, as key and label (a name-like column, the remembered
   * choice, or `label`), found by key or label; in key order, 50 at most.
   */
  async fkRows(column: string, search = "", label: string | null = null): Promise<FkRows> {
    const target = this.fkTarget(column);
    const conn = await this.workspace.currentConnection();
    if (!target || !conn) throw new Error("Not connected");
    const info = await this.describe(conn.input, target.tableId);
    const dbKey = this.workspace.databaseKey();
    const saved = label ?? (dbKey ? (await this.memory.table(dbKey, target.tableId))?.labelColumn : null);
    const shown = labelColumn(info.columns.map((c) => ({ name: c.name, kind: kindOf(c, this.engine()) })), [target.key], saved);
    const columns = shown ? [target.key, shown] : [target.key];
    const text = search.trim();
    const filter: WireNode | null = text ? { t: "search", id: "fk", text, columns } : null;
    if (this.fkOp) void this.api.cancelOp(this.fkOp);
    const op = crypto.randomUUID();
    this.fkOp = op;
    this.running.add(op);
    const { schema, table } = splitTableId(target.tableId);
    const timeoutSecs = Math.min(this.settings.settings().queryTimeoutSecs, 5);
    const r = await this.api.browseTable(conn.input, { schema, table, filters: [], filter, sort: [], limit: 50, offset: 0, columns, timeoutSecs }, op).finally(() => {
      this.running.delete(op);
      if (this.fkOp === op) this.fkOp = null;
    });
    return {
      label: shown,
      labels: info.columns.filter((c) => c.name !== target.key).map((c) => c.name),
      rows: r.rows.filter((row) => row[0] !== null).map((row) => ({ key: row[0] as string, label: shown ? row[1] : null })),
      more: r.hasMore,
    };
  }

  /** Remembers the column shown for the table `column` references. */
  setFkLabel(column: string, label: string): void {
    const target = this.fkTarget(column);
    const dbKey = this.workspace.databaseKey();
    if (target && dbKey) void this.memory.update(dbKey, (m) => rememberTable(m, target.tableId, { labelColumn: label }));
  }

  /** The rows shown (filter and sort, all pages) as SQL with the values written in. */
  async sqlText(): Promise<string> {
    const loc = this.current();
    const conn = await this.workspace.currentConnection();
    if (!loc || !conn) throw new Error("Not connected");
    const { schema, table } = splitTableId(loc.tableId);
    return this.api.filterSql(conn.input, { schema, table, filters: [], filter: this.wire(loc), sort: loc.sort, limit: PAGE_SIZE, offset: 0 });
  }

  /**
   * Saves the rows the filter matches (all pages, sorted, whole values; the first 50,000) as CSV
   * or JSON, asking where. `null`: cancelled at the save dialog.
   */
  async exportRows(format: "csv" | "json"): Promise<{ rows: number; truncated: boolean } | null> {
    const loc = this.current();
    const conn = await this.workspace.currentConnection();
    if (!loc || !conn) throw new Error("Not connected");
    const { schema, table } = splitTableId(loc.tableId);
    const op = crypto.randomUUID();
    this.running.add(op);
    const request = { schema, table, filters: [], filter: this.wire(loc), sort: loc.sort, limit: PAGE_SIZE, offset: 0, timeoutSecs: this.settings.settings().queryTimeoutSecs };
    const r = await this.api.exportRows(conn.input, { request }, op).finally(() => this.running.delete(op));
    const columns = r.columns.map((c) => c.name);
    const contents = format === "csv" ? toCsv(columns, r.rows) : toJson(columns, r.rows);
    const name = schema && schema !== "public" ? `${schema}.${table}` : table;
    const path = await this.api.saveFile({ defaultName: `${name}.${format}`, filterName: format.toUpperCase(), extensions: [format], contents, base64: false });
    return path ? { rows: r.rows.length, truncated: r.truncated } : null;
  }

  private readonly currentTable = computed(() => this.current()?.tableId ?? null);
  /** The facet panel's columns for the current table, as chosen (null: the defaults). */
  private readonly chosenFacets = signal<string[] | null>(null);
  /** The facet panel's columns: chosen, else enums, booleans and foreign keys (four at most). */
  readonly facets = computed(() => {
    const chosen = this.chosenFacets();
    if (chosen) return chosen.filter((f) => this.columns().some((c) => c.name === f));
    const engine = this.engine();
    const fks = new Set(this.outgoing().filter((r) => r.from.fields.length === 1).map((r) => r.from.fields[0]));
    return this.columns()
      .filter((c) => ["enum", "bool"].includes(kindOf(c, engine)) || fks.has(c.name))
      .slice(0, 4)
      .map((c) => c.name);
  });

  /** Chooses the facet panel's columns (remembered for the table). */
  setFacets(columns: string[]): void {
    const id = this.currentTable();
    this.chosenFacets.set(columns);
    const dbKey = this.workspace.databaseKey();
    if (id && dbKey) void this.memory.update(dbKey, (m) => rememberTable(m, id, { facets: columns }));
  }

  private async loadFacets(tableId: string | null): Promise<void> {
    const dbKey = this.workspace.databaseKey();
    const chosen = tableId && dbKey ? ((await this.memory.table(dbKey, tableId))?.facets ?? null) : null;
    if (this.currentTable() === tableId) this.chosenFacets.set(chosen);
  }

  /** The named filters of the current table. */
  async savedFilters(): Promise<SavedFilter[]> {
    const loc = this.current();
    const dbKey = this.workspace.databaseKey();
    if (!loc || !dbKey) return [];
    return (await this.memory.table(dbKey, loc.tableId))?.saved ?? [];
  }

  /** Saves the current filter and sort under `name` (navigation conditions left out). */
  saveFilter(name: string): Promise<SavedFilter[]> {
    const loc = this.current();
    if (!loc) return Promise.resolve([]);
    return this.changeSaved(loc.tableId, (m) => saveNamed(m, loc.tableId, { name, where: withoutNav(loc.where), sort: loc.sort }));
  }

  deleteSavedFilter(name: string): Promise<SavedFilter[]> {
    const loc = this.current();
    if (!loc) return Promise.resolve([]);
    return this.changeSaved(loc.tableId, (m) => deleteNamed(m, loc.tableId, name));
  }

  private async changeSaved(tableId: string, change: (m: DbMemory) => DbMemory): Promise<SavedFilter[]> {
    const dbKey = this.workspace.databaseKey();
    if (!dbKey) return [];
    let saved: SavedFilter[] = [];
    await this.memory.update(dbKey, (m) => {
      const next = change(m);
      saved = next.tables[tableId]?.saved ?? [];
      return next;
    });
    return saved;
  }

  /** Puts a named filter's conditions and sort in place of the current ones. */
  applySavedFilter(filter: SavedFilter): void {
    this.replace({ where: reId(filter.where), sort: filter.sort.slice(0, LIMITS.sortKeys), offset: 0 });
  }

  /** Keeps the current table's filter and sort for next time (not the FK-navigation conditions). */
  private remember(loc: BrowseLocation): void {
    const key = this.workspace.databaseKey();
    if (!key) return;
    void this.memory.update(key, (m) => rememberTable(m, loc.tableId, { where: withoutNav(loc.where), sort: loc.sort }));
  }

  /** Opens a table's column profile. */
  showProfile(tableId: string): void {
    if (!this.canBrowse()) return;
    if (this.current()?.tableId !== tableId || !this.open()) {
      this.history.set([{ tableId, where: emptyRoot(), sort: [], offset: 0 }]);
      this.result.set(null);
    }
    this.open.set(true);
    this.setMode("profile");
  }

  setMode(mode: DrawerMode): void {
    this.mode.set(mode);
    if (mode === "profile") {
      const id = this.current()?.tableId;
      if (id && !this.profiles().has(id)) void this.loadProfile(id);
    } else if (mode === "rows" && !this.result()) {
      void this.load();
    }
  }

  /** Samples the table and summarises its columns (cached for the session; `force` re-reads). */
  async loadProfile(tableId: string, force = false): Promise<void> {
    if (!force && this.profiles().has(tableId)) return;
    const conn = await this.workspace.currentConnection();
    if (!conn) return;
    const seq = ++this.profileSeq;
    this.profileLoading.set(true);
    this.profileError.set(null);
    try {
      const { schema, table } = splitTableId(tableId);
      const s = this.settings.settings();
      const op = crypto.randomUUID();
      this.running.add(op);
      const profile = await this.api
        .profileTable(conn.input, { schema, table, sampleRows: s.profileSampleRows, timeoutSecs: s.queryTimeoutSecs }, op)
        .finally(() => this.running.delete(op));
      if (seq === this.profileSeq) this.profiles.update((m) => new Map(m).set(tableId, profile));
    } catch (err) {
      if (seq === this.profileSeq) this.profileError.set(isCancelled(err) ? "Cancelled" : errorMessage(err));
    } finally {
      if (seq === this.profileSeq) this.profileLoading.set(false);
    }
  }

  /** Stops whatever the drawer is waiting for (rows, count or a profile). */
  cancel(): void {
    for (const op of this.running) void this.api.cancelOp(op);
  }

  /** Reload button: the current view again. */
  refresh(): void {
    const id = this.current()?.tableId;
    if (this.mode() === "profile" && id) void this.loadProfile(id, true);
    else {
      this.counts.clear();
      this.valueCache.clear();
      this.described.clear();
      void this.load();
    }
  }

  close(): void {
    this.open.set(false);
    this.history.set([]);
    this.result.set(null);
    this.error.set(null);
    this.issues.set([]);
    this.count.set({ state: "idle" });
  }

  back(index: number): void {
    this.history.update((h) => h.slice(0, index + 1));
    void this.load();
    if (this.mode() === "profile") this.setMode("profile");
  }

  private replace(patch: Partial<BrowseLocation>): void {
    const cur = this.current();
    if (!cur) return;
    const next = { ...cur, ...patch };
    this.history.update((h) => [...h.slice(0, -1), next]);
    if (patch.where || patch.sort) this.remember(next);
    void this.load();
  }

  /** Replaces the current filter tree (back to the first page). */
  setWhere(where: GroupNode): void {
    this.replace({ where, offset: 0 });
  }

  /** Adds a condition (cell menu "Filter by"). */
  addCondition(node: FilterNode): void {
    const cur = this.current();
    if (cur) this.setWhere(addNode(cur.where, node));
  }

  /** Sets the sort keys (column header menu). */
  setSort(sort: SortKey[]): void {
    this.replace({ sort: sort.slice(0, LIMITS.sortKeys), offset: 0 });
  }

  /** A column box's text (quick syntax) becomes that column's filter; empty text removes it. */
  setQuick(column: string, text: string): void {
    const cur = this.current();
    if (!cur) return;
    const kind = this.kinds().get(column) ?? "text";
    this.setWhere(setColumnFilter(cur.where, column, parseQuick(text, column, kind)));
  }

  /**
   * Header click: ascending, descending, then off. With `additive` (Shift) the column is added
   * to the sort keys (or cycled within them) instead of replacing them.
   */
  toggleSort(column: string, additive = false): void {
    const sort = this.current()?.sort ?? [];
    const at = sort.findIndex((k) => k.column === column);
    let next: SortKey[];
    if (!additive) {
      const only = sort.length === 1 && at === 0;
      next = !only ? [{ column, desc: false }] : sort[0].desc ? [] : [{ column, desc: true }];
    } else if (at < 0) {
      next = [...sort, { column, desc: false }].slice(0, LIMITS.sortKeys);
    } else if (!sort[at].desc) {
      next = sort.map((k, i) => (i === at ? { ...k, desc: true } : k));
    } else {
      next = sort.filter((_, i) => i !== at);
    }
    this.replace({ sort: next, offset: 0 });
  }

  page(delta: number): void {
    const cur = this.current();
    if (!cur) return;
    this.replace({ offset: Math.max(0, cur.offset + delta * PAGE_SIZE) });
  }

  /** From a referencing row to the row it references. */
  followOutgoing(ref: VRef, row: Record<string, string | null>): void {
    const values = ref.from.fields.map((f) => row[f] ?? null);
    if (values.some((v) => v === null)) return this.workspace.flash("This row's key is NULL: it references nothing");
    this.navigate(ref.to.table, ref.to.fields.map((column, i) => ({ column, value: values[i] })));
  }

  /** From a referenced row to the rows that reference it. */
  followIncoming(ref: VRef, row: Record<string, string | null>): void {
    const values = ref.to.fields.map((f) => row[f] ?? null);
    if (values.some((v) => v === null)) return this.workspace.flash("This row's key is NULL");
    this.navigate(ref.from.table, ref.from.fields.map((column, i) => ({ column, value: values[i] })));
  }

  /** Opens rows of a table, appended to the current trail so Back returns to where you were. */
  push(tableId: string, filters: BrowseFilter[]): void {
    if (!this.canBrowse()) return;
    this.mode.set("rows");
    this.open.set(true);
    this.navigate(tableId, filters);
  }

  private navigate(tableId: string, filters: BrowseFilter[]): void {
    this.history.update((h) => [...h, { tableId, where: fromEquality(filters, "nav"), sort: [], offset: 0 }]);
    void this.load();
  }

  /**
   * A new step of the trail with the rows of a related table that relate to all the rows shown,
   * not one: the memberships of these users, the organizations of these projects.
   */
  followAll(option: RelOption): void {
    const cur = this.current();
    if (!cur) return;
    const node = relatedTo(cur.tableId, option, cur.where, this.refs());
    this.history.update((h) => [...h, { tableId: option.tableId, where: { t: "group", id: newId(), op: "and", items: [node] }, sort: [], offset: 0 }]);
    void this.load();
  }

  /** The kind of a column of a table, from the latest result (or description) seen for that table. */
  private kindIn(tableId: string, column: string): ColKind | null {
    const col = (this.tableColumns().get(tableId) ?? this.describedColumns.get(tableId))?.find((c) => c.name === column);
    return col ? kindOf(col, this.engine()) : null;
  }

  /** The current filter as Rust takes it. */
  wire(loc: BrowseLocation | null = this.current()): WireNode | null {
    return loc ? this.wireOf(loc.where, loc.tableId) : null;
  }

  /**
   * A tree of `tableId` as Rust takes it. Before a table's first load its kinds are unknown:
   * periods resolve as timestamps, which Rust also accepts for date columns (at midnight).
   */
  private wireOf(where: GroupNode, tableId: string): WireNode | null {
    return toWire(where, new Date(), (c) => this.kindIn(tableId, c) ?? "timestamp", (t) => (c) => this.kindIn(t, c) ?? "timestamp");
  }

  /** Relationships of the current table (its "+ Related" conditions). */
  readonly relOptions = computed(() => {
    const id = this.current()?.tableId;
    return id ? relOptions(id, this.refs()) : [];
  });

  /** What `has …` / `no …` / `count(…)` name in the text box (any table's relationships). */
  readonly relContext = computed<RelContext | null>(() => {
    const id = this.current()?.tableId;
    const refs = this.refs();
    return id ? { table: id, options: (t: string) => relOptions(t, refs) } : null;
  });

  private readonly describedColumns = new Map<string, BrowseColumn[]>();

  /** A related table's columns: from a load this session, else described (once). */
  async relColumns(tableId: string): Promise<BrowseColumn[]> {
    const known = this.tableColumns().get(tableId) ?? this.describedColumns.get(tableId);
    if (known) return known;
    const conn = await this.workspace.currentConnection();
    if (!conn) throw new Error("Not connected");
    const columns = (await this.describe(conn.input, tableId)).columns;
    this.describedColumns.set(tableId, columns);
    return columns;
  }

  async load(): Promise<void> {
    const loc = this.current();
    if (!loc) return;
    const conn = await this.workspace.currentConnection();
    if (!conn) return;
    const seq = ++this.seq;
    const local = treeIssues(loc.where, (c) => this.kindIn(loc.tableId, c));
    this.issues.set(local);
    if (local.length) {
      // Nothing is sent: the chips say what to fix.
      this.error.set(local.length === 1 ? local[0].message : `${local[0].message} (and ${local.length - 1} more)`);
      this.loading.set(false);
      return;
    }
    // A newer load replaces the running one.
    if (this.rowsOp) void this.api.cancelOp(this.rowsOp);
    this.loading.set(true);
    this.error.set(null);
    const filter = this.wire(loc);
    const { schema, table } = splitTableId(loc.tableId);
    const request = { schema, table, filters: [], filter, sort: loc.sort, limit: PAGE_SIZE, offset: loc.offset, timeoutSecs: this.settings.settings().queryTimeoutSecs };
    try {
      const op = crypto.randomUUID();
      this.rowsOp = op;
      this.running.add(op);
      const result = await this.api.browseTable(conn.input, request, op).finally(() => {
        this.running.delete(op);
        if (this.rowsOp === op) this.rowsOp = null;
      });
      if (seq !== this.seq) return;
      this.tableColumns.update((m) => new Map(m).set(loc.tableId, result.columns));
      this.result.set(result);
      void this.loadCount(loc, filter, result);
    } catch (err) {
      if (seq === this.seq) {
        const issues = filterIssues(err);
        // Columns that are gone (a remembered filter, a changed schema): their conditions are
        // switched off, kept in the bar, and the rows load without them.
        const gone = issues.filter((i) => i.message.startsWith("Unknown column"));
        if (gone.length && gone.length === issues.length) {
          this.workspace.flash(`${gone.length === 1 ? "A filtered column is" : "Filtered columns are"} no longer in the table: switched off`);
          let where = loc.where;
          for (const i of gone) where = toggleOff(where, i.node);
          this.replace({ where });
          return;
        }
        this.result.set(null);
        this.issues.set(issues);
        this.error.set(isCancelled(err) ? "Cancelled" : errorMessage(err));
        this.count.set({ state: "idle" });
      }
    } finally {
      if (seq === this.seq) this.loading.set(false);
    }
  }

  /** Counts the matching rows after the page arrived (cached per table and filter). */
  private async loadCount(loc: BrowseLocation, filter: WireNode | null, page: BrowseResult): Promise<void> {
    const seq = ++this.countSeq;
    if (this.countOp) void this.api.cancelOp(this.countOp);
    if (!filter || !hasActive(loc.where)) {
      this.count.set({ state: "idle" });
      return;
    }
    // The first page already holds all of them.
    if (loc.offset === 0 && !page.hasMore) {
      this.count.set({ state: "done", count: page.rows.length, capped: false });
      return;
    }
    const key = `${loc.tableId}|${wireKey(filter)}`;
    const cached = this.counts.get(key);
    if (cached) {
      this.count.set(cached);
      return;
    }
    const conn = await this.workspace.currentConnection();
    if (!conn || seq !== this.countSeq) return;
    this.count.set({ state: "loading" });
    const { schema, table } = splitTableId(loc.tableId);
    const op = crypto.randomUUID();
    this.countOp = op;
    this.running.add(op);
    try {
      const r = await this.api.countRows(conn.input, { request: { schema, table, filters: [], filter, limit: 1, offset: 0, timeoutSecs: this.settings.settings().queryTimeoutSecs }, cap: COUNT_CAP }, op);
      if (seq !== this.countSeq) return;
      const scan = r.scan ? { scan: r.scan } : {};
      const state: CountState = r.timedOut ? { state: "timedOut", ...scan } : { state: "done", count: r.count, capped: r.capped, ...scan };
      if (!r.timedOut) this.counts.set(key, state);
      this.count.set(state);
    } catch (err) {
      if (seq === this.countSeq) this.count.set(isCancelled(err) ? { state: "idle" } : { state: "error", message: errorMessage(err) });
    } finally {
      this.running.delete(op);
      if (this.countOp === op) this.countOp = null;
    }
  }
}
