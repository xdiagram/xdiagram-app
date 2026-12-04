import { AfterViewInit, ChangeDetectionStrategy, Component, ElementRef, computed, inject, output, viewChild } from "@angular/core";

import type { ColumnHit, TableHit } from "../core/tauri-api.service";
import { DraggableDialogDirective } from "../core/draggable-dialog.directive";
import { displayTable } from "../diagram/view-model";
import { BrowserStore } from "../state/browser.store";
import { FindValueStore } from "../state/find-value.store";
import { WorkspaceStore } from "../state/workspace.store";
import { hitFilter, hitTableId, progressLabel, rowsLabel } from "./find-value";

/** "Find a value in all tables": the search form and the tables (and columns) that hold the value. */
@Component({
  selector: "app-find-value-dialog",
  imports: [DraggableDialogDirective],
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { "(document:keydown.escape)": "closed.emit()" },
  template: `
    <div class="backdrop" (click)="closed.emit()"></div>
    <section class="dialog" appDraggableDialog role="dialog" aria-modal="true" aria-labelledby="find-title">
      <header data-drag-handle>
        <h2 id="find-title">Find a value in all tables</h2>
      </header>

      <form class="form" (submit)="$event.preventDefault(); store.run()">
        <input #box type="search" class="text" placeholder="A value: an id, a code, an email…" spellcheck="false" autocomplete="off"
          aria-label="Value to look for" [value]="store.text()" (input)="store.text.set($any($event.target).value)" />
        @if (store.running()) {
          <button type="button" (click)="store.cancel()">Cancel</button>
        } @else {
          <button type="submit" class="primary" [disabled]="!store.text().trim()">Search</button>
        }
      </form>
      <div class="options">
        <label title="Text columns that contain the value anywhere"><input type="radio" name="find-mode" [checked]="!store.exact()" (change)="store.exact.set(false)" /> Contains</label>
        <label title="Columns whose whole value is this (an index on the column can serve it)">
          <input type="radio" name="find-mode" [checked]="store.exact()" (change)="store.exact.set(true)" /> Exact value</label>
        <label title="Match upper and lower case exactly" [class.dim]="store.exact()">
          <input type="checkbox" [checked]="store.cs()" [disabled]="store.exact()" (change)="store.cs.set($any($event.target).checked)" /> Aa</label>
        <span class="gap"></span>
        <label title="Views repeat the rows of their tables"><input type="checkbox" [checked]="store.views()" (change)="store.views.set($any($event.target).checked)" /> Views too</label>
        <label title="Leave out the tables hidden on the diagram">
          <input type="checkbox" [checked]="store.visibleOnly()" (change)="store.visibleOnly.set($any($event.target).checked)" /> Visible tables only</label>
      </div>

      @if (store.searched(); as q) {
        <div class="status" role="status">
          @if (store.running()) {
            <span class="spinner"></span>
          }
          <span>{{ progress() }}{{ store.cancelled() ? " · cancelled" : "" }}</span>
        </div>
        @if (store.error(); as e) {
          <p class="error">{{ e }}</p>
        }

        @if (results().matched.length) {
          <ul class="hits">
            @for (h of results().matched; track id(h)) {
              <li>
                <button type="button" class="link" title="Show these rows" (click)="openTable(h)">{{ short(id(h)) }}</button>
                <span class="rows">{{ rows(h.rows) }}</span>
                <span class="cols">
                  @for (c of h.columns; track c.name) {
                    <button type="button" class="chip" [title]="'Show the rows with it in ' + c.name" (click)="openTable(h, c)">
                      {{ c.name }} <span class="n">{{ c.count.toLocaleString("en-US") }}</span>
                    </button>
                  }
                </span>
              </li>
            }
          </ul>
        } @else if (!store.running() && !store.error() && !store.cancelled()) {
          <p class="note">
            “{{ q.text }}” is in none of the tables searched.
            @if (q.exact) {
              Exact value compares whole values: try Contains.
            }
          </p>
        }

        @if (results().unsearched.length) {
          <details class="unsearched">
            <summary>{{ results().unsearched.length }} not searched (too slow, or failed)</summary>
            <ul>
              @for (h of results().unsearched; track id(h)) {
                <li><span class="name">{{ short(id(h)) }}</span> <span class="why">{{ h.message }}</span></li>
              }
            </ul>
            <button type="button" [disabled]="store.running()" (click)="store.retry()">Search these again with a longer time limit</button>
          </details>
        }
      } @else {
        <p class="note">
          Looks in every column of every table that could hold the value and lists the tables where it is. Read-only; each table gets
          the query time limit from Settings.
        </p>
      }

      <div class="actions">
        @if (results().matched.length > 0 && !store.running()) {
          <button type="button" title="Hide every other table on the diagram (one undo step)" (click)="showOnly()">Show only these tables</button>
        }
        <span class="gap"></span>
        <button type="button" (click)="closed.emit()">Close</button>
      </div>
    </section>
  `,
  styles: `
    :host { position: fixed; inset: 0; z-index: 60; display: grid; grid-template: minmax(0, 1fr) / minmax(0, 1fr); place-items: center; padding: 16px; }
    .backdrop { position: absolute; inset: 0; background: var(--backdrop); }
    .dialog { position: relative; width: min(640px, 100%); max-height: calc(100vh - 32px); overflow: auto; background: var(--panel);
      color: var(--text); border: 1px solid var(--border); border-radius: 12px; box-shadow: var(--shadow-lg); padding: 20px 22px;
      display: flex; flex-direction: column; gap: 10px; font-size: 13px; }
    h2 { margin: 0; font-size: 17px; }
    p { margin: 0; line-height: 1.5; }
    .form { display: flex; gap: 8px; }
    .text { flex: 1; min-width: 0; font: inherit; font-family: var(--mono, monospace); font-size: 13px; border: 1px solid var(--border);
      border-radius: 7px; background: var(--input-bg, var(--panel)); color: var(--text); padding: 7px 10px; }
    .text:focus { outline: 2px solid var(--accent); outline-offset: -1px; }
    button { font: inherit; font-size: 13px; border: 1px solid var(--border); background: var(--panel); color: var(--text); padding: 6px 14px;
      border-radius: 7px; cursor: pointer; }
    button:hover:not(:disabled) { background: var(--hover); }
    button:disabled { opacity: 0.5; cursor: default; }
    button.primary { border-color: var(--accent); background: var(--accent); color: #fff; }
    button.primary:hover:not(:disabled) { background: var(--accent-strong, var(--accent)); }
    .options { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 14px; font-size: 12px; color: var(--text-muted); }
    .options label { display: flex; align-items: center; gap: 4px; cursor: pointer; }
    .options label.dim { opacity: 0.5; }
    .options input { margin: 0; }
    .gap { flex: 1; }
    .status { display: flex; align-items: center; gap: 8px; color: var(--text-muted); font-size: 12px; }
    .spinner { width: 13px; height: 13px; border-radius: 50%; border: 2px solid var(--border); border-top-color: var(--accent);
      animation: find-spin 0.8s linear infinite; flex: none; }
    @keyframes find-spin { to { transform: rotate(360deg); } }
    .error { color: var(--danger); }
    .note { color: var(--text-muted); font-size: 12px; }
    ul { list-style: none; margin: 0; padding: 0; }
    .hits { display: grid; border: 1px solid var(--border); border-radius: 8px; overflow: hidden; }
    .hits li { display: flex; flex-wrap: wrap; align-items: baseline; gap: 4px 10px; padding: 7px 10px; }
    .hits li + li { border-top: 1px solid var(--border); }
    .link { font-weight: 600; border: 0; background: none; color: var(--accent); padding: 0; border-radius: 0; }
    .link:hover:not(:disabled) { background: none; text-decoration: underline; }
    .rows { color: var(--text-muted); font-size: 12px; font-variant-numeric: tabular-nums; }
    .cols { display: flex; flex-wrap: wrap; gap: 4px; margin-left: auto; justify-content: flex-end; }
    .chip { font-family: var(--mono, monospace); font-size: 11.5px; padding: 1px 8px; border-radius: 10px; background: var(--panel-2); }
    .chip .n { color: var(--text-muted); font-variant-numeric: tabular-nums; }
    .unsearched { font-size: 12px; color: var(--text-muted); }
    .unsearched summary { cursor: pointer; }
    .unsearched ul { display: grid; gap: 2px; margin: 6px 0 8px; max-height: 140px; overflow: auto; }
    .unsearched .name { color: var(--text); font-weight: 600; }
    .unsearched button { font-size: 12px; padding: 3px 10px; }
    .actions { display: flex; align-items: center; gap: 8px; margin-top: 4px; }
  `,
})
export class FindValueDialogComponent implements AfterViewInit {
  protected readonly store = inject(FindValueStore);
  private readonly browser = inject(BrowserStore);
  private readonly workspace = inject(WorkspaceStore);
  readonly closed = output<void>();

  private readonly box = viewChild.required<ElementRef<HTMLInputElement>>("box");
  protected readonly results = this.store.results;
  protected readonly progress = computed(() => progressLabel(this.store.results(), this.store.total(), this.store.running()));
  protected readonly short = displayTable;
  protected readonly id = hitTableId;
  protected readonly rows = rowsLabel;

  ngAfterViewInit(): void {
    const input = this.box().nativeElement;
    input.focus();
    input.select();
  }

  /** The table's matching rows in the data browser: in any column, or in the one clicked. */
  protected openTable(hit: TableHit, column?: ColumnHit): void {
    const query = this.store.searched();
    if (!query) return;
    this.browser.showWhere(hitTableId(hit), hitFilter(query, column));
    this.closed.emit();
  }

  protected showOnly(): void {
    const query = this.store.searched();
    const ids = new Set(this.store.results().matched.map(hitTableId));
    if (!query || !ids.size) return;
    this.workspace.showOnly(ids, `Show tables holding “${query.text}”`);
    this.closed.emit();
    setTimeout(() => this.workspace.diagram?.fit(), 0);
  }
}
