import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";

// The component and skill licence inventory (docs/contracts/homes.md S11-h).
//
// third-party/inventory.json lists what ADE ships, fetches or pins, with its
// licence, its notice and the pins that the source holds. This check fails
// when:
// - a pin in the source (Node, Rulesync, Basic Memory) has no inventory row,
//   or the row names another version, hash or digest than the source holds;
// - a closure lock file (crates/*/runtime/*.lock) is not claimed by a row, or
//   its table of licences does not list exactly the locked packages, or a
//   copyleft or undeclared licence in it is not acknowledged;
// - a component or skill has no line in THIRD-PARTY.md, or a fetched program
//   has no notice file with its name, version and licence;
// - an embedded package is not in Cargo.lock or bun.lock at the version named;
// - a SKILL.md in the tree has no `ship` row (a row with `family: true` also
//   covers folders whose name contains its name), or no licence file beside it.
//
// A finding names the file and the rule. It never prints file content beyond
// the package names and versions that are public already.

const INVENTORY = "third-party/inventory.json";
const THIRD_PARTY = "THIRD-PARTY.md";
const DELIVERIES = ["fetched", "embedded", "planned"];
const STATUSES = ["ship", "link-only", "excluded"];
const COPYLEFT = /GPL|MPL|EPL|CDDL|EUPL|SSPL|OSL|CPAL|UNDECLARED|UNKNOWN/;
const SKIPPED_FOLDERS = new Set(["node_modules", "target", "dist"]);
const FIXTURE_FOLDERS = new Set(["tests", "fixtures", "e2e"]);

// What the source pins, found by its own constant. A pin here needs a row with
// the same id and version, whatever the inventory says.
export const anchors = [
  {
    id: "node",
    file: "crates/ade-core/src/homes/provision/pins.rs",
    pattern: /pub const NODE_VERSION: &str = "([^"]+)";/,
  },
  {
    id: "rulesync",
    file: "crates/ade-core/src/homes/rulesync.rs",
    pattern: /PINNED_VERSION: &str = "([^"]+)";/,
  },
  {
    id: "basic-memory",
    file: "crates/ade-memory/src/bundled.rs",
    pattern: /BUNDLED_VERSION: &str = "([^"]+)";/,
  },
];

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const isText = (value) => typeof value === "string" && value.length > 0;

// `have` is a locked version; `want` is the inventory's version or series.
const versionMatches = (have, want) =>
  have === want || have.startsWith(`${want}.`);

function walk(root, folder, visit) {
  for (const entry of readdirSync(join(root, folder), {
    withFileTypes: true,
  })) {
    if (entry.name.startsWith(".")) continue;
    const path = folder ? `${folder}/${entry.name}` : entry.name;
    if (entry.isDirectory()) {
      if (!SKIPPED_FOLDERS.has(entry.name)) walk(root, path, visit);
    } else if (entry.isFile()) {
      visit(path);
    }
  }
}

// `name = "x"` followed by `version = "y"`, per package of a Cargo.lock.
function cargoPackages(lock) {
  const packages = [];
  for (const match of lock.matchAll(/^name = "([^"]+)"\nversion = "([^"]+)"/gm))
    packages.push([match[1], match[2]]);
  return packages;
}

