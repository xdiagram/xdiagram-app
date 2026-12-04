import type * as MonacoNs from "monaco-editor";

import type { VField, VTable, ViewModel } from "../diagram/view-model";
import type { LintFinding } from "../lint/lint";
import { formatChecked } from "./format";

type Monaco = typeof MonacoNs;

/** 1-based line and column of an offset. */
export function positionOf(text: string, offset: number): { line: number; column: number } {
  let line = 1;
  let start = 0;
  for (let i = text.indexOf("\n"); i !== -1 && i < offset; i = text.indexOf("\n", i + 1)) {
    line++;
    start = i + 1;
  }
  return { line, column: offset - start + 1 };
}

/** The length of a column's name as written at `offset`: with its quotes when it is quoted. */
function writtenLength(text: string, offset: number, name: string): number {
  return text[offset] === '"' ? name.length + 2 : name.length;
}

/** Where a lint finding points in the text: its column's name, else its table's first line. */
export function findingRange(text: string, view: ViewModel, f: Pick<LintFinding, "table" | "column">): MonacoNs.IRange | null {
  const table = view.tables.find((t) => t.id === f.table);
  if (!table) return null;
  const field = f.column ? table.fields.find((x) => x.name === f.column) : undefined;
  if (field?.offset != null) {
    const p = positionOf(text, field.offset);
    return { startLineNumber: p.line, startColumn: p.column, endLineNumber: p.line, endColumn: p.column + writtenLength(text, field.offset, field.name) };
  }
  if (table.line == null) return null;
  const lineText = text.split("\n")[table.line - 1] ?? "";
  const indent = lineText.length - lineText.trimStart().length;
  return { startLineNumber: table.line, startColumn: indent + 1, endLineNumber: table.line, endColumn: lineText.trimEnd().length + 1 };
}

export type RenameTarget = { kind: "table"; table: VTable } | { kind: "column"; table: VTable; field: VField };

/**
 * The table or column declared at `offset` (the cursor, or the declaration a usage points at),
 * given the word there. Null for anything else (enums, notes, keywords…).
 */
export function renameTargetAt(text: string, view: ViewModel, offset: number, word: string): RenameTarget | null {
  for (const table of view.tables) {
    for (const field of table.fields) {
      if (field.offset == null) continue;
      if (offset >= field.offset && offset <= field.offset + writtenLength(text, field.offset, field.name)) {
        // A quoted name may hold spaces: any word inside it is the column.
        return field.name === word || text[field.offset] === '"' ? { kind: "column", table, field } : null;
      }
    }
  }
  const line = positionOf(text, offset).line;
  const table = view.tables.find((t) => t.line === line && t.name === word);
  return table ? { kind: "table", table } : null;
}

export interface EditorFeatureDeps {
  text(): string;
  view(): ViewModel;
  findings(): LintFinding[];
  /** The DBML has errors: offsets from the last good parse may be stale. */
  hasErrors(): boolean;
  /** The declaration a usage points at (go-to-definition), or null. */
  definitionAt(model: MonacoNs.editor.ITextModel, position: MonacoNs.IPosition): MonacoNs.IRange | null;
  renameTable(id: string, name: string): Promise<unknown>;
  renameColumn(tableId: string, field: VField, name: string): Promise<unknown>;
  applyFix(f: LintFinding): void;
  flash(message: string): void;
}

const LINT_OWNER = "lint";
const LINT_SOURCE = "lint";
const FIX_COMMAND = "xdiagram.applyLintFix";

