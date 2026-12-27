#!/usr/bin/env bash
# The frames and the heights of a held agent's tab (ADE-1004): two rows, two languages, two widths, and the
# hidden payer with a long path. On its own branch only: it changes the runner's copy of the cases.
set -uo pipefail
spec=ui/e2e/reopened-agents.spec.ts
cp "$spec" spec.orig; mkdir -p frames; status=0
long=/home/user/project/.worktrees/payment-gateway/dev-pay-1204-refund-history-2026/.claude/settings.local.json
take() { # language width path-name day-of-the-stop
  cp spec.orig "$spec"
  LANG_TO=$1 WIDTH=$2 NAMED=$3 DAY=${4:-today} LONG=$long SPEC=$spec node --input-type=module - <<'JS'
import { readFileSync, writeFileSync } from "node:fs";
const { LANG_TO: to, WIDTH: width, NAMED: named, DAY: day, LONG: long, SPEC: cases } = process.env;
let text = readFileSync(cases, "utf8");
const swap = (from, into, count) => {
  const found = text.split(from).length - 1;
  if (found !== count) throw new Error(`${from}: ${found}, not ${count}`);
  text = text.split(from).join(into);
};
if (to === "en") {
  text = text.replace(/\bru\.(windowClose|waiting|terminal)\b/g, "en.$1");
  swap('"ade.ui.language.v1", "ru"', '"ade.ui.language.v1", "en"', 1);
}
if (width !== "390")
  swap("{ width: 390, height: 844 }", `{ width: ${width}, height: 900 }`, 1);
if (named === "short") swap(long, "/work/team/.claude/settings.json", 1);
else if (!text.includes(long)) throw new Error("the case has another path");
if (day === "yesterday")
  swap("    at: ago(10),", "    at: new Date(new Date().setHours(-1, 50, 0, 0)).toISOString(),", 1);
const tag = `${named === "long" ? "long-path-" : ""}${day === "yesterday" ? "day-before-" : ""}${to}-${width}`;
swap("-ru-390.png", `-${tag}.png`, 3);
const measure = (name) => `
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    console.log("BOXES ${name} ${tag} " + (await page.evaluate(() =>
      [".role-tab-state", ".role-tab-who", ".role-tab-actions", ".terminals-bar", ".role-tab-header", ".role-views", ".stopped-role", ".restore-tab-note", ".stopped-role .role-tab-action button", ".stopped-role > button.quiet"].map((at) => {
        const box = document.querySelector(".project-panel-terminals " + at)?.getBoundingClientRect();
        return at + " " + (box ? Math.round(box.top) + ".." + Math.round(box.bottom) + " x " + Math.round(box.left) + ".." + Math.round(box.right) : "none");
      }).join(" | ") + " | screen " + innerHeight + " | scrolled " + Math.round(scrollY))));
    await shot(page, { path: info.outputPath("measured-${name}-${tag}.png"), animations: "disabled" });`;
const words = to === "en" ? "en" : "ru";
const hidden = `await expect(words).toHaveText([${words}.waiting.payer.unknown(named)]);`;
swap(hidden, hidden + measure("payer_hidden"), 1);
const press = "await expect(goesOn).toBeInViewport({ ratio: 1 });";
swap(press, measure("limits_unknown") + "\n    " + press, 1);
writeFileSync(cases, text);
JS
  [ $? = 0 ] || return 1
  local cases="a hidden payer|unknown limits"; [ "$3" = long ] && cases="a hidden payer"
  echo "=== $*"
  bun run e2e:browser --project=chromium --retries=0 --reporter=list "$spec" -g "$cases" > run.log 2>&1; local code=$?
  sed -E 's/\x1b\[[0-9;]*m//g' run.log | grep -aE "BOXES|^ +(✓|✘|x|ok|-) |^ +[0-9]+ (passed|failed|skipped)|Error:|^ +Expected|^ +Received|^ +> +[0-9]+ [|]" | cut -c1-600
  find artifacts/browser -name '*.png' \( -name 'measured-*' -o -name 'ade-1004-*' \) -exec cp {} frames/ \;
  return "$code"
}
language=${FRAMES:?ru or en}
for width in 390 1200; do take "$language" $width short || status=1; done
take "$language" 390 long || status=1
if [ "$language" = ru ]; then take ru 390 long yesterday || status=1; fi
ls frames
exit "$status"
