// Makes the tree of one arm in the checkout: node arm.mjs <with-the-mend|without-the-mend>
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const own = dirname(fileURLToPath(import.meta.url));
const arm = process.argv[2];
if (!["with-the-mend", "without-the-mend"].includes(arm)) throw new Error(`no such arm: ${arm}`);
const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();
const base = "f4c44bc1c6f3c29b6e75ce1b3652c6221bdc2d59";
git("fetch", "-q", "--depth=1", "origin", base);
git("checkout", "-q", "--detach", base);
git("apply", "--index", "--whitespace=nowarn", join(own, "card.patch"));
const tree = git("write-tree");
if (tree !== "b792a6ccd3c11a305381925b3308996d1ec881f3") throw new Error(`another tree: ${tree}`);
if (arm === "without-the-mend") git("apply", "-R", "--index", "--whitespace=nowarn", join(own, "mend.patch"));
console.log(`ARM ${arm}: base ${base}, tree ${git("write-tree")}`);
