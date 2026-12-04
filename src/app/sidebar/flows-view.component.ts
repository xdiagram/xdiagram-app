import { ChangeDetectionStrategy, Component, ElementRef, computed, effect, inject, signal, untracked, viewChild } from "@angular/core";

import { type Flow, type FlowInfo, flowTables } from "../code/code-index";
import { renderMermaid } from "../code/mermaid";
import { TauriApi, errorMessage } from "../core/tauri-api.service";
import { ThemeService } from "../core/theme.service";
import { CodeStore } from "../state/code.store";
import { WorkspaceStore } from "../state/workspace.store";

/**
 * The action flows of the linked folder (`docs/flows/*.md`): what happens to the data when a user
 * does something, as Mermaid diagrams agents save through xdiagram-mcp (or people write).
 */
@Component({
  selector: "app-flows-view",
  changeDetection: ChangeDetectionStrategy.OnPush,
  template: `
    @if (open(); as f) {
      <div class="flow-head">
        <button type="button" class="link" (click)="close()">‹ Flows</button>
        <span class="t" [title]="f.title">{{ f.title }}</span>
      </div>
      <div class="flow">
        @if (f.summary) {
          <p class="summary">{{ f.summary }}</p>
        }
        <div class="actions">
          <button type="button" (click)="showTables(f)" [disabled]="!resolved().ids.length"
            title="Hide every other table (Ctrl+Z brings them back)">Show its tables</button>
          <button type="button" (click)="code.flowViewer.set(f)" [disabled]="!f.mermaid || !!renderError()"
            title="Open the flow large: zoom, move, export">Expand</button>
          <button type="button" (click)="copy(f)" [disabled]="!f.mermaid">Copy Mermaid</button>
          <button type="button" (click)="openFile(f)">Open file</button>
        </div>
        @if (resolved().unknown.length) {
          <p class="warn">Not in this database: {{ resolved().unknown.join(", ") }}</p>
        }
        @if (renderError()) {
          <p class="warn">The diagram does not draw: {{ renderError() }}</p>
          <pre class="src">{{ f.mermaid }}</pre>
        } @else if (!f.mermaid) {
          <p class="muted">This file has no \`\`\`mermaid block.</p>
        }
        <div class="svg" #svg [hidden]="!!renderError() || !f.mermaid" (click)="code.flowViewer.set(f)" title="Click to open it large"></div>
        @if (f.savedBy) {
          <p class="muted">Saved by {{ f.savedBy }} · {{ f.file }}</p>
        }
      </div>
    } @else if (error()) {
      <p class="empty err">{{ error() }}</p>
    } @else if (flows(); as list) {
      @if (list.length) {
        <ul class="flows">
          @for (f of list; track f.name) {
            <li>
              <button type="button" (click)="show(f)">
                <span class="t">{{ f.title }}</span>
                <span class="muted">{{ f.tables.length }} {{ f.tables.length === 1 ? "table" : "tables" }}</span>
              </button>
            </li>
          }
        </ul>
      } @else {
        <div class="empty">
          <p>No flows in {{ code.folder() }}/docs/flows/ yet.</p>
          <p class="muted">A flow is what happens to the data when a user does something, drawn in Mermaid. Ask an AI agent connected
            through xdiagram-mcp, for example “map what happens when a customer places an order and save it as a flow”; it reads
            the code with get_code_map and find_code_usages and saves the flow here, once the connection allows it (Connect → edit → AI agents).</p>
        </div>
      }
      <button type="button" class="link refresh" (click)="load()">Refresh</button>
    } @else {
      <p class="empty">Reading the flows…</p>
    }
  `,
  styles: `
    :host { display: flex; flex-direction: column; min-height: 0; overflow: auto; flex: 1; }
    .empty { padding: 10px 12px; font-size: 12.5px; line-height: 1.5; margin: 0; }
    .muted { color: var(--text-muted); font-size: 11.5px; }
    .err, .warn { color: #b45309; font-size: 12px; }
    .flows { list-style: none; margin: 0; padding: 4px 0; }
    .flows button { display: flex; justify-content: space-between; gap: 8px; width: 100%; border: 0; background: none; padding: 5px 12px;
      font: inherit; font-size: 12.5px; color: var(--text); text-align: left; cursor: pointer; }
    .flows button:hover { background: var(--hover); }
    .t { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; font-weight: 600; }
    .flow-head { display: flex; gap: 8px; align-items: baseline; padding: 6px 12px 0; }
    .flow { padding: 4px 12px 12px; display: grid; gap: 6px; }
    .summary { margin: 0; font-size: 12.5px; line-height: 1.5; white-space: pre-wrap; }
    .actions { display: flex; gap: 6px; flex-wrap: wrap; }
    .actions button { font-size: 11.5px; padding: 2px 8px; }
    .link { border: 0; background: none; padding: 0; color: var(--accent); font: inherit; font-size: 12px; cursor: pointer; }
    .refresh { align-self: flex-start; margin: 4px 12px 10px; }
    .svg { overflow: auto; border: 1px solid var(--border); border-radius: 6px; padding: 6px; background: var(--panel); cursor: zoom-in; }
    .svg ::ng-deep svg { max-width: 100%; height: auto; }
    .src { font-size: 11px; white-space: pre-wrap; margin: 0; }
  `,
})
export class FlowsViewComponent {
  protected readonly code = inject(CodeStore);
  private readonly store = inject(WorkspaceStore);
  private readonly api = inject(TauriApi);
  private readonly theme = inject(ThemeService);
  private readonly svgHost = viewChild<ElementRef<HTMLDivElement>>("svg");

