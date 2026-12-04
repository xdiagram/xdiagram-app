import { ChangeDetectionStrategy, Component, computed, inject, signal } from "@angular/core";

import { type CodeUsage, KIND_LABEL, VIA_LABEL, groupByFile, unreferencedColumns } from "../code/code-index";
import { TauriApi, errorMessage } from "../core/tauri-api.service";
import { ProfilesService } from "../persistence/profiles.service";
import { CodeStore } from "../state/code.store";
import { WorkloadStore } from "../state/workload.store";
import { FlowsViewComponent } from "./flows-view.component";
import { WorkspaceStore } from "../state/workspace.store";

/** At most this many usages of one file are listed (the rest are counted). */
const PER_FILE = 25;

/** Side-panel tab: the code of the linked folder that uses the tables, by table and file. */
@Component({
  selector: "app-code-panel",
  changeDetection: ChangeDetectionStrategy.OnPush,
  imports: [FlowsViewComponent],
  template: `
    <div class="head">
      <span class="title">Code</span>
      @if (code.folder()) {
        <span class="seg" role="tablist" aria-label="Code view">
          <button type="button" role="tab" [attr.aria-selected]="view() === 'tables'" [class.on]="view() === 'tables'" (click)="view.set('tables')">Tables</button>
          <button type="button" role="tab" [attr.aria-selected]="view() === 'flows'" [class.on]="view() === 'flows'" (click)="view.set('flows')"
            title="Action flows saved in docs/flows/">Flows</button>
        </span>
        <span class="folder" [title]="code.folder()">{{ folderName() }}</span>
        <button type="button" class="link" (click)="code.reindex()" [disabled]="code.status() === 'indexing'" title="Read the folder again">Reindex</button>
      }
    </div>

    @if (!code.profile()) {
      <p class="empty">Open a saved database connection to see which code uses its tables.</p>
    } @else if (!code.folder()) {
      <div class="empty">
        <p>Link the folder with this database's code (a local clone of the repository) to see which files read and write each table and column.</p>
        <p class="muted">The folder is only read, on this computer. TypeScript, Python, C#, Java, Kotlin, PHP and Elixir are understood: SQL in strings and .sql files, and Prisma, TypeORM, Django, SQLAlchemy, EF Core, JPA, Doctrine and Ecto models.</p>
        <button type="button" class="primary" (click)="link()">Link a code folder…</button>
      </div>
    } @else if (view() === "flows") {
      <app-flows-view />
    } @else if (code.status() === "indexing" && !code.index()) {
      <p class="empty">Reading the code…</p>
    } @else if (code.status() === "error") {
      <div class="empty">
        <p class="err">{{ code.error() }}</p>
        <button type="button" (click)="link()">Choose the folder again…</button>
      </div>
    } @else if (code.index(); as index) {
      <div class="bar">
        <span class="summary">
          {{ index.filesScanned }} files · {{ usedTables() }} of {{ store.view().tables.length }} tables used
          @if (index.truncated) {
            <span class="warn" title="Only the first 50 000 source files are read">(partly read)</span>
          }
        </span>
        <label class="toggle" title="Also show a short or common table name found alone in a string">
          <input type="checkbox" [checked]="code.showWeak()" (change)="code.showWeak.set($any($event.target).checked)" /> Weak
        </label>
      </div>

      @if (focusTable(); as t) {
        <div class="table-head">
          <button type="button" class="back" (click)="code.focus.set(null)" title="All tables">‹</button>
          <span class="t-name">{{ t.label }}</span>
          <select [value]="column()" (change)="column.set($any($event.target).value)" aria-label="Column">
            <option value="">All columns</option>
            @for (f of t.fields; track f.name) {
              <option [value]="f.name">{{ f.name }}</option>
            }
          </select>
        </div>
        <div class="list">
          @for (g of files(); track g.file) {
            <div class="file">
              <button type="button" class="f-name" (click)="code.open(g.usages[0])" [title]="'Open ' + g.file">
                <span class="path">{{ g.file }}</span>
                @for (k of g.kinds; track k) {
                  <span class="chip" [class]="k">{{ kindLabel[k] }}</span>
                }
              </button>
              @for (u of g.usages.slice(0, perFile); track $index) {
                <button type="button" class="use" (click)="code.open(u)" [title]="useTitle(u)">
                  <span class="ln">{{ u.line }}</span>
                  @if (u.column) {
                    <span class="col">{{ u.column }}</span>
                  }
                  <code>{{ u.snippet }}</code>
                </button>
              }
              @if (g.usages.length > perFile) {
                <span class="more">… {{ g.usages.length - perFile }} more in this file</span>
              }
            </div>
          } @empty {
            <p class="empty">{{ column() ? "No code names " + column() + "." : "No code uses this table." }}</p>
          }
          @if (unused().length) {
            <div class="unused" [title]="'Not named by any code, model or query found. Code that builds names at run time or selects * is not seen.'">
              <span class="u-label">Not named in code:</span> {{ unused().join(", ") }}
            </div>
          }
        </div>
      } @else {
        @if (idleUnused().length) {
          <div class="idle" title="X-ray saw no reads or writes since the statistics were reset, and no code in the folder names them">
            <span class="u-label">Idle and not in code:</span>
            @for (t of idleUnused(); track t.id; let last = $last) {
              <button type="button" class="inline" (click)="code.focus.set(t.id)">{{ t.label }}</button>{{ last ? "" : ", " }}
            }
          </div>
        }
        <input class="search" type="search" placeholder="Filter tables" [value]="query()" (input)="query.set($any($event.target).value)" aria-label="Filter tables" />
        <div class="list">
          @for (row of tableRows(); track row.id) {
            <button type="button" class="t-row" (click)="code.focus.set(row.id)" [class.none]="!row.files">
              <span class="t-name">{{ row.label }}</span>
              @if (row.files) {
                <span class="counts">
                  @if (row.writes) {
                    <span class="chip write" [title]="row.writes + ' files write it'">{{ row.writes }} w</span>
                  }
                  @if (row.reads) {
                    <span class="chip read" [title]="row.reads + ' files read it'">{{ row.reads }} r</span>
                  }
                  <span class="n" [title]="row.files + ' files name it'">{{ row.files }}</span>
                </span>
              } @else {
                <span class="counts muted">not in code</span>
              }
            </button>
          }
        </div>
      }
    }
  `,
  styles: `
    :host { display: flex; flex-direction: column; min-height: 0; background: var(--panel); }
    .head { display: flex; align-items: center; gap: 8px; height: 32px; padding: 0 12px; border-bottom: 1px solid var(--border); font-size: 12px; flex: none; }
    .seg { display: inline-flex; border: 1px solid var(--border); border-radius: 5px; overflow: hidden; flex: none; }
    .seg button { border: 0; background: none; padding: 1px 7px; font: inherit; font-size: 11px; color: var(--text-muted); cursor: pointer; }
    .seg button.on { background: var(--accent-soft, var(--hover)); color: var(--text); font-weight: 600; }
    .title { font-weight: 600; letter-spacing: 0.04em; color: var(--text-muted); }
    .folder { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-muted); }
    .link { border: 0; background: none; color: var(--accent); cursor: pointer; font: inherit; font-size: 12px; font-weight: 600; padding: 0; margin-left: auto; }
    .link:disabled { opacity: 0.5; cursor: default; }
    .bar { display: flex; align-items: center; justify-content: space-between; gap: 8px; padding: 8px 12px; font-size: 12px;
      color: var(--text-muted); border-bottom: 1px solid var(--border); flex: none; }
    .warn { color: #d97706; }
    .toggle { display: flex; align-items: center; gap: 4px; cursor: pointer; }
    .empty { padding: 14px 12px; font-size: 12.5px; color: var(--text-muted); line-height: 1.5; }
    .empty p { margin: 0 0 10px; }
    .muted { color: var(--text-muted); font-size: 11.5px; }
    .err { color: #dc2626; }
    .search { margin: 8px 12px; padding: 5px 8px; border: 1px solid var(--border); border-radius: 6px; background: var(--bg); color: var(--text); font: inherit; font-size: 12px; flex: none; }
    .list { overflow: auto; min-height: 0; flex: 1; padding-bottom: 12px; }
    .t-row { display: flex; align-items: center; gap: 8px; width: 100%; padding: 5px 12px; border: 0; background: none; color: var(--text);
      font: inherit; font-size: 12.5px; text-align: left; cursor: pointer; }
    .t-row:hover, .use:hover, .f-name:hover { background: var(--hover); }
    .t-row.none .t-name { color: var(--text-muted); }
    .t-name { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 600; }
    .counts { display: flex; gap: 4px; align-items: center; font-size: 11px; }
    .n { font-variant-numeric: tabular-nums; color: var(--text-muted); min-width: 18px; text-align: right; }
    .chip { font-size: 10px; font-weight: 700; padding: 0 5px; border-radius: 8px; line-height: 16px; background: var(--hover); color: var(--text-muted); white-space: nowrap; }
    .chip.write { background: rgba(220, 38, 38, 0.14); color: #dc2626; }
    .chip.read { background: rgba(37, 99, 235, 0.14); color: #2563eb; }
    .chip.model { background: rgba(124, 58, 237, 0.14); color: #7c3aed; }
    .table-head { display: flex; align-items: center; gap: 6px; padding: 8px 12px; border-bottom: 1px solid var(--border); flex: none; font-size: 12.5px; }
    .table-head select { max-width: 120px; font-size: 11.5px; background: var(--bg); color: var(--text); border: 1px solid var(--border); border-radius: 5px; }
    .back { border: 0; background: none; color: var(--accent); font-size: 16px; cursor: pointer; padding: 0 4px 0 0; line-height: 1; }
    .file { padding: 4px 0 6px; border-bottom: 1px solid var(--border); }
    .f-name { display: flex; flex-wrap: wrap; align-items: center; gap: 4px; width: 100%; padding: 4px 12px; border: 0; background: none; color: var(--text);
      font: inherit; font-size: 12px; text-align: left; cursor: pointer; }
    .path { font-weight: 600; word-break: break-all; margin-right: 4px; }
    .use { display: flex; align-items: baseline; gap: 6px; width: 100%; padding: 2px 12px 2px 18px; border: 0; background: none; color: var(--text);
      font: inherit; font-size: 11.5px; text-align: left; cursor: pointer; }
    .ln { color: var(--text-muted); font-variant-numeric: tabular-nums; min-width: 28px; text-align: right; font-family: var(--mono, monospace); }
    .col { color: var(--accent); font-weight: 600; white-space: nowrap; }
    code { font-family: var(--mono, monospace); font-size: 11px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; min-width: 0; color: var(--text-muted); }
    .more { display: block; padding: 2px 12px 2px 52px; font-size: 11px; color: var(--text-muted); }
    .idle { padding: 8px 12px 0; font-size: 11.5px; color: #b45309; line-height: 1.5; flex: none; }
    .inline { border: 0; background: none; padding: 0; color: inherit; font: inherit; text-decoration: underline; cursor: pointer; }
    .unused { padding: 10px 12px; font-size: 11.5px; color: var(--text-muted); line-height: 1.5; }
    .u-label { font-weight: 600; }
    .primary { background: var(--accent); color: #fff; border: 0; border-radius: 6px; padding: 6px 12px; cursor: pointer; font: inherit; font-size: 12.5px; }
  `,
})
export class CodePanelComponent {
  protected readonly code = inject(CodeStore);
  protected readonly store = inject(WorkspaceStore);
  private readonly profiles = inject(ProfilesService);
  private readonly workload = inject(WorkloadStore);
  private readonly api = inject(TauriApi);

