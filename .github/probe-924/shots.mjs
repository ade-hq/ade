// One PNG per screen, width and language, with what does not fit. usage: node shots.mjs <sketch> <out>
import { mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { chromium } from "playwright";

const [sketch, out] = process.argv.slice(2).map((path) => resolve(path));
mkdirSync(out, { recursive: true });
const browser = await chromium.launch();
const report = [];
const sizes = [
  [800, 600],
  [390, 844],
];
const pages = readdirSync(sketch).filter((name) => /^\d\d-.*\.html$/.test(name));
for (const [width, height] of sizes) {
  const context = await browser.newContext({
    viewport: { width, height },
    hasTouch: width < 500,
    isMobile: width < 500,
  });
  const page = await context.newPage();
  for (const name of pages.sort()) {
    await page.goto(pathToFileURL(`${sketch}/${name}`).href);
    await page.evaluate(() => document.fonts.ready);
    const found = await page.evaluate(() => {
      const wide = innerWidth;
      const label = (node) =>
        `${node.tagName.toLowerCase()}.${node.className} "${(node.textContent ?? "").trim().slice(0, 40)}"`;
      const shown = [...document.body.querySelectorAll("*")].filter(
        (node) => node.getClientRects().length > 0 && !node.closest("svg"),
      );
      const outside = shown
        .filter((node) => {
          const box = node.getBoundingClientRect();
          return box.right > wide + 0.5 || box.left < -0.5;
        })
        .map(label);
      const clipped = shown
        .filter(
          (node) =>
            node.scrollWidth > node.clientWidth + 1 &&
            getComputedStyle(node).overflowX !== "visible" &&
            node.tagName !== "INPUT",
        )
        .map(label);
      const broken = [];
      const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
      while (walk.nextNode()) {
        for (const word of walk.currentNode.data.matchAll(/[\p{L}\p{N}]+/gu)) {
          const range = document.createRange();
          range.setStart(walk.currentNode, word.index);
          range.setEnd(walk.currentNode, word.index + word[0].length);
          const lines = new Set([...range.getClientRects()].map((box) => Math.round(box.top)));
          if (lines.size > 1) broken.push(word[0]);
        }
      }
      const small = shown
        .filter((node) => node.matches("button, input:not([type=checkbox])"))
        .filter((node) => node.getBoundingClientRect().height < 43.5)
        .map(label);
      const main = document.querySelector("button.primary, button.ov-button");
      return {
        height: document.documentElement.scrollHeight,
        width: document.documentElement.scrollWidth,
        font: document.fonts.check("16px Inter"),
        mainButtonEnds: main && Math.round(main.getBoundingClientRect().bottom),
        ends: Math.max(...shown.map((node) => node.getBoundingClientRect().bottom)),
        outside,
        clipped,
        broken,
        small,
      };
    });
    report.push({ name, window: `${width}x${height}`, ...found });
    const png = name.replace(".html", `.${width}`);
    await page.screenshot({ path: `${out}/${png}.png` });
    if (found.ends > height) {
      await page.setViewportSize({ width, height: Math.ceil(found.ends) + 24 });
      await page.screenshot({ path: `${out}/${png}.whole.png` });
      await page.setViewportSize({ width, height });
    }
  }
  await context.close();
}
await browser.close();
writeFileSync(`${out}/report.json`, JSON.stringify(report, null, 1));
for (const row of report) {
  const wrong = ["outside", "clipped", "broken", "small"].filter((key) => row[key].length);
  console.log(row.window, row.name, `height ${row.height}`, `main button ends ${row.mainButtonEnds}`, wrong.map((key) => `${key}: ${[...new Set(row[key])].slice(0, 4).join(" | ")}`).join("; "));
}
if (report.length !== 72) throw new Error(`expected 72 screens, drew ${report.length}`);