  protected readonly flows = signal<FlowInfo[] | null>(null);
  protected readonly error = signal<string | null>(null);
  protected readonly open = signal<Flow | null>(null);
  protected readonly renderError = signal<string | null>(null);
  protected readonly resolved = computed(() => flowTables(this.open()?.tables ?? [], this.store.view().tables));
  private run = 0;

  constructor() {
    effect(() => {
      this.code.profile();
      this.code.folder();
      untracked(() => {
        this.open.set(null);
        void this.load();
      });
    });
    // Draw the open flow (again when the theme changes).
    effect(() => {
      const f = this.open();
      const host = this.svgHost()?.nativeElement;
      const dark = this.theme.dark();
      if (!host) return;
      host.replaceChildren();
      if (!f?.mermaid) return;
      const run = ++this.run;
      renderMermaid(f.mermaid, dark).then(
        (svg) => {
          if (run !== this.run) return;
          // Mermaid's strict mode sanitizes the labels; the SVG is its own output.
          host.innerHTML = svg;
          this.renderError.set(null);
        },
        (err) => run === this.run && this.renderError.set(errorMessage(err)),
      );
    });
  }

  async load(): Promise<void> {
    const profile = this.code.profile();
    this.error.set(null);
    if (!profile?.codePath) {
      this.flows.set([]);
      return;
    }
    this.flows.set(null);
    try {
      this.flows.set(await this.api.listFlows(profile.id));
    } catch (err) {
      this.error.set(errorMessage(err));
    }
  }

  protected async show(f: FlowInfo): Promise<void> {
    const profile = this.code.profile();
    if (!profile) return;
    this.renderError.set(null);
    try {
      this.open.set(await this.api.readFlow(profile.id, f.name));
    } catch (err) {
      this.store.flash(errorMessage(err));
    }
  }

  protected close(): void {
    this.open.set(null);
    this.renderError.set(null);
  }

  protected showTables(f: Flow): void {
    this.store.showOnly(new Set(this.resolved().ids), `Flow: ${f.title}`);
  }

  protected copy(f: Flow): void {
    void navigator.clipboard.writeText(f.mermaid).then(() => this.store.flash("Mermaid copied"));
  }

  protected openFile(f: Flow): void {
    void this.code.openFile(f.file);
  }
}
