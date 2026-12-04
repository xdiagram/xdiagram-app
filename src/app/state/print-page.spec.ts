import { printPage } from "./workspace.store";

describe("printPage", () => {
  it("fits the diagram to the sheet, landscape when wide", () => {
    const wide = printPage("a <b>", '<svg xmlns="http://www.w3.org/2000/svg" width="800" height="300" viewBox="0 0 800 300"><rect/></svg>');
    expect(wide).toContain("<title>a &lt;b&gt;</title>");
    expect(wide).toContain("size: landscape");
    expect(wide).toContain('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 800 300">');
    const tall = printPage("t", '<svg xmlns="http://www.w3.org/2000/svg" width="300" height="800" viewBox="0 0 300 800"></svg>');
    expect(tall).toContain("size: portrait");
  });
});
