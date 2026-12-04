import type { Point } from "../persistence/layout.service";
import type { Rect } from "./geometry";

export type AlignMode = "left" | "centerX" | "right" | "top" | "centerY" | "bottom";
export type DistributeMode = "horizontal" | "vertical";

/** A table's box, keyed by its id. */
export type Boxes = ReadonlyMap<string, Rect>;

/** New positions that line the boxes up on one edge (or centre line) of the group. */
export function align(boxes: Boxes, mode: AlignMode): Record<string, Point> {
  const list = [...boxes.entries()];
  if (list.length < 2) return {};
  const rects = list.map(([, r]) => r);
  const minX = Math.min(...rects.map((r) => r.x));
  const maxX = Math.max(...rects.map((r) => r.x + r.w));
  const minY = Math.min(...rects.map((r) => r.y));
  const maxY = Math.max(...rects.map((r) => r.y + r.h));
  const out: Record<string, Point> = {};
  for (const [id, r] of list) {
    let { x, y } = r;
    if (mode === "left") x = minX;
    else if (mode === "right") x = maxX - r.w;
    else if (mode === "centerX") x = (minX + maxX) / 2 - r.w / 2;
    else if (mode === "top") y = minY;
    else if (mode === "bottom") y = maxY - r.h;
    else y = (minY + maxY) / 2 - r.h / 2;
    out[id] = { x: Math.round(x), y: Math.round(y) };
  }
  return out;
}

/**
 * New positions with equal gaps between neighbours, in their current order along the axis. The
 * first and last boxes stay; when there is too little room (gaps under 24 px), the boxes are laid
 * out 24 px apart from the first one instead.
 */
export function distribute(boxes: Boxes, mode: DistributeMode): Record<string, Point> {
  const list = [...boxes.entries()];
  if (list.length < 3) return {};
  const horizontal = mode === "horizontal";
  const start = (r: Rect) => (horizontal ? r.x : r.y);
  const size = (r: Rect) => (horizontal ? r.w : r.h);
  list.sort(([a, ra], [b, rb]) => start(ra) - start(rb) || (a < b ? -1 : 1));
  const first = list[0][1];
  const last = list[list.length - 1][1];
  const total = list.reduce((n, [, r]) => n + size(r), 0);
  const span = start(last) + size(last) - start(first);
  const gap = Math.max(24, (span - total) / (list.length - 1));
  const out: Record<string, Point> = {};
  let at = start(first);
  for (const [id, r] of list) {
    out[id] = horizontal ? { x: Math.round(at), y: r.y } : { x: r.x, y: Math.round(at) };
    at += size(r) + gap;
  }
  return out;
}
