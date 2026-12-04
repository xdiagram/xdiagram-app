import { ChangeDetectionStrategy, Component, ElementRef, computed, effect, inject, signal, untracked, viewChild } from "@angular/core";

import { TauriApi, errorMessage } from "../core/tauri-api.service";
import { ThemeService } from "../core/theme.service";
import { CodeStore } from "../state/code.store";
import { WorkspaceStore } from "../state/workspace.store";
import { type FlowView, type Size, fitView, labelTable, openingView, pngSize, viewBoxSize, zoomAt } from "./flow-svg";
import { renderMermaid } from "./mermaid";

const MIN_SCALE = 0.1;
const MAX_SCALE = 4;
/** Fit never zooms a small flow in further than this. */
const FIT_MAX = 2;
const FIT_PAD = 32;
/** A flow too large to read whole opens at this zoom, from its top. */
const READABLE_SCALE = 0.6;
const PNG_SCALE = 2;
const SVG_NS = "http://www.w3.org/2000/svg";

/**
 * A flow, large: an overlay with its own pan (drag, or wheel) and zoom (Ctrl+wheel), the Mermaid
 * source, SVG and PNG export, and a click on a table's name to go to it on the diagram.
 */
@Component({
  selector: "app-flow-viewer",
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: { "(document:keydown.escape)": "close()" },
  template: `
    <div class="backdrop" (click)="close()"></div>
    <section class="panel" role="dialog" aria-modal="true" [attr.aria-label]="'Flow: ' + flow()?.title">
      <header>
        <span class="title" [title]="flow()?.title">{{ flow()?.title }}</span>
        <span class="spacer"></span>
        @if (mode() === "diagram" && !renderError()) {
          <span class="hint">drag or wheel to move · Ctrl+wheel zooms · click a table's name to go to it</span>
          <div class="group" role="group" aria-label="Zoom">
            <button type="button" class="btn icon" (click)="zoomBy(1 / 1.2)" title="Zoom out" aria-label="Zoom out">−</button>
            <span class="pct">{{ pct() }}%</span>
            <button type="button" class="btn icon" (click)="zoomBy(1.2)" title="Zoom in" aria-label="Zoom in">+</button>
          </div>
          <button type="button" class="btn" (click)="fit()" title="Show the whole flow">Fit</button>
        }
        <div class="group" role="group" aria-label="View">
          <button type="button" class="btn" [class.on]="mode() === 'diagram'" [attr.aria-pressed]="mode() === 'diagram'" (click)="setMode('diagram')">Diagram</button>
          <button type="button" class="btn" [class.on]="mode() === 'source'" [attr.aria-pressed]="mode() === 'source'" (click)="setMode('source')">Source</button>
        </div>
        <button type="button" class="btn" (click)="exportSvg()" [disabled]="!drawn()">Export SVG</button>
        <button type="button" class="btn" (click)="exportPng()" [disabled]="!drawn()">Export PNG</button>
        <button type="button" class="btn" (click)="copyPng()" [disabled]="!drawn()" title="Copy the flow as an image">Copy PNG</button>
        <button type="button" class="btn" (click)="copySource()">Copy Mermaid</button>
        <button type="button" class="btn icon close" (click)="close()" title="Close (Esc)" aria-label="Close">×</button>
      </header>
      @if (renderError(); as e) {
        <p class="error">The diagram does not draw: {{ e }}</p>
      }
      <div class="viewport" #viewport [hidden]="mode() !== 'diagram' || !!renderError()" [class.panning]="panning()"
        (wheel)="onWheel($event)" (pointerdown)="onPointerDown($event)">
        <div class="world" #world [style.transform]="transform()"></div>
      </div>
      @if (mode() === "source" || renderError()) {
        <pre class="src">{{ flow()?.mermaid }}</pre>
      }
    </section>
  `,
  styles: `
    :host { position: fixed; inset: 0; z-index: 30; display: block; }
    .backdrop { position: absolute; inset: 0; background: var(--backdrop, rgba(15, 23, 42, 0.35)); }
    .panel { position: absolute; inset: 24px; display: flex; flex-direction: column; background: var(--panel); border: 1px solid var(--border);
      border-radius: 12px; box-shadow: var(--shadow-md, 0 12px 40px rgba(0, 0, 0, 0.3)); overflow: hidden; }
    header { display: flex; align-items: center; gap: 8px; padding: 7px 10px; border-bottom: 1px solid var(--border); font-size: 12px;
      flex: none; min-width: 0; }
    .title { font-weight: 600; font-size: 13px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; min-width: 60px; }
    .spacer { flex: 1; }
    .hint { color: var(--text-muted); font-size: 11.5px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; min-width: 0; flex: 0 1 auto; }
    .group { display: flex; align-items: center; gap: 2px; flex: none; }
    .pct { width: 40px; text-align: center; color: var(--text-muted); font-variant-numeric: tabular-nums; }
    .btn { font: inherit; font-size: 12px; border: 1px solid var(--border); background: var(--panel); color: var(--text); border-radius: 6px;
      padding: 2px 9px; cursor: pointer; flex: none; }
    .btn:hover:not(:disabled) { background: var(--hover); }
    .btn:disabled { color: var(--text-muted); cursor: default; }
    .btn.on { border-color: var(--accent); color: var(--accent); }
    .btn.icon { width: 26px; padding: 2px 0; }
    .close { border-color: transparent; font-size: 16px; line-height: 1; }
    .error { margin: 0; padding: 8px 12px; color: var(--danger); font-size: 12.5px; flex: none; }
    .viewport { position: relative; flex: 1; min-height: 0; overflow: hidden; cursor: grab; touch-action: none; background: var(--panel); }
    .viewport.panning { cursor: grabbing; }
    .world { position: absolute; left: 0; top: 0; transform-origin: 0 0; }
    .world ::ng-deep svg { display: block; max-width: none !important; }
    .world ::ng-deep .xd-table { cursor: pointer; }
    .world ::ng-deep .xd-table:hover text { text-decoration: underline; }
    .world ::ng-deep text.xd-table:hover { text-decoration: underline; }
    .src { flex: 1; min-height: 0; overflow: auto; margin: 0; padding: 12px 14px; font-family: var(--mono); font-size: 12px; line-height: 1.5;
      white-space: pre; user-select: text; -webkit-user-select: text; }
  `,
})
export class FlowViewerComponent {
  private readonly code = inject(CodeStore);
  private readonly store = inject(WorkspaceStore);
  private readonly api = inject(TauriApi);
  private readonly theme = inject(ThemeService);
  private readonly viewportRef = viewChild.required<ElementRef<HTMLElement>>("viewport");
  private readonly worldRef = viewChild<ElementRef<HTMLElement>>("world");

