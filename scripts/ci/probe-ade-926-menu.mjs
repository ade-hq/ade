import { appendFileSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const checkout = process.argv[2];
const dropdown = join(checkout, "ui/src/shell/Dropdown.tsx");
let source = readFileSync(dropdown, "utf8");

function insertBefore(line, code) {
  if (source.split(line).length !== 2) throw new Error("Expected one " + line);
  source = source.replace(line, code + line);
}

insertBefore(
  "  // The side of a menu",
  `  const traceMenu = (phase: string, measurement?: object) => {
    if (!props.footer || !button || !list || !popup || !root) return;
    const scrollers = [];
    for (let node = button.parentElement; node; node = node.parentElement) {
      if (node.scrollHeight <= node.clientHeight && node.scrollTop === 0) continue;
      scrollers.push({
        node: node.className || node.tagName,
        overflow: getComputedStyle(node).overflowY,
        scroll: node.scrollTop,
        max: node.scrollHeight - node.clientHeight,
        box: node.getBoundingClientRect().toJSON(),
      });
    }
    console.log("ADE-926-menu " + JSON.stringify({
      phase, viewport: [innerWidth, innerHeight], measurement,
      field: button.getBoundingClientRect().toJSON(),
      root: root.getBoundingClientRect().toJSON(),
      popup: popup.getBoundingClientRect().toJSON(),
      list: list.getBoundingClientRect().toJSON(),
      scrollMargin: getComputedStyle(popup).scrollMarginBlockEnd,
      scrollers,
    }));
  };

`,
);
insertBefore(
  "    // Move a short list's field",
  "    traceMenu(\"measure\", { needed, below, missing, listHeight: list.scrollHeight, ceiling: ceiling(box) });\n",
);
insertBefore(
  '        node.scrollBy({ top: missing, behavior: "instant" });',
  '        traceMenu("before field scrollBy");\n',
);
insertBefore(
  "        box = button.getBoundingClientRect();",
  '        traceMenu("after field scrollBy");\n',
);
insertBefore("    position();\n    const revealFrame", '    traceMenu("placement", { footerUp });\n');
const popupScroll =
  '      if (footerUp)\n        popup?.scrollIntoView({ block: "nearest", inline: "nearest" });';
if (!source.includes(popupScroll)) throw new Error("Expected footer scroll");
source = source.replace(
  popupScroll,
  `      if (footerUp) {
        traceMenu("before footer scrollIntoView");
        popup?.scrollIntoView({ block: "nearest", inline: "nearest" });
        traceMenu("after footer scrollIntoView");
      }`,
);
writeFileSync(dropdown, source);

appendFileSync(
  join(checkout, "ui/e2e/start-account.spec.ts"),
  `
test.beforeEach(({ page }, testInfo) => {
  page.on("console", (message) => {
    if (message.text().startsWith("ADE-926-menu ")) {
      console.log(testInfo.title + " " + message.text());
    }
  });
});
`,
);
