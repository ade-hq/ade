// Makes the tree of one arm in the checkout:
// node arm.mjs <card|before|closed|closed-without-(ahead|order|skip|cut|age|window|left|state|parts|ended|turn|second|reader|question|yes|press|plan)> [print|order|who|stops|times|helper|question|starts|resets|asked|yes|form|switch|recovery-asks]...
import { execFileSync } from "node:child_process";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const own = dirname(fileURLToPath(import.meta.url));
const arm = process.argv[2];
const [head, half] = arm.split("-without-");
const { base, tree } = {
  card: {
    base: "f4c44bc1c6f3c29b6e75ce1b3652c6221bdc2d59",
    tree: "ffd5ea6fa0ceb16445e310fff075a6d0d0ddaf4c",
  },
  before: {
    base: "413c91e0e809aa47c2870e97a92f4c39514da925",
    tree: "e0eba2b609578d046eee44840e69671ff24cde06",
  },
  closed: {
    base: "413c91e0e809aa47c2870e97a92f4c39514da925",
    tree: "c7f7f06bae62e9f4268f049d201fafaaaca0497e",
  },
}[head];
// The mends lie one upon another: a half takes the later ones away first.
const halves = {
  ahead: ["ahead"],
  order: ["order"],
  skip: ["skip"],
  cut: ["cut"],
  age: ["age"],
  window: ["window"],
  left: ["left"],
  state: ["state"],
  parts: ["parts"],
  turn: ["turn"],
  ended: ["ended"],
  second: ["second"],
  reader: ["reader"],
  question: ["reader", "question"],
  yes: ["turn", "later", "reader", "question", "yes"],
  press: ["turn", "later", "reader", "question", "yes", "press"],
  plan: ["turn", "later", "reader", "question", "yes", "plan"],
};
if (half !== undefined && !halves[half]) throw new Error(`no such arm: ${arm}`);
const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();
git("fetch", "-q", "--depth=1", "origin", base);
git("checkout", "-q", "--detach", base);
git("apply", "--index", "--whitespace=nowarn", join(own, `${head}.patch`));
if (git("write-tree") !== tree)
  throw new Error(`another tree: ${git("write-tree")}`);
for (const one of halves[half] ?? [])
  git(
    "apply",
    "-R",
    "--index",
    "--whitespace=nowarn",
    join(own, `${head}-${one}.patch`),
  );
const probes = {
  print: "print.patch",
  order: `order-${head}.patch`,
  who: `who-${head}.patch`,
  stops: "stops.patch",
  times: "times.patch",
  helper: "helper.patch",
  question: "question.patch",
  starts: "starts.patch",
  resets: "resets.patch",
  asked: "asked.patch",
  yes: "yes-print.patch",
  form: "first-form.patch",
  switch: "switch.patch",
  "recovery-asks": "recovery-asks.patch",
};
for (const one of process.argv.slice(3))
  git("apply", "--whitespace=nowarn", join(own, probes[one]));
console.log(`ARM ${arm}: base ${base}, tree ${git("write-tree")}`);