  protected readonly flow = this.code.flowViewer;
  protected readonly mode = signal<"diagram" | "source">("diagram");
  protected readonly renderError = signal<string | null>(null);
  protected readonly panning = signal(false);
  protected readonly view = signal<FlowView>({ x: 0, y: 0, scale: 1 });
  /** The drawing on screen, and its size at 100%. */
  private readonly svg = signal<SVGSVGElement | null>(null);
  private readonly natural = signal<Size | null>(null);
  protected readonly drawn = computed(() => !!this.svg() && !!this.natural());
  protected readonly transform = computed(() => `translate(${this.view().x}px, ${this.view().y}px)`);
  protected readonly pct = computed(() => Math.round(this.view().scale * 100));

  /** The drawing as Mermaid made it (the one on screen also marks the tables), for the exports. */
  private pristine: SVGSVGElement | null = null;
  private placed = false;
  private run = 0;

  constructor() {
    // Draw the flow (again when the theme changes, keeping the view).
    effect(() => {
      const f = this.flow();
      const dark = this.theme.dark();
      const host = this.worldRef()?.nativeElement;
      if (!host) return;
      untracked(() => {
        const run = ++this.run;
        if (!f?.mermaid) return this.failed(f ? "the file has no ```mermaid block." : null, host);
        renderMermaid(f.mermaid, dark).then(
          (text) => run === this.run && this.show(text, host),
          (err) => run === this.run && this.failed(errorMessage(err), host),
        );
      });
    });
    // Zoom by resizing the drawing, not by scaling its pixels: the text stays sharp.
    effect(() => {
      const el = this.svg();
      const size = this.natural();
      const scale = this.view().scale;
      if (!el || !size) return;
      el.setAttribute("width", String(size.w * scale));
      el.setAttribute("height", String(size.h * scale));
    });
  }

