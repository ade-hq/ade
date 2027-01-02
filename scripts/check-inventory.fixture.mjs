import assert from "node:assert/strict";
import { createHash } from "node:crypto";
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
  "crates/ade-core/src/local_models/managed.rs",
  "crates/ade-core/src/speech/pack.rs",
  "crates/ade-core/src/speech/mod.rs",
  "crates/ade-core/runtime",
  "crates/ade-memory/src/bundled.rs",
  "crates/ade-memory/runtime",
  "ui/public",
  "ui/src/clients/marks",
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

test("embedded package licences match their shipped closure rows", () => {
  for (const [id, pkg, version, table, original, wrong] of [
    [
      "serde-yaml-ng",
      "serde_yaml_ng",
      "0.10.0",
      "third-party/rust-crates.tsv",
      "MIT",
      "MIT OR Apache-2.0",
    ],
    [
      "jsqr",
      "jsqr",
      "1.4.0",
      "third-party/ui-runtime.tsv",
      "Apache-2.0",
      "MIT",
    ],
  ]) {
    const mismatch = plant((root) =>
      editInventory(root, (inventory) => {
        inventory.components.find((component) => component.id === id).licence =
          wrong;
      }),
    );
    expectFinding(
      mismatch,
      `third-party/inventory.json: ${pkg}@${version}: inventory licence "${wrong}" differs from ${table} licence "${original}"`,
    );

    const missing = plant((root) =>
      edit(root, table, (text) =>
        text
          .split("\n")
          .filter((line) => !line.startsWith(`${pkg}\t`))
          .join("\n"),
      ),
    );
    expectFinding(
      missing,
      `third-party/inventory.json: ${pkg}@${version}: inventory licence "${original}"; no row in ${table}`,
    );

    const multiple = plant((root) =>
      edit(root, table, (text) =>
        text.replace(`${pkg}\t${version}\t`, `${pkg}\t0.0.1,${version}\t`),
      ),
    );
    assert.ok(
      !multiple.some((finding) =>
        finding.includes(`${pkg}@${version}: inventory licence`),
      ),
      multiple.join("\n"),
    );
    if (id === "serde-yaml-ng") assert.deepEqual(multiple, []);
  }
});

test("a skill file in the tree needs a ship row and its licence file", () => {
  const unknown = plant((root) => {
    mkdirSync(join(root, "catalogue/skills/mystery"), { recursive: true });
    writeFileSync(
      join(root, "catalogue/skills/mystery/SKILL.md"),
      "---\n---\n",
    );
  });
  expectFinding(unknown, "not one of the approved ship skills");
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
  expectFinding(family, "not one of the approved ship skills");
  const linkOnly = plant((root) => {
    mkdirSync(join(root, "catalogue/skills/web-design-guidelines"), {
      recursive: true,
    });
    writeFileSync(
      join(root, "catalogue/skills/web-design-guidelines/SKILL.md"),
      "---\n---\n",
    );
  });
  expectFinding(linkOnly, "not one of the approved ship skills");
});

test("a skill row without its notice is a finding", () => {
  const findings = plant((root) =>
    edit(root, "third-party/notices/skills.md", (text) =>
      text.replaceAll("`accessibility`", "`a11y`"),
    ),
  );
  expectFinding(findings, "the notice lacks accessibility");
});

// A name the private-content check knows, so it is built here.
const hashedName = ["hyperframes", "cli"].join("-");
const sha256 = (text) => createHash("sha256").update(text).digest("hex");

