import { align, distribute } from "./align";
import type { Rect } from "./geometry";

const boxes = (list: [string, Rect][]) => new Map(list);

describe("align", () => {
  const b = boxes([
    ["a", { x: 10, y: 0, w: 100, h: 50 }],
    ["b", { x: 200, y: 80, w: 50, h: 30 }],
    ["c", { x: 60, y: 300, w: 80, h: 100 }],
  ]);

  it("lines up edges and centre lines", () => {
    expect(align(b, "left")).toEqual({ a: { x: 10, y: 0 }, b: { x: 10, y: 80 }, c: { x: 10, y: 300 } });
    expect(align(b, "right")).toEqual({ a: { x: 150, y: 0 }, b: { x: 200, y: 80 }, c: { x: 170, y: 300 } });
    expect(align(b, "centerX")).toEqual({ a: { x: 80, y: 0 }, b: { x: 105, y: 80 }, c: { x: 90, y: 300 } });
    expect(align(b, "top")).toEqual({ a: { x: 10, y: 0 }, b: { x: 200, y: 0 }, c: { x: 60, y: 0 } });
    expect(align(b, "bottom")).toEqual({ a: { x: 10, y: 350 }, b: { x: 200, y: 370 }, c: { x: 60, y: 300 } });
    expect(align(b, "centerY")).toEqual({ a: { x: 10, y: 175 }, b: { x: 200, y: 185 }, c: { x: 60, y: 150 } });
  });

  it("needs two boxes", () => {
    expect(align(boxes([["a", { x: 1, y: 2, w: 3, h: 4 }]]), "left")).toEqual({});
  });
});

describe("distribute", () => {
  it("evens the gaps, keeping the first and last box", () => {
    const b = boxes([
      ["c", { x: 500, y: 9, w: 100, h: 10 }],
      ["a", { x: 0, y: 1, w: 100, h: 10 }],
      ["b", { x: 120, y: 5, w: 100, h: 10 }],
    ]);
    // Span 0..600, 300 of boxes: gaps of 150.
    expect(distribute(b, "horizontal")).toEqual({ a: { x: 0, y: 1 }, b: { x: 250, y: 5 }, c: { x: 500, y: 9 } });
  });

  it("spaces boxes 24 px apart when they have no room", () => {
    const b = boxes([
      ["a", { x: 0, y: 0, w: 10, h: 100 }],
      ["b", { x: 0, y: 50, w: 10, h: 100 }],
      ["c", { x: 0, y: 60, w: 10, h: 100 }],
    ]);
    expect(distribute(b, "vertical")).toEqual({ a: { x: 0, y: 0 }, b: { x: 0, y: 124 }, c: { x: 0, y: 248 } });
    expect(distribute(boxes([["a", { x: 0, y: 0, w: 1, h: 1 }], ["b", { x: 5, y: 0, w: 1, h: 1 }]]), "horizontal")).toEqual({});
  });
});