  private show(text: string, host: HTMLElement): void {
    // Mermaid's strict mode sanitizes the labels; the SVG is its own output.
    host.innerHTML = text;
    const el = host.querySelector("svg");
    const box = viewBoxSize(el?.getAttribute("viewBox"));
    if (!el || !box) return this.failed("Mermaid drew nothing to show.", host);
    el.style.maxWidth = "";
    this.pristine = el.cloneNode(true) as SVGSVGElement;
    this.markTables(el);
    this.renderError.set(null);
    this.natural.set({ w: box.w, h: box.h });
    this.svg.set(el);
    this.place();
  }

  private failed(message: string | null, host: HTMLElement): void {
    host.replaceChildren();
    this.pristine = null;
    this.svg.set(null);
    this.natural.set(null);
    this.renderError.set(message);
  }

  /** Marks the labels that are a table of the diagram, so a click goes to it. */
  private markTables(el: SVGSVGElement): void {
    const tables = this.store.view().tables;
    for (const text of Array.from(el.querySelectorAll("text"))) {
      const label = (text.textContent ?? "").trim();
      const id = labelTable(label, tables);
      if (!id) continue;
      // The label's own box (a participant, a node), when its group holds nothing else.
      const group = text.parentElement;
      const target = group?.tagName.toLowerCase() === "g" && (group.textContent ?? "").trim() === label ? group : text;
      target.setAttribute("data-table", id);
      target.classList.add("xd-table");
      const title = document.createElementNS(SVG_NS, "title");
      title.textContent = `Show ${label} on the diagram`;
      target.prepend(title);
    }
  }

  // ------------------------------------------------------------------ viewport

  private size(): Size {
    const el = this.viewportRef().nativeElement;
    return { w: el.clientWidth, h: el.clientHeight };
  }

  /** The opening view, once (a redraw for the theme keeps where the user is). */
  private place(): void {
    const content = this.natural();
    const viewport = this.size();
    if (this.placed || !content || !viewport.w || !viewport.h) return;
    this.placed = true;
    this.view.set(openingView(content, viewport, FIT_PAD, MIN_SCALE, READABLE_SCALE));
  }

  protected fit(): void {
    const content = this.natural();
    if (content) this.view.set(fitView(content, this.size(), FIT_PAD, MIN_SCALE, FIT_MAX));
  }

  protected zoomBy(factor: number): void {
    const { w, h } = this.size();
    this.view.update((v) => zoomAt(v, w / 2, h / 2, factor, MIN_SCALE, MAX_SCALE));
  }

  protected onWheel(e: WheelEvent): void {
    e.preventDefault();
    if (e.ctrlKey || e.metaKey) {
      const r = this.viewportRef().nativeElement.getBoundingClientRect();
      this.view.update((v) => zoomAt(v, e.clientX - r.left, e.clientY - r.top, Math.exp(-e.deltaY * 0.0025), MIN_SCALE, MAX_SCALE));
    } else {
      this.view.update((v) => ({ ...v, x: v.x - e.deltaX, y: v.y - e.deltaY }));
    }
  }

  /** A drag moves the flow; a press and release on a table's name goes to the table. */
  protected onPointerDown(e: PointerEvent): void {
    if (e.button !== 0 && e.button !== 1) return;
    e.preventDefault();
    const el = this.viewportRef().nativeElement;
    const table = e.button === 0 ? ((e.target as Element).closest("[data-table]")?.getAttribute("data-table") ?? null) : null;
    const start = { x: e.clientX, y: e.clientY, vx: this.view().x, vy: this.view().y };
    let moved = false;
    el.setPointerCapture(e.pointerId);
    const onMove = (ev: PointerEvent) => {
      const dx = ev.clientX - start.x;
      const dy = ev.clientY - start.y;
      if (!moved && Math.hypot(dx, dy) < 3) return;
      moved = true;
      this.panning.set(true);
      this.view.update((v) => ({ ...v, x: start.vx + dx, y: start.vy + dy }));
    };
    const onEnd = (ev: PointerEvent) => {
      el.removeEventListener("pointermove", onMove);
      el.removeEventListener("pointerup", onEnd);
      el.removeEventListener("pointercancel", onEnd);
      this.panning.set(false);
      if (!moved && table && ev.type === "pointerup") this.goToTable(table);
    };
    el.addEventListener("pointermove", onMove);
    el.addEventListener("pointerup", onEnd);
    el.addEventListener("pointercancel", onEnd);
  }

