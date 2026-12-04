import { ChangeDetectionStrategy, Component, ElementRef, afterNextRender, inject, input, output } from "@angular/core";

import type { AlignMode, DistributeMode } from "./align";
import { HEADER_COLORS } from "./canvas-edit";

export interface CanvasMenuState {
  x: number;
  y: number;
  /** Table under the pointer, or null for the empty background. */
  tableId: string | null;
  tableLabel: string | null;
  field: string | null;
  headerColor: string | null;
  /** Pointer position in diagram coordinates (for "New table here"). */
  world: { x: number; y: number };
  canBrowse: boolean;
  /** Selected tables the menu acts on (more than one: the selection menu). */
  count: number;
  /** Files of the linked code that use the table; null without a linked folder. */
  codeFiles: number | null;
}

export type CanvasMenuAction =
  | { kind: "renameTable" }
  | { kind: "renameColumn" }
  | { kind: "addColumn" }
  | { kind: "color"; color: string | null }
  | { kind: "reveal" }
  | { kind: "code" }
  | { kind: "browse" }
  | { kind: "profile" }
  | { kind: "query" }
  | { kind: "joinPath" }
  | { kind: "joinPathTo" }
  | { kind: "hide" }
  | { kind: "showOnly" }
  | { kind: "isolate" }
  | { kind: "copy" }
  | { kind: "sample" }
  | { kind: "newTable" }
  | { kind: "newNote" }
  | { kind: "fit" }
  | { kind: "align"; mode: AlignMode }
  | { kind: "distribute"; mode: DistributeMode };

