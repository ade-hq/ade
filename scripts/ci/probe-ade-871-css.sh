#!/usr/bin/env bash
# Probe for ADE-871, on its own branch only: what holds the waiting row's width at 390.
set -euo pipefail

spec=ui/e2e/comes-back.spec.ts
node - "$spec" <<'JS'
const fs = require("fs");
const file = process.argv[2];
const source = fs.readFileSync(file, "utf8");
const mark = "expect.soft(await timeOnScreen(state), name).toBe(true);";
if (!source.includes(mark)) process.exit(1);
const log = `if (name.includes("390")) console.log("LAYOUT", info.project.name, name,
  JSON.stringify(await state.evaluate((element) => {
    const out = [];
    for (let box = element; box && out.length < 9; box = box.parentElement) {
      const r = box.getBoundingClientRect();
      const s = getComputedStyle(box);
      out.push([box.tagName.toLowerCase() + "." + [...box.classList].join("."),
        Math.round(r.left), Math.round(r.right), s.display, s.flex, s.flexWrap,
        s.gridTemplateColumns, s.gridArea, s.maxInlineSize, s.paddingInline, s.borderRadius].join("|"));
    }
    return out;
  })));\n`;
fs.writeFileSync(file, source.replace(mark, log + mark));
JS
bun run build
bun run e2e:browser comes-back
