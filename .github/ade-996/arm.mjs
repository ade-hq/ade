// Makes the tree of one arm in the checkout: node arm.mjs <card|card-without-the-mend|join|join-without-the-mend>
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const own = dirname(fileURLToPath(import.meta.url));
const arm = process.argv[2];
const [head, half] = arm.split("-without-");
const { base, tree } = {
  card: { base: "f4c44bc1c6f3c29b6e75ce1b3652c6221bdc2d59", tree: "4d9463115c38b289409d6bd02ff7d39e151cbda6" },
  join: { base: "2c71c6d2f53e54a89b499e339b20adbca31c6e76", tree: "73e8507c3061c2e67a4eaa4dd8611ac0a2a51382" },
}[head];
if (half !== undefined && half !== "the-mend") throw new Error(`no such arm: ${arm}`);
const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();
git("fetch", "-q", "--depth=1", "origin", base);
git("checkout", "-q", "--detach", base);
git("apply", "--index", "--whitespace=nowarn", join(own, `${head}.patch`));
if (git("write-tree") !== tree) throw new Error(`another tree: ${git("write-tree")}`);
if (half) git("apply", "-R", "--index", "--whitespace=nowarn", join(own, `${head}-mend.patch`));
console.log(`ARM ${arm}: base ${base}, tree ${git("write-tree")}`);
const tests = "crates/ade-core/src/ipc/control/tests/account_plan/dispatch_wake";
const parent = readFileSync(`${tests}.rs`, "utf8");
if (parent.split("mod late_press;\n").length !== 2) throw new Error("no place for the module");
writeFileSync(`${tests}.rs`, parent.replace("mod late_press;\n", "mod late_press;\nmod stop_after_question;\n"));
writeFileSync(`${tests}/stop_after_question.rs`, readFileSync(join(own, "stop_after_question.rs"), "utf8"));
