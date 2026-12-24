import type { Terminal } from "@xterm/xterm";

// xterm has no public way to hand it a style sheet or a nonce. The lookup
// ends at the row factory of the renderer in use, which only the DOM renderer
// has; the desktop scenario turns red when an upgrade moves it.
type XtermRows = {
  _core?: {
    _renderService?: {
      _renderer?: {
        value?: {
          _rowFactory?: {
            _addStyle?: (element: HTMLElement, style: string) => void;
          };
        };
      };
    };
  };
};

/**
 * Gives xterm's DOM renderer its look where the page's content policy refuses
 * it (ADE-686). That renderer brings the font, the palette and the cursor in
 * `<style>` elements it makes at run time, and a cell's own colour in a `style`
 * attribute; the desktop window takes neither. Style sheets made by script and
 * single properties are not under that policy. A page that took the elements
 * is left alone.
 *
 * Call it once the DOM renderer is in place; the result takes the sheets back.
 * xterm.js issue 4445 asks for the same in xterm itself. Once a pinned version
 * has it, this file goes.
 */
export function adoptRefusedStyles(terminal: Terminal): () => void {
  const refused = [
    ...(terminal.element?.querySelectorAll<HTMLStyleElement>(
      ".xterm-screen > style",
    ) ?? []),
  ].filter((element) => !element.sheet);
  if (!refused.length) return () => {};

  const adopted = refused.map((element) => {
    const sheet = new CSSStyleSheet();
    const copy = () => sheet.replaceSync(element.textContent ?? "");
    copy();
    // xterm writes the element anew on another theme, font or size.
    const writes = new MutationObserver(copy);
    writes.observe(element, { childList: true });
    return { sheet, writes };
  });
  document.adoptedStyleSheets = [
    ...document.adoptedStyleSheets,
    ...adopted.map(({ sheet }) => sheet),
  ];

  const rows = (terminal as unknown as XtermRows)._core?._renderService
    ?._renderer?.value?._rowFactory;
  if (rows?._addStyle)
    rows._addStyle = (element, style) => {
      const colon = style.indexOf(":");
      element.style.setProperty(style.slice(0, colon), style.slice(colon + 1));
    };
  // The rows drawn so far have no colours of their own.
  terminal.refresh(0, terminal.rows - 1);

  return () => {
    const own = new Set(adopted.map(({ sheet }) => sheet));
    for (const { writes } of adopted) writes.disconnect();
    document.adoptedStyleSheets = document.adoptedStyleSheets.filter(
      (sheet) => !own.has(sheet),
    );
  };
}