@Component({
  selector: "app-canvas-menu",
  changeDetection: ChangeDetectionStrategy.OnPush,
  host: {
    role: "menu",
    "[style.left.px]": "state().x",
    "[style.top.px]": "state().y",
    "(document:keydown.escape)": "closed.emit()",
    "(document:pointerdown)": "onOutside($event)",
    "(contextmenu)": "$event.preventDefault()",
  },
  template: `
    @if (state().tableId && state().count > 1) {
      <div class="title">{{ state().count }} tables selected</div>
      <button type="button" role="menuitem" (click)="pick({ kind: 'hide' })">Hide {{ state().count }} tables</button>
      <button type="button" role="menuitem" (click)="pick({ kind: 'showOnly' })">Show only these</button>
      <button type="button" role="menuitem" (click)="pick({ kind: 'isolate' })">Show only these &amp; related</button>
      @if (state().count === 2) {
        <button type="button" role="menuitem" (click)="pick({ kind: 'joinPath' })" title="The best ways to join the two tables, from the first one selected">Show join path</button>
      }
      @if (state().canBrowse) {
        <button type="button" role="menuitem" (click)="pick({ kind: 'query' })">Add to query</button>
      }
      <button type="button" role="menuitem" (click)="pick({ kind: 'copy' })">Copy names</button>
      <div class="sep"></div>
      <div class="icons" role="group" aria-label="Align">
        <span>Align</span>
        @for (a of aligns; track a.mode) {
          <button type="button" role="menuitem" [title]="a.title" [attr.aria-label]="a.title" (click)="pick({ kind: 'align', mode: a.mode })">{{ a.icon }}</button>
        }
      </div>
      @if (state().count > 2) {
        <div class="icons" role="group" aria-label="Distribute">
          <span>Spread</span>
          <button type="button" role="menuitem" title="Distribute horizontally" aria-label="Distribute horizontally"
            (click)="pick({ kind: 'distribute', mode: 'horizontal' })">⇹</button>
          <button type="button" role="menuitem" title="Distribute vertically" aria-label="Distribute vertically"
            (click)="pick({ kind: 'distribute', mode: 'vertical' })">⇳</button>
        </div>
      }
    } @else if (state().tableId) {
      <div class="title">{{ state().tableLabel }}</div>
      <button type="button" role="menuitem" (click)="pick({ kind: 'renameTable' })">Rename table…<kbd>dbl-click header</kbd></button>
      @if (state().field) {
        <button type="button" role="menuitem" (click)="pick({ kind: 'renameColumn' })">Rename “{{ state().field }}”…<kbd>dbl-click row</kbd></button>
      }
      <button type="button" role="menuitem" (click)="pick({ kind: 'addColumn' })">Add column…</button>
      <div class="swatches" role="group" aria-label="Header colour">
        @for (c of colors; track c) {
          <button type="button" class="swatch" [class.on]="sameColor(c)" [style.background]="c" [title]="c"
            (click)="pick({ kind: 'color', color: c })"></button>
        }
        <button type="button" class="swatch none" [class.on]="!state().headerColor" title="Default colour"
          (click)="pick({ kind: 'color', color: null })">×</button>
      </div>
      <div class="sep"></div>
      @if (state().canBrowse) {
        <button type="button" role="menuitem" (click)="pick({ kind: 'browse' })">Browse data</button>
        <button type="button" role="menuitem" (click)="pick({ kind: 'profile' })">Profile data</button>
        <button type="button" role="menuitem" (click)="pick({ kind: 'query' })">Add to query</button>
      }
      <button type="button" role="menuitem" (click)="pick({ kind: 'joinPathTo' })" title="Type the other table: the best ways to join them">Find join path to…</button>
      <button type="button" role="menuitem" (click)="pick({ kind: 'reveal' })">Reveal in editor</button>
      @if (state().codeFiles !== null) {
        <button type="button" role="menuitem" (click)="pick({ kind: 'code' })">Used in code<kbd>{{ state().codeFiles ? state().codeFiles + " files" : "none" }}</kbd></button>
      }
      <button type="button" role="menuitem" (click)="pick({ kind: 'hide' })">Hide from diagram</button>
      <button type="button" role="menuitem" (click)="pick({ kind: 'isolate' })">Show only this &amp; related</button>
      <button type="button" role="menuitem" (click)="pick({ kind: 'copy' })">Copy name</button>
      <button type="button" role="menuitem" (click)="pick({ kind: 'sample' })">Generate sample data…</button>
    } @else {
      <button type="button" role="menuitem" (click)="pick({ kind: 'newTable' })">New table here</button>
      <button type="button" role="menuitem" (click)="pick({ kind: 'newNote' })">New note here</button>
      <button type="button" role="menuitem" (click)="pick({ kind: 'fit' })">Fit diagram</button>
    }
  `,
  styles: `
    :host { position: absolute; z-index: 8; min-width: 210px; padding: 4px; background: var(--panel); color: var(--text);
      border: 1px solid var(--border); border-radius: 8px; box-shadow: var(--shadow-md); font-size: 12.5px; }
    .title { padding: 6px 10px 4px; font-size: 11.5px; font-weight: 600; color: var(--text-muted); overflow: hidden;
      text-overflow: ellipsis; white-space: nowrap; max-width: 260px; }
    button[role="menuitem"] { display: flex; justify-content: space-between; align-items: center; gap: 14px; width: 100%;
      font: inherit; text-align: left; border: 0; background: transparent; color: var(--text); padding: 6px 10px;
      border-radius: 5px; cursor: pointer; }
    button[role="menuitem"]:hover, button[role="menuitem"]:focus-visible { background: var(--hover); outline: none; }
    kbd { font-family: var(--font); font-size: 10.5px; color: var(--text-muted); }
    .swatches { display: flex; flex-wrap: wrap; gap: 5px; padding: 6px 10px 8px; max-width: 220px; }
    .swatch { width: 18px; height: 18px; border-radius: 4px; border: 1px solid rgba(0,0,0,0.15); cursor: pointer; padding: 0; }
    .swatch.on { outline: 2px solid var(--accent); outline-offset: 1px; }
    .swatch.none { background: var(--panel-2); color: var(--text-muted); font-size: 12px; line-height: 1; }
    .sep { height: 1px; background: var(--border); margin: 4px 2px; }
    .icons { display: flex; align-items: center; gap: 2px; padding: 2px 6px 2px 10px; }
    .icons span { flex: 1; font-size: 12.5px; color: var(--text-muted); }
    .icons button[role="menuitem"] { width: 26px; height: 24px; padding: 0; justify-content: center; font-size: 14px; }
  `,
})
export class CanvasMenuComponent {
  readonly state = input.required<CanvasMenuState>();
  readonly action = output<CanvasMenuAction>();
  readonly closed = output<void>();
  protected readonly colors = HEADER_COLORS;
  protected readonly aligns: { mode: AlignMode; icon: string; title: string }[] = [
    { mode: "left", icon: "⇤", title: "Align left edges" },
    { mode: "centerX", icon: "↔", title: "Align centres (vertical line)" },
    { mode: "right", icon: "⇥", title: "Align right edges" },
    { mode: "top", icon: "⤒", title: "Align top edges" },
    { mode: "centerY", icon: "↕", title: "Align middles (horizontal line)" },
    { mode: "bottom", icon: "⤓", title: "Align bottom edges" },
  ];
  private readonly el = inject(ElementRef<HTMLElement>);

  constructor() {
    // Keep the menu inside the canvas.
    afterNextRender(() => {
      const host = this.el.nativeElement as HTMLElement;
      const parent = host.parentElement;
      if (!parent) return;
      const maxX = parent.clientWidth - host.offsetWidth - 6;
      const maxY = parent.clientHeight - host.offsetHeight - 6;
      if (host.offsetLeft > maxX) host.style.left = `${Math.max(6, maxX)}px`;
      if (host.offsetTop > maxY) host.style.top = `${Math.max(6, maxY)}px`;
      host.querySelector<HTMLButtonElement>("button")?.focus();
    });
  }

  protected sameColor(c: string): boolean {
    return (this.state().headerColor ?? "").toLowerCase() === c.toLowerCase();
  }

  protected pick(action: CanvasMenuAction): void {
    this.action.emit(action);
    this.closed.emit();
  }

  protected onOutside(event: PointerEvent): void {
    if (!(this.el.nativeElement as HTMLElement).contains(event.target as Node)) this.closed.emit();
  }
}
