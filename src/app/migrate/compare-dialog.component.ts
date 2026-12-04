import { Component, computed, effect, inject, output, signal } from "@angular/core";

import { DraggableDialogDirective } from "../core/draggable-dialog.directive";
import { TauriApi } from "../core/tauri-api.service";
import { DdlService } from "../export/ddl.service";
import { DraftService } from "../persistence/draft.service";
import { databaseKeyOf, ProfilesService } from "../persistence/profiles.service";
import { CodeStore } from "../state/code.store";
import { TabsStore } from "../state/tabs.store";
import { WorkspaceStore } from "../state/workspace.store";
import { MIGRATION_DIALECTS, type Migration, type MigrationDialect } from "./alter-sql";
import { describeOp, type Op } from "./diff";
import { type CodeImpact, impactLines, impactOf } from "./impact";
import { compareDbml, migrationSql } from "./migration";

/** A schema the dialog can compare: its DBML is read when it is picked. */
interface SchemaSource {
  id: string;
  label: string;
  group: string;
  load: () => Promise<string | null>;
}

const DESTRUCTIVE = new Set<Op["kind"]>(["dropTable", "dropColumn", "removeEnumValue"]);

/**
 * Compare two schemas (this tab's DBML, the database as last read, another tab, a saved
 * connection, a .dbml file) and get the migration script from one to the other.
 */
