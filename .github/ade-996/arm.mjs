// Makes the tree of one arm in the checkout: node arm.mjs <closed|undated|undated-without-the-mend> [print]
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const own = dirname(fileURLToPath(import.meta.url));
const arm = process.argv[2];
const [head, half] = arm.split("-without-");
const { base, tree } = {
  closed: { base: "413c91e0e809aa47c2870e97a92f4c39514da925", tree: "2da0a672ac3858397e57e7ad2e6aff4627d2ad42" },
  undated: { base: "2c71c6d2f53e54a89b499e339b20adbca31c6e76", tree: "11cbf6bbde53a54816891bf2d945c9ec79c146a5" },
}[head];
if (half !== undefined && half !== "the-mend") throw new Error(`no such arm: ${arm}`);
const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();
git("fetch", "-q", "--depth=1", "origin", base);
git("checkout", "-q", "--detach", base);
git("apply", "--index", "--whitespace=nowarn", join(own, `${head}.patch`));
if (git("write-tree") !== tree) throw new Error(`another tree: ${git("write-tree")}`);
if (half) git("apply", "-R", "--index", "--whitespace=nowarn", join(own, `${head}-mend.patch`));
if (process.argv[3] === "print") git("apply", "--whitespace=nowarn", join(own, "print.patch"));
console.log(`ARM ${arm}: base ${base}, tree ${git("write-tree")}`);
