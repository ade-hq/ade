// Makes the tree of one arm in the checkout:
// node arm.mjs <card|closed|closed-without-press|closed-without-plan> [print|order|who|stops]
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const own = dirname(fileURLToPath(import.meta.url));
const arm = process.argv[2];
const [head, half] = arm.split("-without-");
const { base, tree } = {
  card: { base: "f4c44bc1c6f3c29b6e75ce1b3652c6221bdc2d59", tree: "ffd5ea6fa0ceb16445e310fff075a6d0d0ddaf4c" },
  closed: { base: "413c91e0e809aa47c2870e97a92f4c39514da925", tree: "e0eba2b609578d046eee44840e69671ff24cde06" },
}[head];
if (half !== undefined && !["press", "plan"].includes(half)) throw new Error(`no such arm: ${arm}`);
const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();
git("fetch", "-q", "--depth=1", "origin", base);
git("checkout", "-q", "--detach", base);
git("apply", "--index", "--whitespace=nowarn", join(own, `${head}.patch`));
if (git("write-tree") !== tree) throw new Error(`another tree: ${git("write-tree")}`);
if (half) git("apply", "-R", "--index", "--whitespace=nowarn", join(own, `${head}-${half}.patch`));
const probe = { print: "print.patch", order: `order-${head}.patch`, who: `who-${head}.patch`, stops: "stops.patch" }[process.argv[3]];
if (probe) git("apply", "--whitespace=nowarn", join(own, probe));
console.log(`ARM ${arm}: base ${base}, tree ${git("write-tree")}`);
