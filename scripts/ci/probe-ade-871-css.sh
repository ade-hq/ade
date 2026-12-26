#!/usr/bin/env bash
# Probe for ADE-871, on its own branch only: the browser case without the two CSS rules of the
# waiting line, with what each engine says of the words of that line.
set -euo pipefail

css=ui/src/core/core.css
spec=ui/e2e/comes-back.spec.ts
perl -0pi -e 's{/\* ADE-871: the line of a wait takes two lines.*?(?=\.role-summary > \.role-tab-state::before)}{}s' "$css"
if grep -qF 'data-comes-back="waiting"]' "$css" && grep -qF 'ADE-871: the line of a wait' "$css"; then
  echo "the rules are still there"
  exit 1
fi
node - "$spec" <<'JS'
const fs = require("fs");
const file = process.argv[2];
const source = fs.readFileSync(file, "utf8");
const mark = "expect.soft(await timeOnScreen(state), name).toBe(true);";
if (!source.includes(mark)) process.exit(1);
const log = `console.log("PROBE", info.project.name, name, JSON.stringify(await cutWords(state)),
  JSON.stringify(await state.evaluate((element) => {
    const box = element.getBoundingClientRect();
    const out = ["box " + box.left.toFixed(0) + ".." + box.right.toFixed(0)];
    const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const range = new Range();
      range.selectNodeContents(walker.currentNode);
      for (const part of range.getClientRects())
        out.push(part.left.toFixed(0) + ".." + part.right.toFixed(0) + " y" + part.top.toFixed(0));
    }
    return out;
  })));\n`;
fs.writeFileSync(file, source.replace(mark, log + mark));
JS
bun run build
bun run e2e:browser comes-back