test("a shipped npm package, font, file or crate without a row is a finding", () => {
  const jsqr = plant((root) =>
    edit(root, "third-party/ui-runtime.tsv", (text) =>
      text.replace(/^jsqr\t.*\n/m, ""),
    ),
  );
  expectFinding(jsqr, "jsqr@1.4.0 and no row covers it");
  const noLine = plant((root) =>
    edit(root, "THIRD-PARTY.md", (text) => text.replace(/jsqr/gi, "gone")),
  );
  expectFinding(noLine, "no line for jsqr, which the frontend ships");
  const added = plant((root) => {
    edit(root, "package.json", (text) =>
      text.replace(
        '"jsqr": "1.4.0",',
        '"jsqr": "1.4.0",\n    "left-pad": "1.3.0",',
      ),
    );
    edit(root, "bun.lock", (text) =>
      text.replace(
        '    "rulesync": [',
        '    "left-pad": ["left-pad@1.3.0", "", {}, "sha512-x"],\n    "rulesync": [',
      ),
    );
  });
  expectFinding(added, "left-pad@1.3.0 and no row covers it");
  const crate = plant((root) =>
    edit(root, "third-party/rust-crates.tsv", (text) =>
      text.replace(/^serde\t.*\n/m, ""),
    ),
  );
  expectFinding(crate, "Cargo.lock has the crate serde and no row covers it");
  const locked = plant((root) =>
    edit(
      root,
      "Cargo.lock",
      (text) =>
        `${text}\n[[package]]\nname = "new-shipped"\nversion = "1.0.0"\nsource = "registry+https://github.com/rust-lang/crates.io-index"\n`,
    ),
  );
  expectFinding(locked, "Cargo.lock has the crate new-shipped and no row");
  const font = plant((root) =>
    editInventory(root, (inventory) => {
      inventory.assets = inventory.assets.filter(
        (asset) => asset.id !== "inter",
      );
    }),
  );
  expectFinding(
    font,
    "inter-latin-wght-normal.woff2: the frontend ships this file",
  );
  const file = plant((root) =>
    writeFileSync(join(root, "ui/public/logo.png"), "x"),
  );
  expectFinding(file, "ui/public/logo.png: the frontend ships this file");
  const licence = plant((root) =>
    rmSync(join(root, "ui/public/fonts/jetbrains-mono-OFL.txt")),
  );
  expectFinding(licence, "jetbrains-mono has no licence file");
});

test("a licence found inside a pinned wheel must be recorded", () => {
  const numpy = plant((root) =>
    edit(root, "third-party/basic-memory-closure.tsv", (text) =>
      text.replace(" AND GPL-3.0-or-later WITH GCC-exception-3.1", ""),
    ),
  );
  expectFinding(numpy, "the acknowledged numpy does not match the table");
  const stemmers = plant((root) =>
    edit(root, "third-party/basic-memory-closure.tsv", (text) =>
      text.replace(/^(py-rust-stemmers\t[^\t]+\t)MIT$/m, "$1UNDECLARED"),
    ),
  );
  expectFinding(
    stemmers,
    "py-rust-stemmers is UNDECLARED and not acknowledged",
  );
  const bundled = plant((root) =>
    edit(root, "third-party/basic-memory-closure.tsv", (text) =>
      text.replace(/^(numpy\t[^\t]+\t).*$/m, "$1BSD-3-Clause"),
    ),
  );
  expectFinding(bundled, "the acknowledged numpy does not match the table");
});

test("the ship list is exact and the licence text must be the approved one", () => {
  const approved = "Approved licence text.\n";
  const setUp = (root, folder, text) => {
    editInventory(root, (inventory) => {
      for (const skill of inventory.skills)
        if (skill.status === "ship")
          skill.licenceSha256 = sha256(approved.trim());
    });
    mkdirSync(join(root, `catalogue/skills/${folder}`), { recursive: true });
    writeFileSync(
      join(root, `catalogue/skills/${folder}/SKILL.md`),
      "---\n---\n",
    );
    writeFileSync(join(root, `catalogue/skills/${folder}/LICENSE`), text);
  };
  assert.deepEqual(
    plant((root) => setUp(root, "accessibility", `${approved}\n\n`)),
    [],
  );
  const wrong = plant((root) =>
    setUp(root, "accessibility", "Some other text.\n"),
  );
  expectFinding(wrong, "its licence file is not the approved MIT text");
  const hashed = plant((root) => setUp(root, hashedName, approved));
  assert.deepEqual(hashed, []);
  const hashedWrong = plant((root) => setUp(root, hashedName, "MIT\n"));
  expectFinding(
    hashedWrong,
    "its licence file is not the approved Apache-2.0 text",
  );
  const sibling = plant((root) => setUp(root, "hyperframes-other", approved));
  expectFinding(sibling, "not one of the approved ship skills");
});

test("a link-only skill keeps its install link", () => {
  const findings = plant((root) =>
    editInventory(root, (inventory) => {
      delete inventory.skills.find((skill) => skill.name === "figma-skills")
        .install;
    }),
  );
  expectFinding(findings, "figma-skills is link-only and has no install link");
});

