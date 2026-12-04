import { fitView, labelTable, openingView, pngSize, viewBoxSize, zoomAt } from "./flow-svg";

describe("viewBoxSize", () => {
  it("reads the size and origin", () => {
    expect(viewBoxSize("-50 -10 1200 800.5")).toEqual({ x: -50, y: -10, w: 1200, h: 800.5 });
    expect(viewBoxSize("0,0,10,20")).toEqual({ x: 0, y: 0, w: 10, h: 20 });
  });

  it("is null without a usable viewBox", () => {
    expect(viewBoxSize(null)).toBeNull();
    expect(viewBoxSize("0 0 100")).toBeNull();
    expect(viewBoxSize("0 0 0 100")).toBeNull();
    expect(viewBoxSize("a b c d")).toBeNull();
  });
});

describe("zoomAt", () => {
  it("keeps the point under the pointer in place", () => {
    const before = { x: 30, y: -20, scale: 0.5 };
    const after = zoomAt(before, 200, 100, 2, 0.1, 4);
    expect(after.scale).toBe(1);
    // The same point of the drawing is under (200, 100) before and after.
    expect((200 - after.x) / after.scale).toBeCloseTo((200 - before.x) / before.scale);
    expect((100 - after.y) / after.scale).toBeCloseTo((100 - before.y) / before.scale);
  });

  it("stops at the limits", () => {
    expect(zoomAt({ x: 0, y: 0, scale: 3 }, 0, 0, 10, 0.1, 4).scale).toBe(4);
    expect(zoomAt({ x: 0, y: 0, scale: 0.2 }, 0, 0, 0.01, 0.1, 4).scale).toBe(0.1);
  });
});

describe("fitView", () => {
  it("shows all of a large drawing, centred", () => {
    const v = fitView({ w: 2000, h: 500 }, { w: 1080, h: 600 }, 40, 0.1, 2);
    expect(v.scale).toBeCloseTo(0.5);
    expect(v.x).toBeCloseTo(40);
    expect(v.y).toBeCloseTo((600 - 250) / 2);
  });

  it("does not zoom a small drawing past the maximum", () => {
    const v = fitView({ w: 100, h: 50 }, { w: 1000, h: 600 }, 40, 0.1, 2);
    expect(v.scale).toBe(2);
    expect(v.x).toBe(400);
  });
});

describe("openingView", () => {
  it("fits a drawing that stays readable, at 100% at most", () => {
    expect(openingView({ w: 400, h: 300 }, { w: 1000, h: 600 }, 40, 0.1, 0.6)).toEqual({ x: 300, y: 150, scale: 1 });
  });

  it("starts a long drawing readable, from its top left", () => {
    expect(openingView({ w: 4000, h: 6000 }, { w: 1000, h: 600 }, 40, 0.1, 0.6)).toEqual({ x: 40, y: 40, scale: 0.6 });
  });

  it("centres a tall, narrow drawing sideways", () => {
    const v = openingView({ w: 500, h: 6000 }, { w: 1000, h: 600 }, 40, 0.1, 0.6);
    expect(v).toEqual({ x: 350, y: 40, scale: 0.6 });
  });
});

describe("labelTable", () => {
  const tables = [
    { id: "public.orders", name: "orders" },
    { id: "public.users", name: "users" },
    { id: "audit.users", name: "users" },
  ];

  it("finds a table by id or by a name only one table has", () => {
    expect(labelTable("public.orders", tables)).toBe("public.orders");
    expect(labelTable(" Orders ", tables)).toBe("public.orders");
    expect(labelTable("audit.users", tables)).toBe("audit.users");
  });

  it("is null for a name two tables have, other labels and sentences", () => {
    expect(labelTable("users", tables)).toBeNull();
    expect(labelTable("API", tables)).toBeNull();
    expect(labelTable("INSERT orders", tables)).toBeNull();
    expect(labelTable("", tables)).toBeNull();
  });
});

describe("pngSize", () => {
  it("scales the drawing", () => {
    expect(pngSize(800, 600, 2)).toEqual({ w: 1600, h: 1200 });
  });

  it("keeps the longest side within the limit", () => {
    expect(pngSize(10000, 2000, 2)).toEqual({ w: 8192, h: 1638 });
  });
});
