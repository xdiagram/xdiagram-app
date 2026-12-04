import { loadDbmlCore } from "../core/dbml";
import { buildViewModel } from "../diagram/view-model";
import { findingRange, positionOf, renameTargetAt } from "./editor-features";

const TEXT = `Table users {
  id int [pk]
  "full name" text
}

Table orders {
  id int [pk]
  user_id int [ref: > users.id]
}
`;

async function view() {
  const { Parser } = await loadDbmlCore();
  return buildViewModel(new Parser().parse(TEXT, "dbmlv2"));
}

describe("editor features", () => {
  it("turns offsets into lines and columns", () => {
    expect(positionOf("ab\ncd", 0)).toEqual({ line: 1, column: 1 });
    expect(positionOf("ab\ncd", 4)).toEqual({ line: 2, column: 2 });
  });

  it("points a finding at its column, quotes included, or at its table's line", async () => {
    const v = await view();
    expect(findingRange(TEXT, v, { table: "public.users", column: "full name" })).toEqual({
      startLineNumber: 3, startColumn: 3, endLineNumber: 3, endColumn: 14,
    });
    expect(findingRange(TEXT, v, { table: "public.orders", column: null })).toEqual({
      startLineNumber: 6, startColumn: 1, endLineNumber: 6, endColumn: 15,
    });
    expect(findingRange(TEXT, v, { table: "public.nope", column: null })).toBeNull();
  });

  it("finds the table or column to rename", async () => {
    const v = await view();
    const at = (needle: string, word: string, skip = 0) => renameTargetAt(TEXT, v, TEXT.indexOf(needle) + skip, word);
    expect(at("users {", "users")).toMatchObject({ kind: "table", table: { id: "public.users" } });
    expect(at("user_id", "user_id", 2)).toMatchObject({ kind: "column", table: { id: "public.orders" }, field: { name: "user_id" } });
    expect(at('"full name"', "name", 7)).toMatchObject({ kind: "column", field: { name: "full name" } });
    expect(at("int [pk]", "int")).toBeNull();
  });
});
