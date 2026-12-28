// Makes the tree of one arm in the checkout: node arm.mjs <main|group|card|card-without-its-rule>
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const own = dirname(fileURLToPath(import.meta.url));
const arm = process.argv[2];
const base = {
  main: "999f2661ae0b42a3b52ebe58ac41100247113bf7",
  group: "2c71c6d2f53e54a89b499e339b20adbca31c6e76",
  card: "f4c44bc1c6f3c29b6e75ce1b3652c6221bdc2d59",
  "card-without-its-rule": "f4c44bc1c6f3c29b6e75ce1b3652c6221bdc2d59",
}[arm];
if (!base) throw new Error(`no such arm: ${arm}`);
const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();
git("fetch", "-q", "--depth=1", "origin", base);
git("checkout", "-q", "--detach", base);
if (arm.startsWith("card")) {
  git("apply", "--index", "--whitespace=nowarn", join(own, "card.patch"));
  const tree = git("write-tree");
  if (tree !== "d1f5ac22bdab74bdbc0b1af334b609fd83f56b74") throw new Error(`another tree: ${tree}`);
}
console.log(`ARM ${arm}: base ${base}, tree ${git("write-tree")}`);
if (arm === "card-without-its-rule") {
  const path = "crates/ade-core/src/store/accounts.rs";
  const text = readFileSync(path, "utf8");
  const from = text.indexOf("        // A reply cannot replace quota evidence newer than");
  const to = text.indexOf("        let observation = match program {", from);
  if (from < 0 || to < 0) throw new Error("the rule is not where it was");
  writeFileSync(path, text.slice(0, from) + text.slice(to));
  console.log(git("diff", "--", path));
}
const tests = "crates/ade-core/src/ipc/control/tests/account_plan/dispatch_wake";
const parent = readFileSync(`${tests}.rs`, "utf8");
if (parent.split("mod in_settings;\n").length !== 2) throw new Error("no place for the module");
writeFileSync(`${tests}.rs`, parent.replace("mod in_settings;\n", "mod in_settings;\nmod late_press;\n"));
const press = parent.includes("fn resume_with_full_limit_confirmation(") ? "helper" : "plain";
if ((press === "helper") !== (arm === "group")) throw new Error(`press ${press} on ${arm}`);
writeFileSync(
  `${tests}/late_press.rs`,
  ["late_press.rs", `press_${press}.rs`, "watch_plain.rs"].map((name) => readFileSync(join(own, name), "utf8")).join(""),
);
console.log(`PRESS ${press}`);