// `"name": ["name@version", ...` per package of a bun.lock.
function bunPackages(lock) {
  const packages = [];
  for (const match of lock.matchAll(/^\s+"[^"]+": \["(@?[^"@]+)@([^"]+)"/gm))
    packages.push([match[1], match[2]]);
  return packages;
}

const closureReaders = {
  // One `install path<TAB>name@version<TAB>integrity` line each.
  npm(lock) {
    const packages = [];
    for (const line of lock.split("\n")) {
      if (!line || line.startsWith("#")) continue;
      const id = line.split("\t")[1] ?? "";
      const at = id.lastIndexOf("@");
      if (at > 0) packages.push([id.slice(0, at), id.slice(at + 1)]);
    }
    return packages;
  },
  // `name==version [; marker] \` per package of a pip requirements file.
  pip(lock) {
    return [...lock.matchAll(/^([A-Za-z0-9_.-]+)==([^\s;\\]+)/gm)].map(
      (match) => [match[1].toLowerCase().replaceAll("_", "-"), match[2]],
    );
  },
};

function readTable(text) {
  const rows = [];
  for (const line of text.split("\n")) {
    if (!line || line.startsWith("#")) continue;
    const [name = "", version = "", licence = ""] = line.split("\t");
    rows.push([name.toLowerCase().replaceAll("_", "-"), version, licence]);
  }
  return rows;
}

export function checkInventory(root) {
  const findings = [];
  const fail = (file, message) => findings.push(`${file}: ${message}`);
  const read = (file) => {
    const path = join(root, file);
    return existsSync(path) ? readFileSync(path) : undefined;
  };
  const readText = (file) => read(file)?.toString("utf8");

  const raw = readText(INVENTORY);
  if (raw === undefined) {
    fail(INVENTORY, "the inventory is missing");
    return findings;
  }
  let inventory;
  try {
    inventory = JSON.parse(raw);
  } catch {
    fail(INVENTORY, "the inventory is not JSON");
    return findings;
  }
  const components = Array.isArray(inventory.components)
    ? inventory.components
    : [];
  const skills = Array.isArray(inventory.skills) ? inventory.skills : [];
  if (components.length === 0) fail(INVENTORY, "no components");
  const thirdParty = readText(THIRD_PARTY);
  if (thirdParty === undefined) fail(THIRD_PARTY, "the file is missing");

  const ids = new Set();
  for (const component of components) {
    const id = component?.id;
    if (!isText(id) || ids.has(id)) {
      fail(INVENTORY, `a component has a missing or repeated id (${id})`);
      continue;
    }
    ids.add(id);
    for (const field of ["name", "licence", "mention"]) {
      if (!isText(component[field]))
        fail(INVENTORY, `component ${id} has no ${field}`);
    }
    if (!DELIVERIES.includes(component.delivery))
      fail(INVENTORY, `component ${id} has no known delivery`);
  }

  // Every pin in the source has a row of the same version.
  for (const anchor of anchors) {
    const source = readText(anchor.file);
    const pinned = source?.match(anchor.pattern)?.[1];
    if (pinned === undefined) {
      fail(anchor.file, `the ${anchor.id} pin is not where the check looks`);
      continue;
    }
    const row = components.find((component) => component?.id === anchor.id);
    if (!row)
      fail(
        anchor.file,
        `pins ${anchor.id} ${pinned}, and the inventory has no row for it`,
      );
    else if (row.version !== pinned)
      fail(
        anchor.file,
        `pins ${anchor.id} ${pinned}, and the inventory row says ${row.version}`,
      );
  }

  // Every closure lock belongs to a row.
  const claimed = new Set(
    components.map((component) => component?.closure?.lock),
  );
  if (existsSync(join(root, "crates"))) {
    walk(root, "crates", (path) => {
      if (/\/runtime\/[^/]+\.lock$/.test(path) && !claimed.has(path))
        fail(path, "no inventory row claims this closure lock");
    });
  }

  const cargo = cargoPackages(readText("Cargo.lock") ?? "");
  const bun = bunPackages(readText("bun.lock") ?? "");

  for (const component of components) {
    if (!isText(component?.id)) continue;
    const { id, name, version, licence } = component;
    if (thirdParty !== undefined && !thirdParty.includes(component.mention))
      fail(THIRD_PARTY, `no line for ${id} (${component.mention})`);

    if (component.delivery === "fetched") {
      const notice = component.notice;
      const text = isText(notice) ? readText(notice) : undefined;
      if (text === undefined) {
        fail(
          isText(notice) ? notice : INVENTORY,
          `${id} is fetched and has no notice file`,
        );
      } else {
        for (const needed of [
          name,
          version,
          licence,
          ...(component.noticeContains ?? []),
        ]) {
          if (isText(needed) && !text.includes(needed))
            fail(notice, `the notice for ${id} lacks "${needed}"`);
        }
      }
    }

    for (const pin of component.pins ?? []) {
      const source = readText(pin.file);
      if (source === undefined) {
        fail(pin.file, `${id} pin: the file is missing`);
        continue;
      }
      const found = source.match(new RegExp(pin.pattern, pin.flags))?.[1];
      if (found === undefined)
        fail(pin.file, `${id} pin: the pinned value is not found`);
      else if (found !== pin.value)
        fail(
          pin.file,
          `${id} pin: the source holds ${found}, the inventory says ${pin.value}`,
        );
    }

    for (const lock of component.locks ?? []) {
      const packages = lock.ecosystem === "npm" ? bun : cargo;
      const wanted = lock.version ?? version;
      if (
        !packages.some(
          ([found, have]) =>
            found === lock.name && versionMatches(have, wanted),
        )
      )
        fail(
          lock.ecosystem === "npm" ? "bun.lock" : "Cargo.lock",
          `${id}: ${lock.name} ${wanted} is not locked`,
        );
    }

    if (component.closure) checkClosure(component);
  }

  function checkClosure(component) {
    const { id, closure } = component;
    const reader = closureReaders[closure.kind];
    const lock = read(closure.lock);
    const table = readText(closure.table);
    if (!reader || lock === undefined) {
      fail(closure.lock, `${id} closure: no known lock file`);
      return;
    }
    if (sha256(lock) !== closure.lockSha256)
      fail(
        closure.lock,
        `${id} closure: the lock changed (SHA-256 ${sha256(lock)}); update its table and the inventory`,
      );
    if (table === undefined) {
      fail(INVENTORY, `${id} closure: no licence table at ${closure.table}`);
      return;
    }
    const rows = readTable(table);
    const listed = new Map(rows.map(([name, ver]) => [`${name}@${ver}`, true]));
    const locked = new Map(
      reader(lock.toString("utf8")).map(([n, v]) => [
        `${n.toLowerCase().replaceAll("_", "-")}@${v}`,
        true,
      ]),
    );
    for (const key of locked.keys())
      if (!listed.has(key))
        fail(closure.table, `${id} closure: ${key} is locked and has no row`);
    for (const key of listed.keys())
      if (!locked.has(key))
        fail(
          closure.table,
          `${id} closure: ${key} has a row and is not locked`,
        );

    const acknowledged = component.acknowledged ?? [];
    for (const [pkg, , pkgLicence] of rows) {
      if (!isText(pkgLicence)) {
        fail(closure.table, `${id} closure: ${pkg} has no licence`);
        continue;
      }
      const known = acknowledged.some(
        (entry) => entry.name === pkg && entry.licence === pkgLicence,
      );
      if (COPYLEFT.test(pkgLicence) && !known)
        fail(
          closure.table,
          `${id} closure: ${pkg} is ${pkgLicence} and not acknowledged in the inventory`,
        );
    }
    for (const entry of acknowledged) {
      const row = rows.find(([pkg]) => pkg === entry.name);
      if (!row || row[2] !== entry.licence || !isText(entry.why))
        fail(
          INVENTORY,
          `${id}: the acknowledged ${entry.name} does not match the table or has no reason`,
        );
    }
  }

  // Skills.
  const skillNames = new Set();
  const skillNotice = readText("third-party/notices/skills.md");
  for (const skill of skills) {
    const skillName = skill?.name;
    if (!isText(skillName) || skillNames.has(skillName)) {
      fail(INVENTORY, `a skill has a missing or repeated name (${skillName})`);
      continue;
    }
    skillNames.add(skillName);
    if (!STATUSES.includes(skill.status)) {
      fail(INVENTORY, `skill ${skillName} has no known status`);
      continue;
    }
    for (const field of ["licence", "source", "commit"]) {
      if (!isText(skill[field]))
        fail(INVENTORY, `skill ${skillName} has no ${field}`);
    }
    if (thirdParty !== undefined && !thirdParty.includes(skillName))
      fail(THIRD_PARTY, `no line for the skill ${skillName}`);
    if (skill.status === "ship") {
      if (skillNotice === undefined)
        fail(INVENTORY, "skills are shipped and there is no skills notice");
      else if (
        !skillNotice.includes(skillName) ||
        !skillNotice.includes(skill.licence)
      )
        fail(
          "third-party/notices/skills.md",
          `the notice lacks ${skillName} or its licence ${skill.licence}`,
        );
      if (
        isText(skill.holder) &&
        skillNotice &&
        !skillNotice.includes(skill.holder)
      )
        fail(
          "third-party/notices/skills.md",
          `the notice lacks the holder of ${skillName}`,
        );
    }
  }
  if (existsSync(root)) {
    walk(root, "", (path) => {
      const parts = path.split("/");
      if (parts.at(-1) !== "SKILL.md") return;
      if (parts.some((part) => FIXTURE_FOLDERS.has(part))) return;
      const skillName = parts.at(-2) ?? "";
      const row =
        skills.find((skill) => skill?.name === skillName) ??
        skills.find(
          (skill) => skill?.family === true && skillName.includes(skill.name),
        );
      if (!row || row.status !== "ship")
        fail(path, `a skill in the tree has no ship row for ${skillName}`);
      else {
        const folder = parts.slice(0, -1).join("/");
        const licenceFile = readdirSync(join(root, folder)).some((entry) =>
          /^(?:LICENSE|LICENCE|COPYING)/i.test(entry),
        );
        if (!licenceFile) fail(folder, "the skill folder has no licence file");
      }
    });
  }
  return findings;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const rootFlag = process.argv.indexOf("--root");
  const root =
    rootFlag > 0
      ? process.argv[rootFlag + 1]
      : fileURLToPath(new URL("..", import.meta.url));
  const findings = checkInventory(root);
  if (findings.length > 0) {
    for (const finding of findings) console.error(finding);
    console.error(
      `${INVENTORY}: ${findings.length} finding(s) in ${relative(process.cwd(), root) || "."}`,
    );
    process.exitCode = 1;
  } else {
    console.log("Third-party inventory: no findings.");
  }
}
