import assert from "node:assert/strict";
import {
  cpSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { checkInventory } from "./check-inventory.mjs";

// The known-bad fixtures of the inventory check: a copy of the files it reads,
// one defect planted in each, and the finding it must give. The clean copy
// must give none.
const repo = fileURLToPath(new URL("..", import.meta.url));
const inputs = [
  "third-party",
  "THIRD-PARTY.md",
  "Cargo.lock",
  "bun.lock",
  "package.json",
  "crates/ade-core/src/homes/provision/pins.rs",
  "crates/ade-core/src/homes/rulesync.rs",
  "crates/ade-core/runtime",
  "crates/ade-memory/src/bundled.rs",
  "crates/ade-memory/runtime",
];

function copy() {
  const root = mkdtempSync(join(tmpdir(), "inventory-"));
  for (const input of inputs) {
    mkdirSync(dirname(join(root, input)), { recursive: true });
    cpSync(join(repo, input), join(root, input), { recursive: true });
  }
  return root;
}

function edit(root, file, change) {
  const path = join(root, file);
  writeFileSync(path, change(readFileSync(path, "utf8")));
}

function editInventory(root, change) {
  edit(root, "third-party/inventory.json", (text) => {
    const inventory = JSON.parse(text);
    change(inventory);
    return JSON.stringify(inventory);
  });
}

// Runs one planted defect and returns what the check found.
function plant(change) {
  const root = copy();
  try {
    change(root);
    return checkInventory(root);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function expectFinding(findings, part) {
  assert.ok(
    findings.some((finding) => finding.includes(part)),
    `no finding with "${part}" in:\n${findings.join("\n")}`,
  );
}

test("the inventory of the tree has no findings", () => {
  assert.deepEqual(checkInventory(repo), []);
});

test("a pinned component without an inventory row is a finding", () => {
  for (const id of ["node", "rulesync", "basic-memory"]) {
    const findings = plant((root) =>
      editInventory(root, (inventory) => {
        inventory.components = inventory.components.filter(
          (component) => component.id !== id,
        );
      }),
    );
    expectFinding(findings, `${id} `);
    expectFinding(findings, "has no row");
  }
});

test("a pin in the source that the inventory does not name is a finding", () => {
  const findings = plant((root) =>
    edit(root, "crates/ade-core/src/homes/provision/pins.rs", (text) =>
      text.replace(
        'NODE_VERSION: &str = "24.24.0"',
        'NODE_VERSION: &str = "24.25.0"',
      ),
    ),
  );
  expectFinding(findings, "pins node 24.25.0");
  const digest = plant((root) =>
    edit(root, "crates/ade-core/src/homes/provision/pins.rs", (text) =>
      text.replace("bce84c35", "bce84c36"),
    ),
  );
  expectFinding(digest, "rulesync pin");
});

test("a fetched program without its notice is a finding", () => {
  for (const notice of ["basic-memory", "rulesync", "node"]) {
    const findings = plant((root) =>
      rmSync(join(root, `third-party/notices/${notice}.md`)),
    );
    expectFinding(findings, "has no notice file");
  }
  const findings = plant((root) =>
    edit(root, "third-party/notices/basic-memory.md", (text) =>
      text.replaceAll("AGPL-3.0-or-later", "the licence"),
    ),
  );
  expectFinding(findings, 'lacks "AGPL-3.0-or-later"');
});

test("a component without a line in THIRD-PARTY.md is a finding", () => {
  const findings = plant((root) =>
    edit(root, "THIRD-PARTY.md", (text) =>
      text.replaceAll("Basic Memory 1.1.0", "Basic Memory"),
    ),
  );
  expectFinding(findings, "no line for basic-memory");
});

test("a closure that drifts from its table is a finding", () => {
  const lock = "crates/ade-memory/runtime/basic-memory-1.1.0.lock";
  const added = plant((root) =>
    edit(
      root,
      lock,
      (text) => `${text}zzz-new==1.0.0 \\\n    --hash=sha256:00\n`,
    ),
  );
  expectFinding(added, "zzz-new@1.0.0 is locked and has no row");
  expectFinding(added, "the lock changed");
  const extra = plant((root) =>
    edit(
      root,
      "third-party/rulesync-closure.tsv",
      (text) => `${text}ghost\t1.0.0\tMIT\n`,
    ),
  );
  expectFinding(extra, "ghost@1.0.0 has a row and is not locked");
});

test("a copyleft licence that nobody acknowledged is a finding", () => {
  const findings = plant((root) =>
    edit(root, "third-party/rulesync-closure.tsv", (text) =>
      text.replace(/^(@hono\/node-server\t[^\t]+\t)MIT$/m, "$1GPL-3.0-only"),
    ),
  );
  expectFinding(findings, "@hono/node-server is GPL-3.0-only");
  const dropped = plant((root) =>
    editInventory(root, (inventory) => {
      const row = inventory.components.find(
        (component) => component.id === "basic-memory",
      );
      row.acknowledged = row.acknowledged.filter(
        (entry) => entry.name !== "unidecode",
      );
    }),
  );
  expectFinding(dropped, "unidecode is GPL-2.0-or-later and not acknowledged");
});

test("a closure lock that no row claims is a finding", () => {
  const findings = plant((root) => {
    mkdirSync(join(root, "crates/ade-new/runtime"), { recursive: true });
    writeFileSync(
      join(root, "crates/ade-new/runtime/tool-1.0.0.lock"),
      "x==1\n",
    );
  });
  expectFinding(findings, "no inventory row claims this closure lock");
});

test("an embedded package that is not locked at its version is a finding", () => {
  const findings = plant((root) =>
    edit(root, "Cargo.lock", (text) =>
      text.replace(/(name = "iroh-relay"\nversion = )"1\.6\.0"/, '$1"1.7.0"'),
    ),
  );
  expectFinding(findings, "iroh-relay 1.6.0 is not locked");
});

test("a skill file in the tree needs a ship row and its licence file", () => {
  const unknown = plant((root) => {
    mkdirSync(join(root, "catalogue/skills/mystery"), { recursive: true });
    writeFileSync(
      join(root, "catalogue/skills/mystery/SKILL.md"),
      "---\n---\n",
    );
  });
  expectFinding(unknown, "no ship row for mystery");
  const unlicensed = plant((root) => {
    mkdirSync(join(root, "catalogue/skills/accessibility"), {
      recursive: true,
    });
    writeFileSync(
      join(root, "catalogue/skills/accessibility/SKILL.md"),
      "---\n---\n",
    );
  });
  expectFinding(unlicensed, "has no licence file");
  const family = plant((root) => {
    mkdirSync(join(root, "catalogue/skills/hyperframes-extra"), {
      recursive: true,
    });
    writeFileSync(
      join(root, "catalogue/skills/hyperframes-extra/SKILL.md"),
      "---\n---\n",
    );
  });
  expectFinding(family, "has no licence file");
  assert.ok(!family.some((finding) => finding.includes("no ship row")));
  const linkOnly = plant((root) => {
    mkdirSync(join(root, "catalogue/skills/web-design-guidelines"), {
      recursive: true,
    });
    writeFileSync(
      join(root, "catalogue/skills/web-design-guidelines/SKILL.md"),
      "---\n---\n",
    );
  });
  expectFinding(linkOnly, "no ship row for web-design-guidelines");
});

test("a skill row without its notice is a finding", () => {
  const findings = plant((root) =>
    edit(root, "third-party/notices/skills.md", (text) =>
      text.replaceAll("`accessibility`", "`a11y`"),
    ),
  );
  expectFinding(findings, "the notice lacks accessibility");
});
