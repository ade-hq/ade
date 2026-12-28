import { readFileSync, writeFileSync } from "node:fs";

const arm = process.argv[2];
if (arm !== "joined" && arm !== "without-rule") {
  throw new Error(`Unknown arm: ${arm}`);
}

function replaceOnce(text, from, to) {
  if (text.split(from).length !== 2) {
    throw new Error(`Expected one occurrence of ${from}`);
  }
  return text.replace(from, to);
}

const dispatch = "crates/ade-core/src/ipc/control/tests/account_plan/dispatch_wake";
const parent = readFileSync(`${dispatch}.rs`, "utf8");
if (!parent.includes("fn resume_with_full_limit_confirmation(")) {
  throw new Error("The joined head must provide the charged full-limit confirmation helper");
}
writeFileSync(
  `${dispatch}.rs`,
  replaceOnce(parent, "mod in_settings;\n", "mod in_settings;\nmod late_press;\n"),
);
writeFileSync(
  `${dispatch}/late_press.rs`,
  ["late_press.rs", "press_helper.rs"]
    .map((name) => readFileSync(new URL(name, import.meta.url), "utf8"))
    .join(""),
);

if (arm === "without-rule") {
  // The rule-only red arm from c171e157b, applied to the joined source.
  const path = "crates/ade-core/src/store/accounts.rs";
  const source = readFileSync(path, "utf8");
  const from = source.indexOf("        // A reply cannot replace quota evidence newer than");
  const to = source.indexOf("        let observation = match program {", from);
  if (from < 0 || to <= from) {
    throw new Error("The stale quota answer rule is missing");
  }
  writeFileSync(path, source.slice(0, from) + source.slice(to));
}
console.log(`Prepared the ${arm} arm`);
