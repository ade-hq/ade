import { expect, type Locator } from "@playwright/test";

export async function expectModelLabel(model: Locator, name: string) {
  await model.page().evaluate(() => document.fonts.ready);
  const value = model.locator(".dropdown-value");
  await expect(value).toContainText(name);
  const geometry = await value.evaluate((element, name) => {
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    let prefix = "";
    let prefixNode: Node | null = null;
    let node = walker.nextNode();
    while (node && !node.textContent?.includes(name)) {
      prefix += node.textContent ?? "";
      if (node.textContent?.trim()) prefixNode = node;
      node = walker.nextNode();
    }
    if (!node) throw new Error(`Could not measure model name "${name}"`);
    const modelText = node;
    const offset = modelText.textContent!.indexOf(name);
    prefix += modelText.textContent!.slice(0, offset);
    if (offset > 0) prefixNode = modelText;

    const button = element.closest("button")!;
    const style = getComputedStyle(button);
    const siblings = [...button.children].filter((child) => child !== element);
    const available =
      button.clientWidth -
      parseFloat(style.paddingLeft) -
      parseFloat(style.paddingRight) -
      siblings.reduce(
        (width, child) => width + child.getBoundingClientRect().width,
        0,
      ) -
      siblings.length * (parseFloat(style.columnGap) || 0);
    const bounds = element.getBoundingClientRect();
    const range = document.createRange();
    const glyphs = (text: Node, start: number, length: number) => {
      range.setStart(text, start);
      range.setEnd(text, start + length);
      return [...range.getClientRects()].filter((box) => box.width > 0);
    };
    const lines = glyphs(modelText, offset, name.length);

    const sample = document.createElement("span");
    Object.assign(sample.style, {
      position: "fixed",
      visibility: "hidden",
      whiteSpace: "nowrap",
      inlineSize: "max-content",
    });
    element.append(sample);
    const fitsOnOneLine = (text: string) => {
      sample.textContent = text;
      return sample.getBoundingClientRect().width <= available + 1;
    };
    const fits = fitsOnOneLine(name);
    const clipped = lines.some(
      (line) =>
        line.left < bounds.left - 1 ||
        line.right > bounds.right + 1 ||
        line.top < bounds.top - 1 ||
        line.bottom > bounds.bottom + 1,
    );
    const wordsSplit = [...name.matchAll(/\S+/gu)]
      .filter(([word]) => fitsOnOneLine(word))
      .filter(
        (word) =>
          glyphs(modelText, offset + word.index, word[0].length).length !== 1,
      )
      .map(([word]) => word);

    let wrapsBeforeName = true;
    if (prefixNode && prefix.trim() && fits && !fitsOnOneLine(prefix + name)) {
      const end = (
        prefixNode === modelText
          ? prefixNode.textContent!.slice(0, offset)
          : prefixNode.textContent!
      ).trimEnd().length;
      const [lastPrefixGlyph] = glyphs(prefixNode, end - 1, 1);
      wrapsBeforeName =
        !!lines[0] &&
        !!lastPrefixGlyph &&
        lines[0].top > lastPrefixGlyph.top + 1;
    }
    sample.remove();
    return {
      lines: lines.length,
      fits,
      available,
      clipped,
      wordsSplit,
      wrapsBeforeName,
    };
  }, name);
  expect(geometry.lines, `Visible text for ${name}`).toBeGreaterThan(0);
  expect(geometry.clipped, `Clipped text for ${name}`).toBe(false);
  if (geometry.fits)
    expect(
      geometry.lines,
      `${name} fits on one line in ${geometry.available}px`,
    ).toBe(1);
  expect(geometry.wordsSplit, `Split words in ${name}`).toEqual([]);
  expect(geometry.wrapsBeforeName, `Wrap before ${name}`).toBe(true);
}
