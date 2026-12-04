import { formatChecked, formatDbml } from "./format";

const MESSY = [
  "Table users {",
  "id int [pk]   ",
  '        "full name" varchar(255) [not null]',
  "  email   text [unique, note: 'a { brace }']",
  "",
  "",
  "    Note: '''",
  "      Keep   this",
  "        exactly.'''",
  "Indexes {",
  "email [name: 'users_email']",
  "}",
  "}",
  "",
  "",
  "",
  "/* a comment",
  "     kept as it is { */",
  "Ref: users.id < orders.user_id // trailing { brace",
  "Table orders { id int [pk]",
  "user_id int",
  "",
  "}",
].join("\n");

describe("formatDbml", () => {
  it("indents, aligns columns and tidies blank lines, leaving strings and comments alone", () => {
    expect(formatDbml(MESSY)).toBe(
      [
        "Table users {",
        "  id          int [pk]",
        '  "full name" varchar(255) [not null]',
        "  email       text [unique, note: 'a { brace }']",
        "",
        "  Note: '''",
        "      Keep   this",
        "        exactly.'''",
        "  Indexes {",
        "    email [name: 'users_email']",
        "  }",
        "}",
        "",
        "/* a comment",
        "     kept as it is { */",
        "Ref: users.id < orders.user_id // trailing { brace",
        "Table orders { id int [pk]",
        "  user_id int",
        "}",
        "",
      ].join("\n"),
    );
  });

  it("is stable", () => {
    const once = formatDbml(MESSY);
    expect(formatDbml(once)).toBe(once);
  });

  it("does not align table groups or enums", () => {
    expect(formatDbml("TableGroup g {\nusers\n   orders\n}\nEnum e {\na\n  bb [note: 'x']\n}")).toBe(
      "TableGroup g {\n  users\n  orders\n}\nEnum e {\n  a\n  bb [note: 'x']\n}\n",
    );
  });
});

describe("formatChecked", () => {
  it("formats when the schema stays the same", async () => {
    const r = await formatChecked(MESSY);
    expect(r).toEqual({ ok: true, text: formatDbml(MESSY) });
  });

  it("refuses a document with errors", async () => {
    expect(await formatChecked("Table t {")).toEqual({ ok: false, reason: "Fix the errors in the DBML first" });
  });
});