@Component({
  selector: "app-compare-dialog",
  imports: [DraggableDialogDirective],
  host: { "(document:keydown.escape)": "closed.emit()" },
  template: `
    <div class="backdrop" (click)="closed.emit()"></div>
    <section class="dialog" appDraggableDialog role="dialog" aria-modal="true" aria-labelledby="compare-title">
      <header data-drag-handle>
        <h2 id="compare-title">Compare schemas</h2>
        <p class="note">The script takes “From” to “To”. It is shown, copied or saved; xdiagram never runs it.</p>
      </header>

      <div class="pick">
        <label>
          <span>From</span>
          <select [value]="fromId()" (change)="fromId.set($any($event.target).value)">
            @for (g of groups(); track g.name) {
              <optgroup [label]="g.name">
                @for (s of g.sources; track s.id) {
                  <option [value]="s.id" [selected]="s.id === fromId()">{{ s.label }}</option>
                }
              </optgroup>
            }
          </select>
        </label>
        <button type="button" class="small swap" title="Swap From and To" aria-label="Swap From and To" (click)="swap()">⇄</button>
        <label>
          <span>To</span>
          <select [value]="toId()" (change)="toId.set($any($event.target).value)">
            @for (g of groups(); track g.name) {
              <optgroup [label]="g.name">
                @for (s of g.sources; track s.id) {
                  <option [value]="s.id" [selected]="s.id === toId()">{{ s.label }}</option>
                }
              </optgroup>
            }
          </select>
        </label>
      </div>
      <div class="row">
        <button type="button" class="small" (click)="openFile()">Open a .dbml file…</button>
        <label class="inline">
          Script for
          <select [value]="target()" (change)="target.set($any($event.target).value)">
            @for (d of dialects; track d.value) {
              <option [value]="d.value" [selected]="d.value === target()">{{ d.label }}</option>
            }
          </select>
        </label>
      </div>

      @if (error()) {
        <p class="error">{{ error() }}</p>
      } @else if (busy()) {
        <p class="note">Comparing…</p>
      } @else if (ops(); as list) {
        <p>{{ list.length ? list.length + (list.length === 1 ? " change" : " changes") : "No differences." }}</p>
        @if (list.length) {
          <ul class="ops">
            @for (o of list; track $index) {
              <li [class.danger]="o.danger">{{ o.text }}</li>
            }
          </ul>
        }
        @if (migration(); as m) {
          @if (m.warnings.length) {
            <h3>Check before running</h3>
            <ul class="warnings">
              @for (w of m.warnings; track w) {
                <li>{{ w }}</li>
              }
            </ul>
          }
          @if (impact().length) {
            <h3>Still used in code</h3>
            <ul class="impact">
              @for (i of impact(); track i.what + i.change) {
                <li>
                  <button type="button" class="what" (click)="impactOpen.set(impactOpen() === i.what ? null : i.what)" [attr.aria-expanded]="impactOpen() === i.what">
                    <strong>{{ i.what }}</strong> {{ i.change }}: used in {{ i.files }} {{ i.files === 1 ? "file" : "files" }}{{ i.writes ? ", written in " + i.writes : "" }}
                  </button>
                  @if (impactOpen() === i.what) {
                    @for (u of i.usages.slice(0, 30); track $index) {
                      <button type="button" class="use" (click)="code.open(u)" [title]="'Open ' + u.file + ':' + u.line">
                        <span class="loc">{{ u.file }}:{{ u.line }}</span> <code>{{ u.snippet }}</code>
                      </button>
                    }
                  }
                </li>
              }
            </ul>
          } @else if (code.index() && list.length) {
            <p class="note">No code in {{ code.folder() }} uses what this script drops or retypes.</p>
          }
          @if (list.length) {
            <pre class="sql">{{ m.sql }}</pre>
          }
        }
      }

      <div class="actions">
        <button type="button" class="small" [disabled]="!ops()?.length" (click)="copy()">Copy SQL</button>
        <button type="button" class="small" [disabled]="!ops()?.length" (click)="save()">Save .sql…</button>
        <button type="button" class="primary" (click)="closed.emit()">Close</button>
      </div>
    </section>
  `,
  styles: `
    :host { position: fixed; inset: 0; z-index: 60; display: grid; grid-template: minmax(0, 1fr) / minmax(0, 1fr); place-items: center; padding: 16px; }
    .backdrop { position: absolute; inset: 0; background: var(--backdrop); }
    .dialog { position: relative; width: min(820px, 100%); max-height: calc(100vh - 32px); overflow: auto; background: var(--panel);
      color: var(--text); border: 1px solid var(--border); border-radius: 12px; box-shadow: var(--shadow-lg); padding: 20px 22px;
      display: flex; flex-direction: column; gap: 10px; font-size: 13px; }
    h2 { margin: 0; font-size: 17px; }
    h3 { margin: 6px 0 0; font-size: 12px; text-transform: uppercase; letter-spacing: 0.04em; color: var(--text-muted); }
    p { margin: 0; line-height: 1.5; }
    .note { color: var(--text-muted); font-size: 12px; }
    .error { color: var(--danger); }
    .pick { display: grid; grid-template-columns: minmax(0, 1fr) auto minmax(0, 1fr); gap: 8px; align-items: end; }
    .pick label { display: grid; gap: 3px; font-size: 12px; color: var(--text-muted); }
    select { font: inherit; font-size: 13px; padding: 5px 6px; border: 1px solid var(--border); border-radius: 6px; background: var(--panel); color: var(--text); min-width: 0; }
    .row { display: flex; justify-content: space-between; align-items: center; gap: 8px; }
    .inline { display: flex; align-items: center; gap: 6px; font-size: 12px; color: var(--text-muted); }
    ul { margin: 0; padding-left: 18px; display: grid; gap: 2px; }
    .ops { max-height: 180px; overflow: auto; }
    .ops li.danger { color: var(--danger); }
    .warnings li { color: var(--text-muted); font-size: 12px; }
    .impact { list-style: none; padding: 0; margin: 0 0 8px; display: grid; gap: 2px; }
    .impact .what { border: 0; background: none; padding: 2px 0; color: #b45309; font: inherit; font-size: 12px; text-align: left; cursor: pointer; }
    .impact .use { display: flex; gap: 8px; width: 100%; border: 0; background: none; padding: 1px 0 1px 14px; color: var(--text); font: inherit;
      font-size: 11.5px; text-align: left; cursor: pointer; min-width: 0; }
    .impact .use:hover { background: var(--hover); }
    .impact .loc { white-space: nowrap; font-weight: 600; }
    .impact code { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-muted); min-width: 0; }
    .sql { margin: 0; padding: 8px 10px; background: var(--panel-2); border-radius: 6px; font-family: var(--mono, monospace);
      font-size: 12px; overflow: auto; max-height: 320px; white-space: pre; }
    .small { font: inherit; font-size: 12px; border: 1px solid var(--border); background: var(--panel); color: var(--text); border-radius: 6px;
      padding: 4px 10px; cursor: pointer; }
    .small:disabled { opacity: 0.5; cursor: default; }
    .swap { height: 30px; }
    .actions { display: flex; justify-content: flex-end; gap: 8px; }
    .primary { font: inherit; font-size: 13px; border: 1px solid var(--accent); background: var(--accent); color: #fff; padding: 7px 16px;
      border-radius: 7px; cursor: pointer; }
  `,
})
export class CompareDialogComponent {
  readonly closed = output<void>();