  private goToTable(id: string): void {
    this.close();
    setTimeout(() => this.store.diagram?.focusTable(id), 0);
  }

  protected setMode(mode: "diagram" | "source"): void {
    this.mode.set(mode);
    // A flow drawn while its source was shown has no view yet: the viewport had no size.
    if (mode === "diagram") setTimeout(() => this.place(), 0);
  }

  protected close(): void {
    this.code.flowViewer.set(null);
  }

  // ------------------------------------------------------------------ export

  /** The drawing as a file of its own: its real size, and the background it was drawn for. */
  private standalone(): { text: string; size: Size } | null {
    const size = this.natural();
    const box = viewBoxSize(this.pristine?.getAttribute("viewBox"));
    if (!this.pristine || !size || !box) return null;
    const el = this.pristine.cloneNode(true) as SVGSVGElement;
    el.setAttribute("xmlns", SVG_NS);
    el.setAttribute("width", String(size.w));
    el.setAttribute("height", String(size.h));
    const back = document.createElementNS(SVG_NS, "rect");
    for (const [k, v] of Object.entries({ x: box.x, y: box.y, width: box.w, height: box.h })) back.setAttribute(k, String(v));
    back.setAttribute("fill", getComputedStyle(this.viewportRef().nativeElement).backgroundColor || "#ffffff");
    el.prepend(back);
    return { text: new XMLSerializer().serializeToString(el), size };
  }

  /** The drawing as PNG, base64. */
  private async png(): Promise<string | null> {
    const s = this.standalone();
    if (!s) return null;
    const img = new Image();
    img.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(s.text)}`;
    await img.decode();
    const { w, h } = pngSize(s.size.w, s.size.h, PNG_SCALE);
    const canvas = document.createElement("canvas");
    canvas.width = w;
    canvas.height = h;
    canvas.getContext("2d")!.drawImage(img, 0, 0, w, h);
    const url = canvas.toDataURL("image/png");
    return url.slice(url.indexOf(",") + 1);
  }

  protected async exportSvg(): Promise<void> {
    const s = this.standalone();
    if (s) await this.save("svg", "SVG image", s.text, false);
  }

  protected async exportPng(): Promise<void> {
    try {
      const data = await this.png();
      if (data) await this.save("png", "PNG image", data, true);
    } catch (err) {
      this.store.flash(`Could not make the image: ${errorMessage(err)}`);
    }
  }

  protected async copyPng(): Promise<void> {
    try {
      const data = await this.png();
      if (!data) return;
      const { writeImage } = await import("@tauri-apps/plugin-clipboard-manager");
      await writeImage(Uint8Array.from(atob(data), (c) => c.charCodeAt(0)));
      this.store.flash("Flow copied as an image");
    } catch (err) {
      this.store.flash(`Could not copy the image: ${errorMessage(err)}`);
    }
  }

  private async save(ext: string, filterName: string, contents: string, base64: boolean): Promise<void> {
    try {
      const path = await this.api.saveFile({ defaultName: `${this.flow()?.name ?? "flow"}.${ext}`, filterName, extensions: [ext], contents, base64 });
      if (path) this.store.flash(`Saved ${path}`);
    } catch (err) {
      this.store.flash(`Could not save: ${errorMessage(err)}`);
    }
  }

  protected copySource(): void {
    const text = this.flow()?.mermaid;
    if (text) void navigator.clipboard?.writeText(text).then(() => this.store.flash("Mermaid copied"));
  }
}