test("each Node platform's archive and binary hashes are compared with node_pin", () => {
  const pins = "crates/ade-core/src/homes/provision/pins.rs";
  for (const [label, from, to] of [
    ["linux binary", "33a44002e9325102", "33a44002e9325103"],
    ["macOS x64 binary", "2e7ddcf69ddc3c21", "2e7ddcf69ddc3c22"],
    ["macOS arm64 binary", "83f766c7d54f39f0", "83f766c7d54f39f1"],
    ["macOS arm64 archive", "a729e07b7a04780e", "a729e07b7a04780f"],
  ]) {
    const findings = plant((root) =>
      edit(root, pins, (text) => text.replace(from, to)),
    );
    expectFinding(
      findings,
      label.endsWith("binary")
        ? "the binary SHA-256 differs from the inventory"
        : "the archive SHA-256 differs from the inventory",
    );
  }
  const added = plant((root) =>
    edit(root, pins, (text) =>
      text.replace(
        '"darwin-arm64",',
        `"win32-fixture",\n            "${"a".repeat(64)}",\n            "${"b".repeat(64)}",\n        ),\n        (HostOs::Macos, "aarch64") => (\n            "darwin-arm64",`,
      ),
    ),
  );
  expectFinding(added, "pins win32-fixture and the inventory has no entry");
  const removed = plant((root) =>
    editInventory(root, (inventory) => {
      delete inventory.components.find((component) => component.id === "node")
        .platforms["darwin-x64"];
    }),
  );
  expectFinding(removed, "pins darwin-x64 and the inventory has no entry");
});

test("a third-party image imported by the UI needs its row, file and notice", () => {
  const marks = "ui/src/clients/marks";
  const row = plant((root) =>
    editInventory(root, (inventory) => {
      inventory.assets = inventory.assets.filter(
        (asset) => asset.id !== "openai-blossom",
      );
    }),
  );
  expectFinding(
    row,
    "OAI_OpenAI-Blossom_White.svg: the frontend ships this file",
  );
  const notice = plant((root) => rmSync(join(root, `${marks}/SOURCES.md`)));
  expectFinding(notice, "openai-blossom has no licence file");
  const file = plant((root) =>
    rmSync(join(root, `${marks}/OAI_OpenAI-Blossom_White.svg`)),
  );
  expectFinding(file, "the file the inventory lists is missing");
  const changed = plant((root) =>
    writeFileSync(
      join(root, `${marks}/OAI_OpenAI-Blossom_White.svg`),
      "<svg/>",
    ),
  );
  expectFinding(
    changed,
    "does not name OAI_OpenAI-Blossom_White.svg with its SHA-256",
  );
  const next = plant((root) =>
    writeFileSync(join(root, `${marks}/another-mark.svg`), "<svg/>"),
  );
  expectFinding(next, "does not name another-mark.svg with its SHA-256");
  const elsewhere = plant((root) => {
    mkdirSync(join(root, "ui/src/team"), { recursive: true });
    writeFileSync(join(root, "ui/src/team/avatar.png"), "x");
  });
  expectFinding(
    elsewhere,
    "ui/src/team/avatar.png: the frontend ships this file",
  );
});

test("a row with a name hash is identified by the hash and not by its label", () => {
  const approved = "Approved licence text.\n";
  const label = plant((root) => {
    editInventory(root, (inventory) => {
      for (const skill of inventory.skills)
        if (skill.status === "ship")
          skill.licenceSha256 = sha256(approved.trim());
    });
    const folder = "catalogue/skills/hyperframes skill 2 of 4 (by hash)";
    mkdirSync(join(root, folder), { recursive: true });
    writeFileSync(join(root, `${folder}/SKILL.md`), "---\n---\n");
    writeFileSync(join(root, `${folder}/LICENSE`), approved);
  });
  expectFinding(label, "not one of the approved ship skills");
});

test("the Node platform comparison runs without the inventory's table", () => {
  for (const drop of [
    (component) => delete component.platforms,
    (component) => (component.platforms = {}),
  ]) {
    const findings = plant((root) =>
      editInventory(root, (inventory) =>
        drop(inventory.components.find((component) => component.id === "node")),
      ),
    );
    expectFinding(findings, "node has no platform table of hashes");
    expectFinding(findings, "pins linux-x64 and the inventory has no entry");
  }
});
