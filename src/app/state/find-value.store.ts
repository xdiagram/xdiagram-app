import { Injectable, effect, inject, signal, untracked } from "@angular/core";

import { type FindTable, TauriApi, errorMessage } from "../core/tauri-api.service";
import { addHit, type FindQuery, type FindResults, findTables, NO_RESULTS } from "../find/find-value";
import { SettingsService } from "../persistence/settings.service";
import { WorkspaceStore, isCancelled } from "./workspace.store";

/** A retry gives the tables that ran out of time this many times the query time limit. */
const RETRY_FACTOR = 4;

/**
 * "Find a value in all tables": the search form, the running search and its results. The results
 * stay until the next search (or another database), so the dialog can be closed and opened again.
 */
@Injectable({ providedIn: "root" })
export class FindValueStore {
  private readonly api = inject(TauriApi);
  private readonly workspace = inject(WorkspaceStore);
  private readonly settings = inject(SettingsService);

  /** The dialog is shown. */
  readonly open = signal(false);
  readonly text = signal("");
  readonly exact = signal(false);
  readonly cs = signal(false);
  readonly views = signal(false);
  readonly visibleOnly = signal(false);

  readonly running = signal(false);
  /** What the results are for (the form may have changed since). */
  readonly searched = signal<FindQuery | null>(null);
  readonly total = signal(0);
  readonly results = signal<FindResults>(NO_RESULTS);
  readonly error = signal<string | null>(null);
  /** The run was cancelled: the results are partial. */
  readonly cancelled = signal(false);

  /** The run whose events are taken (they may still arrive just after the command returns). */
  private op: string | null = null;

  constructor() {
    void this.api.onFindValue(({ opId, hit }) => {
      if (opId === this.op) this.results.update((r) => addHit(r, hit));
    });
    // Another database (or a file): the results no longer apply.
    effect(() => {
      this.workspace.source();
      untracked(() => {
        this.cancel();
        this.op = null;
        this.open.set(false);
        this.searched.set(null);
        this.results.set(NO_RESULTS);
        this.total.set(0);
        this.error.set(null);
        this.cancelled.set(false);
      });
    });
  }

  canFind(): boolean {
    return this.workspace.source()?.kind === "db";
  }

  /** Opens the dialog; with a text, searches for it right away. */
  show(text?: string, cs?: boolean): void {
    if (!this.canFind()) return;
    this.open.set(true);
    if (text?.trim()) {
      this.text.set(text.trim());
      if (cs !== undefined) this.cs.set(cs);
      void this.run();
    }
  }

  /** Searches the tables of the diagram for the form's text. */
  async run(): Promise<void> {
    const text = this.text().trim();
    if (!text) return;
    const view = this.workspace.view();
    const tables = findTables(view.tables, this.workspace.hidden(), { views: this.views(), visibleOnly: this.visibleOnly() });
    this.searched.set({ text, exact: this.exact(), cs: this.cs() && !this.exact() });
    this.results.set(NO_RESULTS);
    this.total.set(tables.length);
    await this.search(tables, this.settings.settings().queryTimeoutSecs);
  }

  /** Searches again the tables that timed out or failed, with a longer time limit. */
  async retry(): Promise<void> {
    const tables = this.results().unsearched.map((h) => ({ schema: h.schema, table: h.table }));
    if (!tables.length || !this.searched()) return;
    await this.search(tables, Math.min(this.settings.settings().queryTimeoutSecs * RETRY_FACTOR, 600));
  }

  cancel(): void {
    if (this.running() && this.op) void this.api.cancelOp(this.op);
  }

  private async search(tables: FindTable[], timeoutSecs: number): Promise<void> {
    const query = this.searched();
    if (!query) return;
    this.cancel();
    const op = crypto.randomUUID();
    this.op = op;
    this.error.set(null);
    this.cancelled.set(false);
    if (!tables.length) return;
    this.running.set(true);
    try {
      const conn = await this.workspace.currentConnection();
      if (!conn) throw new Error("Connect to a database first");
      await this.api.findValue(conn.input, { ...query, tables, timeoutSecs }, op);
    } catch (err) {
      if (this.op !== op) return;
      if (isCancelled(err)) this.cancelled.set(true);
      else this.error.set(errorMessage(err));
    } finally {
      if (this.op === op) this.running.set(false);
    }
  }
}
