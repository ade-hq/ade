import assert from "node:assert/strict";
import fs from "node:fs";

const file = "ui/src/core/ProjectTerminals.tsx";
let source = fs.readFileSync(file, "utf8");

function replace(before, after) {
  assert.equal(source.split(before).length, 2);
  source = source.replace(before, after);
}

switch (process.argv[2]) {
  case "terminal": {
    const start = source.indexOf("    const stillHere = () => {");
    const stop = source.indexOf("    return action.run(", start);
    assert.ok(start >= 0 && stop > start);
    replace(
      source.slice(start, stop),
      "    const stillHere = () => intent === respawnIntent && onConsentRoute();\n",
    );
    replace(
      "      if (changed) {\n        respawnIntent += 1;\n        noteMove();\n      }",
      "      if (changed) noteMove();",
    );
    break;
  }
  case "consent":
    replace(
      'choice?.confirmKey || (from === "palette" && choice?.cost)',
      '(choice?.confirmKey && terminals().length === 0) || (from === "palette" && choice?.cost)',
    );
    break;
  default:
    assert.fail("Choose a terminal or consent control");
}

fs.writeFileSync(file, source);
