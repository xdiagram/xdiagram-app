import { Injectable, computed, effect, inject, signal, untracked } from "@angular/core";

import { type CodeIndex, type CodeUsage, type Flow, type TableCodeSummary, byTable, summarize, visible } from "../code/code-index";
import { TauriApi, errorMessage } from "../core/tauri-api.service";
import { ProfilesService } from "../persistence/profiles.service";
import { SettingsService } from "../persistence/settings.service";
import { WorkspaceStore } from "./workspace.store";

export type CodeStatus = "off" | "indexing" | "ready" | "error";

/**
 * The code folder linked to the open database: indexed when the database is opened or refreshed
 * (and when the folder changes), in Rust, off the main thread; unchanged files come from a cache.
 */
@Injectable({ providedIn: "root" })
export class CodeStore {
  private readonly store = inject(WorkspaceStore);
  private readonly profiles = inject(ProfilesService);
  private readonly settings = inject(SettingsService);
  private readonly api = inject(TauriApi);

  readonly index = signal<CodeIndex | null>(null);
  readonly status = signal<CodeStatus>("off");
  readonly error = signal<string | null>(null);
  /** Show low-confidence usages (a short or common table name in a string). */
  readonly showWeak = signal(false);
  /** The table the Code panel shows. */
  readonly focus = signal<string | null>(null);
  /** What the Code panel shows: usages by table, or the action flows. */
  readonly view = signal<"tables" | "flows">("tables");
  /** Bumped to bring the Code panel into view. */
  readonly revealRequests = signal(0);
  /** The flow the large viewer shows, over the app. */
  readonly flowViewer = signal<Flow | null>(null);

  /** The saved profile of the open database tab, if it is one. */
  readonly profile = computed(() => {
    const src = this.store.source();
    return src?.kind === "db" ? (this.profiles.profiles().find((p) => p.id === src.profileId) ?? null) : null;
  });
  readonly folder = computed(() => this.profile()?.codePath ?? "");

  readonly usages = computed(() => visible(this.index()?.usages ?? [], this.showWeak()));
  readonly byTable = computed(() => byTable(this.usages()));
  readonly summaries = computed(() => {
    const out = new Map<string, TableCodeSummary>();
    for (const [id, list] of this.byTable()) out.set(id, summarize(list));
    return out;
  });

  private op: string | null = null;

  constructor() {
    // Index when a database is opened or refreshed (its baseline changes), or its folder changes.
    effect(() => {
      const key = this.store.databaseKey();
      const folder = this.folder();
      this.store.baseline();
      untracked(() => {
        if (!key || !folder) {
          this.cancel();
          this.index.set(null);
          this.status.set("off");
          this.error.set(null);
          return;
        }
        void this.reindex();
      });
    });
    // A flow belongs to its database and folder: the viewer closes with them.
    effect(() => {
      this.profile()?.id;
      this.folder();
      untracked(() => this.flowViewer.set(null));
    });
  }

  /** Reads the folder again (unchanged files come from the cache). */
  async reindex(): Promise<void> {
    const profile = this.profile();
    if (!profile?.codePath) return;
    this.cancel();
    const op = crypto.randomUUID();
    this.op = op;
    this.status.set("indexing");
    this.error.set(null);
    const tables = this.store.view().tables.map((t) => ({ schema: t.schema, name: t.name, columns: t.fields.map((f) => f.name) }));
    try {
      const index = await this.api.indexCode(profile.id, tables, op);
      if (this.op !== op) return;
      this.index.set(index);
      this.status.set("ready");
    } catch (err) {
      if (this.op !== op) return;
      const message = errorMessage(err);
      if (message === "Cancelled") return;
      this.index.set(null);
      this.error.set(message);
      this.status.set("error");
    } finally {
      if (this.op === op) this.op = null;
    }
  }

  private cancel(): void {
    if (this.op) void this.api.cancelOp(this.op);
    this.op = null;
  }

  /** Shows a table's usages in the Code panel. */
  reveal(tableId: string): void {
    this.focus.set(tableId);
    this.view.set("tables");
    this.revealRequests.update((n) => n + 1);
  }

  /** Shows the action flows in the Code panel. */
  showFlows(): void {
    this.view.set("flows");
    this.revealRequests.update((n) => n + 1);
  }

  /** Opens a usage's file at its line, in the editor chosen in Settings. */
  open(u: CodeUsage): Promise<void> {
    return this.openFile(u.file, u.line, u.col);
  }

  /** Opens a file of the linked folder (a path relative to it). */
  async openFile(file: string, line = 1, col = 1): Promise<void> {
    const profile = this.profile();
    if (!profile) return;
    try {
      await this.api.openCode(profile.id, file, line, col, this.settings.settings().openCodeIn);
    } catch (err) {
      this.store.flash(errorMessage(err));
    }
  }
}