  protected readonly view = this.code.view;
  protected readonly kindLabel = KIND_LABEL;
  protected readonly perFile = PER_FILE;
  protected readonly query = signal("");
  protected readonly column = signal("");

  protected readonly folderName = computed(() => this.code.folder().split(/[\\/]/).filter(Boolean).pop() ?? this.code.folder());
  protected readonly usedTables = computed(() => this.store.view().tables.filter((t) => this.code.byTable().has(t.id)).length);

  protected readonly focusTable = computed(() => {
    const id = this.code.focus();
    return id ? (this.store.view().tables.find((t) => t.id === id) ?? null) : null;
  });

  protected readonly files = computed(() => {
    const t = this.focusTable();
    if (!t) return [];
    const col = this.column();
    const list = this.code.byTable().get(t.id) ?? [];
    return groupByFile(col ? list.filter((u) => u.column === col) : list);
  });

  protected readonly unused = computed(() => {
    const t = this.focusTable();
    if (!t || this.column()) return [];
    const list = this.code.byTable().get(t.id) ?? [];
    return list.length ? unreferencedColumns(t.fields.map((f) => f.name), list) : [];
  });

  /** X-ray saw no reads or writes, and no code names them: the likeliest to be unused. */
  protected readonly idleUnused = computed(() => {
    const used = this.code.byTable();
    const labels = new Map(this.store.view().tables.map((t) => [t.id, t.label]));
    return this.workload
      .idleTables()
      .map((t) => `${t.schema}.${t.table}`)
      .filter((id) => labels.has(id) && !used.has(id))
      .map((id) => ({ id, label: labels.get(id)! }));
  });

  protected readonly tableRows = computed(() => {
    const q = this.query().trim().toLowerCase();
    const sums = this.code.summaries();
    return this.store
      .view()
      .tables.filter((t) => !q || t.label.toLowerCase().includes(q))
      .map((t) => {
        const s = sums.get(t.id);
        return { id: t.id, label: t.label, files: s?.files ?? 0, reads: s?.reads ?? 0, writes: s?.writes ?? 0 };
      })
      .sort((a, b) => b.writes + b.reads - (a.writes + a.reads) || b.files - a.files || a.label.localeCompare(b.label));
  });

  protected useTitle(u: CodeUsage): string {
    return `${u.file}:${u.line} — ${KIND_LABEL[u.kind]} (${VIA_LABEL[u.via]}, ${u.confidence} confidence). Click to open.`;
  }

  /** Chooses the folder and saves it in the connection. */
  protected async link(): Promise<void> {
    const profile = this.code.profile();
    if (!profile) return;
    try {
      const path = await this.api.pickCodeFolder();
      if (!path) return;
      await this.profiles.upsert({ ...profile, codePath: path });
      if (path === profile.codePath) void this.code.reindex();
    } catch (err) {
      this.store.flash(errorMessage(err));
    }
  }
}
