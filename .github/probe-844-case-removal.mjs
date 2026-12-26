import { readFileSync, writeFileSync } from "node:fs";

const file = "ui/src/core/BranchPicker.tsx";
let source = readFileSync(file, "utf8");

function replaceOnce(original, replacement) {
  const parts = source.split(original);
  if (parts.length !== 2) throw new Error(`Expected one occurrence of ${original}`);
  source = parts.join(replacement);
}

switch (process.argv[2]) {
  case "stale-search":
    replaceOnce("          if (!current()) return;\n", "");
    break;
  case "pinned-warnings":
    replaceOnce("warnings().slice(0, 2)", "warnings().slice(0, 0)");
    replaceOnce("warnings().slice(2)", "warnings()");
    break;
  case "refused-fetch":
    replaceOnce(
      "if (activePick === request) endPick();",
      "if (activePick === request && !failure()) endPick();",
    );
    break;
  default:
    throw new Error("Unknown branch picker rule removal");
}

writeFileSync(file, source);
