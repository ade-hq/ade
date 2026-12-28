// Makes the tree of one arm in the checkout: node arm.mjs <card|card-without-the-mend|join|join-without-the-mend>
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const own = dirname(fileURLToPath(import.meta.url));
const arm = process.argv[2];
const [head, half] = arm.split("-without-");
const { base, tree } = {
  card: { base: "f4c44bc1c6f3c29b6e75ce1b3652c6221bdc2d59", tree: "ffd5ea6fa0ceb16445e310fff075a6d0d0ddaf4c" },
  join: { base: "2c71c6d2f53e54a89b499e339b20adbca31c6e76", tree: "eaef6658428d09f3efcede3a21eacd432b10b96e" },
}[head];
if (half !== undefined && half !== "the-mend") throw new Error(`no such arm: ${arm}`);
const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();
git("fetch", "-q", "--depth=1", "origin", base);
git("checkout", "-q", "--detach", base);
git("apply", "--index", "--whitespace=nowarn", join(own, `${head}.patch`));
if (git("write-tree") !== tree) throw new Error(`another tree: ${git("write-tree")}`);
if (half) git("apply", "-R", "--index", "--whitespace=nowarn", join(own, `${head}-mend.patch`));
console.log(`ARM ${arm}: base ${base}, tree ${git("write-tree")}`);
