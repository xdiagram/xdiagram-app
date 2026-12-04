import { flowTables } from "./code-index";

/** Where the flow viewer looks: the drawing's offset in the viewport, and its zoom. */
export interface FlowView {
  x: number;
  y: number;
  scale: number;
}

export interface Size {
  w: number;
  h: number;
}

/** A drawing's own size, from its `viewBox` (Mermaid sets `width="100%"`, not a size). */
export function viewBoxSize(viewBox: string | null | undefined): (Size & { x: number; y: number }) | null {
  const n = (viewBox ?? "").trim().split(/[\s,]+/).map(Number);
  if (n.length !== 4 || n.some((v) => !Number.isFinite(v)) || n[2] <= 0 || n[3] <= 0) return null;
  return { x: n[0], y: n[1], w: n[2], h: n[3] };
}

/** Zooms by `factor`, keeping the point under (`px`, `py`) of the viewport where it is. */
export function zoomAt(view: FlowView, px: number, py: number, factor: number, min: number, max: number): FlowView {
  const scale = clamp(view.scale * factor, min, max);
  const wx = (px - view.x) / view.scale;
  const wy = (py - view.y) / view.scale;
  return { x: px - wx * scale, y: py - wy * scale, scale };
}

/** The whole drawing, centred, with `pad` around it; never zoomed in past `max`. */
export function fitView(content: Size, viewport: Size, pad: number, min: number, max: number): FlowView {
  const scale = clamp(Math.min((viewport.w - pad * 2) / content.w, (viewport.h - pad * 2) / content.h, max), min, max);
  return { x: (viewport.w - content.w * scale) / 2, y: (viewport.h - content.h * scale) / 2, scale };
}

/**
 * The view a flow opens with: all of it when that stays readable, else at `readable`, from its
 * top (and from its left when it is wider than the viewport).
 */
export function openingView(content: Size, viewport: Size, pad: number, min: number, readable: number): FlowView {
  const fit = fitView(content, viewport, pad, min, 1);
  if (fit.scale >= readable) return fit;
  return { x: Math.max(pad, (viewport.w - content.w * readable) / 2), y: pad, scale: readable };
}

/** The table a label of the drawing names (a participant, a node), by the rule flows use for their tables. */
export function labelTable(label: string, tables: readonly { id: string; name: string }[]): string | null {
  const text = label.trim();
  if (!text || /\s/.test(text)) return null;
  return flowTables([text], tables).ids[0] ?? null;
}

/** The pixel size of a PNG of the drawing at `scale`, smaller when a side would pass `maxSide`. */
export function pngSize(w: number, h: number, scale: number, maxSide = 8192): Size {
  const k = Math.min(scale, maxSide / w, maxSide / h);
  return { w: Math.max(1, Math.round(w * k)), h: Math.max(1, Math.round(h * k)) };
}

function clamp(v: number, lo: number, hi: number): number {
  return Math.min(hi, Math.max(lo, v));
}