/** F2 rename of tables and columns, Format Document, and lint findings with quick fixes. */
export function registerEditorFeatures(monaco: Monaco, deps: EditorFeatureDeps): MonacoNs.IDisposable[] {
  const target = (model: MonacoNs.editor.ITextModel, position: MonacoNs.IPosition) => {
    const word = model.getWordAtPosition(position);
    if (!word) return null;
    const decl = deps.definitionAt(model, position);
    const at = decl ? { lineNumber: decl.startLineNumber, column: decl.startColumn } : position;
    const offset = model.getOffsetAt(at);
    const declWord = decl ? (model.getWordAtPosition(at)?.word ?? word.word) : word.word;
    const hit = renameTargetAt(deps.text(), deps.view(), offset, declWord);
    return hit ? { hit, word } : null;
  };

  return [
    monaco.languages.registerRenameProvider("dbml", {
      resolveRenameLocation: (model, position) => {
        const word = model.getWordAtPosition(position);
        const range = word
          ? { startLineNumber: position.lineNumber, startColumn: word.startColumn, endLineNumber: position.lineNumber, endColumn: word.endColumn }
          : { startLineNumber: position.lineNumber, startColumn: position.column, endLineNumber: position.lineNumber, endColumn: position.column };
        if (deps.hasErrors()) return { range, text: word?.word ?? "", rejectReason: "Fix the errors in the DBML first" };
        const t = target(model, position);
        if (!t) return { range, text: word?.word ?? "", rejectReason: "Only tables and columns can be renamed" };
        return { range, text: t.hit.kind === "table" ? t.hit.table.name : t.hit.field.name };
      },
      // The rename goes through the same path as the canvas (one undo step, the layout follows a
      // renamed table), so Monaco gets no edits of its own to apply.
      provideRenameEdits: async (model, position, newName) => {
        const t = target(model, position);
        if (t?.hit.kind === "table") await deps.renameTable(t.hit.table.id, newName);
        else if (t?.hit.kind === "column") await deps.renameColumn(t.hit.table.id, t.hit.field, newName);
        return { edits: [] };
      },
    }),
    // Shift+Alt+F / "Format Document": one edit, so one undo step.
    monaco.languages.registerDocumentFormattingEditProvider("dbml", {
      provideDocumentFormattingEdits: async (model) => {
        const text = model.getValue();
        const version = model.getVersionId();
        const r = await formatChecked(text);
        if (!r.ok) {
          deps.flash(r.reason);
          return [];
        }
        if (r.text === text || model.getVersionId() !== version) return [];
        return [{ range: model.getFullModelRange(), text: r.text }];
      },
    }),
    monaco.editor.registerCommand(FIX_COMMAND, (_accessor, key: string) => {
      const f = deps.findings().find((x) => x.key === key);
      if (f) deps.applyFix(f);
    }),
    monaco.languages.registerCodeActionProvider("dbml", {
      provideCodeActions: (_model, _range, context) => {
        const byKey = new Map(deps.findings().map((f) => [f.key, f]));
        const actions: MonacoNs.languages.CodeAction[] = [];
        for (const m of context.markers) {
          // Markers reach code actions without their owner: the source tells them apart.
          if (m.source !== LINT_SOURCE || typeof m.code !== "string") continue;
          const f = byKey.get(m.code);
          if (!f?.fix) continue;
          actions.push({ title: f.fix.label, kind: "quickfix", diagnostics: [m], isPreferred: true, command: { id: FIX_COMMAND, title: f.fix.label, arguments: [f.key] } });
        }
        return { actions, dispose: () => undefined };
      },
    }),
  ];
}

/** Lint findings as editor markers (warnings and hints next to the DBML errors). */
export function lintMarkers(monaco: Monaco, text: string, view: ViewModel, findings: LintFinding[]): MonacoNs.editor.IMarkerData[] {
  const out: MonacoNs.editor.IMarkerData[] = [];
  for (const f of findings) {
    const range = findingRange(text, view, f);
    if (!range) continue;
    out.push({
      ...range,
      message: f.message + (f.fix ? ` (quick fix: ${f.fix.label})` : ""),
      code: f.key,
      source: LINT_SOURCE,
      severity: f.severity === "error" ? monaco.MarkerSeverity.Error : f.severity === "warning" ? monaco.MarkerSeverity.Warning : monaco.MarkerSeverity.Info,
    });
  }
  return out;
}

export const LINT_MARKER_OWNER = LINT_OWNER;
