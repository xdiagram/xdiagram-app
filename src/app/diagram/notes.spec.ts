import { loadDbmlCore } from "../core/dbml";
import { newNoteBlock } from "./canvas-edit";
import { NOTE_W, buildScene, sceneBounds, wrapText } from "./geometry";
import { sceneToSvg } from "./svg-export";
import { LIGHT } from "./theme";
import { buildViewModel } from "./view-model";

const DBML = `Table users { id int [pk] }

Note release_plan {
  '''Ship the orders split in Q3.
Ask the team first.'''
}

${newNoteBlock("note")}
`;

async function view() {
  const { Parser } = await loadDbmlCore();
  return buildViewModel(new Parser().parse(DBML, "dbmlv2"));
}

describe("sticky notes", () => {
  it("reads named Note blocks", async () => {
    const v = await view();
    expect(v.notes?.map((n) => [n.id, n.content, n.line])).toEqual([
      ["note:release_plan", "Ship the orders split in Q3.\nAsk the team first.", 3],
      ["note:note", "Write here.", 8],
    ]);
  });

  it("places notes from saved positions, else to the right of the diagram", async () => {
    const v = await view();
    const scene = buildScene(v, { "public.users": { x: 0, y: 0 }, "note:note": { x: -300, y: 40 } }, new Set());
    const [plan, note] = scene.notes!;
    expect(note).toMatchObject({ x: -300, y: 40, w: NOTE_W });
    expect(plan.x).toBeGreaterThan(scene.tables.get("public.users")!.w);
    expect(plan.lines.length).toBeGreaterThanOrEqual(2);
    expect(sceneBounds(scene).x).toBe(-300);
  });

  it("wraps long text and keeps line breaks", () => {
    const lines = wrapText("one two three four five six seven eight nine ten eleven twelve\n\nend", 120);
    expect(lines.length).toBeGreaterThan(3);
    expect(lines.at(-2)).toBe("");
    expect(lines.at(-1)).toBe("end");
  });

  it("is in the SVG export", async () => {
    const scene = buildScene(await view(), {}, new Set());
    const svg = sceneToSvg(scene, LIGHT, "t");
    expect(svg).toContain(">release_plan</text>");
    expect(svg).toContain(">Write here.</text>");
    expect(svg).toContain(`fill="${LIGHT.note}"`);
  });
});