  private readonly store = inject(WorkspaceStore);
  private readonly tabs = inject(TabsStore);
  private readonly profiles = inject(ProfilesService);
  private readonly drafts = inject(DraftService);
  private readonly api = inject(TauriApi);
  private readonly ddl = inject(DdlService);
  protected readonly code = inject(CodeStore);

  protected readonly dialects = MIGRATION_DIALECTS;
  /** .dbml files opened from this dialog. */
  private readonly files = signal<SchemaSource[]>([]);

  protected readonly sources = computed<SchemaSource[]>(() => {
    const out: SchemaSource[] = [];
    const src = this.store.source();
    const here = src?.label ?? "this tab";
    if (src?.kind === "db") {
      out.push({ id: "here:read", label: `${here}, as last read`, group: "This tab", load: async () => this.store.baseline() });
      out.push({ id: "here:dbml", label: `${here}, my DBML`, group: "This tab", load: async () => this.store.dbml() });
    } else if (src) {
      out.push({ id: "here:dbml", label: `${here}${this.store.dirty() ? ", with my edits" : ""}`, group: "This tab", load: async () => this.store.dbml() });
      if (this.store.dirty()) out.push({ id: "here:read", label: `${here}, as saved`, group: "This tab", load: async () => this.store.baseline() });
    } else if (this.store.dbml().trim()) {
      out.push({ id: "here:dbml", label: "This tab", group: "This tab", load: async () => this.store.dbml() });
    }
    const active = this.tabs.activeId();
    for (const t of this.tabs.tabs()) {
      const s = t.snapshot;
      if (t.id === active || !s?.source) continue;
      if (s.source.kind === "db") {
        out.push({ id: `tab:${t.id}:read`, label: `${s.source.label}, as last read`, group: "Other tabs", load: async () => s.baseline });
        out.push({ id: `tab:${t.id}:dbml`, label: `${s.source.label}, its DBML`, group: "Other tabs", load: async () => s.dbml });
      } else {
        out.push({ id: `tab:${t.id}:dbml`, label: s.source.label, group: "Other tabs", load: async () => s.dbml });
      }
    }
    for (const p of this.profiles.profiles()) {
      if (src?.kind === "db" && src.profileId === p.id) continue;
      out.push({
        id: `profile:${p.id}`,
        label: `${p.name || p.database || p.path}, as last read`,
        group: "Saved connections",
        load: async () => (await this.drafts.load(databaseKeyOf(p)))?.baseline ?? null,
      });
    }
    return [...out, ...this.files()];
  });

  protected readonly groups = computed(() => {
    const groups: { name: string; sources: SchemaSource[] }[] = [];
    for (const s of this.sources()) {
      let g = groups.find((x) => x.name === s.group);
      if (!g) groups.push((g = { name: s.group, sources: [] }));
      g.sources.push(s);
    }
    return groups;
  });

