import { loadDbmlCore } from "../core/dbml";

/**
 * Formats DBML text:
 * - indents two spaces per `{` level;
 * - trims trailing spaces and collapses runs of blank lines (none after `{` or before `}`);
 * - aligns the types of a table's columns.
 *
 * Text inside strings (`'…'`, `"…"`, `'''…'''`, backticks) and comments is left as it is,
 * multi-line strings and block comments included.
 */
export function formatDbml(text: string): string {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  const out: Line[] = [];
  const state: ScanState = { triple: false, block: false };
  // Kinds of the open blocks: true for a Table (its direct lines are columns).
  const blocks: boolean[] = [];

  for (const raw of lines) {
    // A line that starts inside a multi-line string or comment keeps its spacing.
    const verbatim = state.triple || state.block;
    const trimmed = verbatim ? raw : raw.trim();
    const { opens, closes, closesFirst } = scan(trimmed, state);
    const depth = Math.max(0, blocks.length - (closesFirst && !verbatim ? 1 : 0));
    const inTable = !verbatim && blocks.length > 0 && blocks[blocks.length - 1] && depth === blocks.length;
    out.push({ text: verbatim ? raw : trimmed, verbatim, depth, table: inTable && opens === 0 });
    for (const c of closes) {
      if (c === "}") blocks.pop();
      else blocks.push(/^table\b/i.test(trimmed) && !/^tablegroup\b/i.test(trimmed) && !/^tablepartial\b/i.test(trimmed));
    }
  }

  alignColumns(out);

  const result: string[] = [];
  for (let i = 0; i < out.length; i++) {
    const l = out[i];
    if (l.verbatim) {
      result.push(l.text);
      continue;
    }
    if (l.text === "") {
      const prev = result.length ? result[result.length - 1].trim() : "";
      const next = out.slice(i + 1).find((x) => x.verbatim || x.text !== "");
      if (!result.length || prev === "" || prev.endsWith("{") || (next && !next.verbatim && next.text.startsWith("}")) || !next) continue;
      result.push("");
      continue;
    }
    result.push("  ".repeat(l.depth) + l.text);
  }
  return result.join("\n") + "\n";
}

interface Line {
  text: string;
  /** Starts inside a multi-line string or comment: kept exactly. */
  verbatim: boolean;
  depth: number;
  /** A line directly inside a Table block that opens no block: maybe a column. */
  table: boolean;
}

interface ScanState {
  /** Inside a `'''` string. */
  triple: boolean;
  /** Inside a `/* … *\/` comment. */
  block: boolean;
}

/** Braces outside strings and comments, in order, and whether the line starts with `}`. */
function scan(line: string, state: ScanState): { opens: number; closes: string[]; closesFirst: boolean } {
  const braces: string[] = [];
  let firstCode = true;
  let closesFirst = false;
  let i = 0;
  while (i < line.length) {
    if (state.block) {
      const end = line.indexOf("*/", i);
      if (end === -1) return { opens: 0, closes: braces, closesFirst };
      state.block = false;
      i = end + 2;
      continue;
    }
    if (state.triple) {
      const end = line.indexOf("'''", i);
      if (end === -1) return { opens: 0, closes: braces, closesFirst };
      state.triple = false;
      i = end + 3;
      continue;
    }
    const c = line[i];
    if (c === " " || c === "\t") {
      i++;
      continue;
    }
    if (line.startsWith("//", i)) break;
    if (line.startsWith("/*", i)) {
      state.block = true;
      i += 2;
      firstCode = false;
      continue;
    }
    if (line.startsWith("'''", i)) {
      state.triple = true;
      i += 3;
      firstCode = false;
      continue;
    }
    if (c === "'" || c === '"' || c === "`") {
      const end = closingQuote(line, i + 1, c);
      i = end === -1 ? line.length : end + 1;
      firstCode = false;
      continue;
    }
    if (c === "{" || c === "}") {
      if (c === "}" && firstCode) closesFirst = true;
      braces.push(c);
    }
    firstCode = false;
    i++;
  }
  return { opens: braces.filter((b) => b === "{").length, closes: braces, closesFirst };
}

function closingQuote(line: string, from: number, quote: string): number {
  for (let i = from; i < line.length; i++) {
    if (line[i] === "\\") i++;
    else if (line[i] === quote) return i;
  }
  return -1;
}

/** `"name"` or `name` at the start of a column line, and the rest after the spaces. */
const COLUMN = /^("(?:[^"\\]|\\.)*"|[A-Za-z_][\w$]*)([ \t]+)(\S.*)$/;
const NOT_COLUMN = /^(note|indexes|checks|records|\/\/|\/\*|~)/i;

/** Pads column names inside each table so the types line up (one column per line). */
function alignColumns(lines: Line[]): void {
  let group: { index: number; name: string; rest: string }[] = [];
  const flush = () => {
    if (group.length > 1) {
      const width = Math.max(...group.map((g) => g.name.length));
      // Only when it stays readable: one very long name would push every type far right.
      if (width <= 40) for (const g of group) lines[g.index].text = `${g.name.padEnd(width)} ${g.rest}`;
    }
    group = [];
  };
  lines.forEach((l, index) => {
    const m = l.table && !l.verbatim && !NOT_COLUMN.test(l.text) ? COLUMN.exec(l.text) : null;
    if (m) group.push({ index, name: m[1], rest: m[3] });
    else flush();
  });
  flush();
}

/** What the document means, without positions: two texts that format alike must give the same. */
async function meaning(text: string): Promise<string | null> {
  const { Parser } = await loadDbmlCore();
  try {
    const db = new Parser().parse(text, "dbmlv2");
    return JSON.stringify(db.normalize(), (key, value) => (key === "token" ? undefined : value));
  } catch {
    return null;
  }
}

export type FormatResult = { ok: true; text: string } | { ok: false; reason: string };

/**
 * Formats the text, checked: the result must parse to the same schema as the original, or
 * nothing changes. A document with errors is not formatted.
 */
export async function formatChecked(text: string): Promise<FormatResult> {
  const before = await meaning(text);
  if (before === null) return { ok: false, reason: "Fix the errors in the DBML first" };
  const next = formatDbml(text);
  if (next === text) return { ok: true, text };
  const after = await meaning(next);
  if (after !== before) return { ok: false, reason: "Formatting would change the schema here, so the text was left as it is" };
  return { ok: true, text: next };
}
