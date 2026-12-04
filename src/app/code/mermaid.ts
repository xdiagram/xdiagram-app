import type { Mermaid } from "mermaid";

let pending: Promise<Mermaid> | null = null;
let seq = 0;

/**
 * Draws a Mermaid diagram as SVG text. Mermaid is loaded on first use, as its own chunk, and runs
 * with `securityLevel: "strict"`: labels are sanitized, and click handlers and HTML in labels are
 * off, since flows come from files in a repository.
 *
 * The drawing can be saved as a file or a PNG: its font is the app's by name (`inherit` means
 * nothing outside the page), and labels are SVG text, not HTML, which a canvas refuses to draw.
 */
export async function renderMermaid(text: string, dark: boolean): Promise<string> {
  pending ??= import("mermaid").then((m) => m.default);
  const mermaid = await pending;
  const fontFamily = getComputedStyle(document.body).fontFamily || "sans-serif";
  mermaid.initialize({ startOnLoad: false, securityLevel: "strict", theme: dark ? "dark" : "default", fontFamily, htmlLabels: false });
  const { svg } = await mermaid.render(`xd-flow-${++seq}`, text);
  return svg;
}