  protected readonly fromId = signal("");
  protected readonly toId = signal("");
  protected readonly target = signal<MigrationDialect>("postgres");
  protected readonly busy = signal(false);
  protected readonly error = signal<string | null>(null);
  protected readonly ops = signal<{ text: string; danger: boolean }[] | null>(null);
  protected readonly migration = signal<Migration | null>(null);
  /** What the script changes that the linked code still uses. */
  protected readonly impact = signal<CodeImpact[]>([]);
  protected readonly impactOpen = signal<string | null>(null);
  private run = 0;

  constructor() {
    void this.profiles.load();
    const list = this.sources();
    this.fromId.set(list.find((s) => s.id === "here:read")?.id ?? list[0]?.id ?? "");
    this.toId.set(list.find((s) => s.id === "here:dbml" && s.id !== this.fromId())?.id ?? list.find((s) => s.id !== this.fromId())?.id ?? "");
    const own = this.ddl.sourceDialect();
    if (own === "mysql" || own === "mssql" || own === "postgres") this.target.set(own);
    effect(() => void this.compare(this.fromId(), this.toId(), this.target()));
  }

  private source(id: string): SchemaSource | undefined {
    return this.sources().find((s) => s.id === id);
  }

  private async compare(fromId: string, toId: string, target: MigrationDialect): Promise<void> {
    const run = ++this.run;
    const from = this.source(fromId);
    const to = this.source(toId);
    this.error.set(null);
    if (!from || !to) {
      this.ops.set(null);
      this.migration.set(null);
      this.impact.set([]);
      this.error.set(this.sources().length < 2 ? "Open a database or a .dbml file to compare with." : "Pick two schemas.");
      return;
    }
    this.busy.set(true);
    try {
      const [a, b] = await Promise.all([from.load(), to.load()]);
      if (a === null || b === null) throw new Error(`Nothing saved for ${a === null ? from.label : to.label} yet: connect to it once first.`);
      const c = await compareDbml(a, b);
      if (run !== this.run) return;
      this.ops.set(c.diff.ops.map((o) => ({ text: describeOp(o), danger: DESTRUCTIVE.has(o.kind) })));
      const source = this.ddl.sourceDialect();
      const impact = impactOf(c.diff, this.code.index()?.usages ?? [], source);
      this.impact.set(impact);
      this.migration.set(migrationSql(c, { target, source, fromLabel: from.label, toLabel: to.label, codeImpact: impactLines(impact) }));
    } catch (err) {
      if (run !== this.run) return;
      this.ops.set(null);
      this.migration.set(null);
      this.impact.set([]);
      this.error.set((err as Error)?.message ?? String(err));
    } finally {
      if (run === this.run) this.busy.set(false);
    }
  }

  protected swap(): void {
    const from = this.fromId();
    this.fromId.set(this.toId());
    this.toId.set(from);
  }

  protected async openFile(): Promise<void> {
    const file = await this.api.openTextFile("DBML", ["dbml"]);
    if (!file) return;
    const name = file.path.split(/[\\/]/).pop() ?? file.path;
    const source: SchemaSource = { id: `file:${file.path}`, label: name, group: "Files", load: async () => file.contents };
    this.files.update((list) => [...list.filter((s) => s.id !== source.id), source]);
    this.toId.set(source.id);
  }

  protected async copy(): Promise<void> {
    const sql = this.migration()?.sql;
    if (!sql) return;
    await navigator.clipboard.writeText(sql);
    this.store.flash("Migration SQL copied");
  }

  protected async save(): Promise<void> {
    const sql = this.migration()?.sql;
    if (!sql) return;
    const base = (this.store.source()?.label ?? "schema").replace(/[^\w.-]+/g, "_");
    await this.api.saveFile({ defaultName: `${base}-migration.sql`, filterName: "SQL", extensions: ["sql"], contents: sql, base64: false });
  }
}
