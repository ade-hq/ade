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
// - the build inputs ship something with no row, whatever the inventory lists:
//   a font or other file below ui/public, a package of the production closure
//   of package.json in bun.lock, a registry crate of Cargo.lock;
// - Node's platforms, archive hashes or binary hashes differ from `node_pin`;
// - a SKILL.md in the tree is not one of the exact approved `ship` skills, or
//   its licence file is not the approved text (SHA-256 of the normalised text).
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
    // The platform hashes of the same file are compared whatever the row holds.
    platforms: true,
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

// Registry crates of a Cargo.lock: the packages that have a `source`.
function cargoRegistryNames(lock) {
  const names = new Set();
  for (const match of lock.matchAll(
    /^name = "([^"]+)"\nversion = "[^"]+"\nsource = /gm,
  ))
    names.add(match[1].toLowerCase().replaceAll("_", "-"));
  return names;
}

// The production closure of package.json in bun.lock: `dependencies` and
// `optionalDependencies` of each package, resolved from the package's own
// nested folder outwards, as Bun installs them.
function shippedNpmPackages(packageJson, lock) {
  const entries = new Map();
  for (const match of lock.matchAll(
    /^ {4}"([^"]+)": \["(@?[^"@]+)@([^"]+)", "[^"]*", (.*)$/gm,
  )) {
    const dependencies = new Set();
    for (const kind of ["dependencies", "optionalDependencies"]) {
      const block = match[4].match(new RegExp(`"${kind}": \\{([^}]*)\\}`));
      for (const name of block?.[1].matchAll(/"([^"]+)":/g) ?? [])
        dependencies.add(name[1]);
    }
    entries.set(match[1], {
      name: match[2],
      version: match[3],
      dependencies,
    });
  }
  const resolve = (from, name) => {
    for (let scope = from; ;) {
      const key = scope ? `${scope}/${name}` : name;
      if (entries.has(key)) return key;
      if (!scope) return undefined;
      const cut = scope.lastIndexOf("/");
      scope =
        cut < 0 || (scope.startsWith("@") && scope.indexOf("/") === cut)
          ? ""
          : scope.slice(0, cut);
    }
  };
  const seen = new Set();
  const todo = Object.keys(packageJson.dependencies ?? {}).map((name) =>
    resolve("", name),
  );
  while (todo.length > 0) {
    const key = todo.pop();
    if (!key || seen.has(key)) continue;
    seen.add(key);
    for (const name of entries.get(key).dependencies)
      todo.push(resolve(key, name));
  }
  return [...seen].map((key) => entries.get(key));
}

const normaliseText = (text) =>
  text
    .replace(/\r\n/g, "\n")
    .replace(/[ \t]+$/gm, "")
    .trim();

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
    if (row && anchor.platforms) checkPlatforms(row, anchor.file);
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
  const shippedRows = new Map();
  for (const ecosystem of ["cargo", "npm"]) {
    const table = inventory.shipped?.[ecosystem]?.table;
    const text = isText(table) ? readText(table) : undefined;
    if (text !== undefined) shippedRows.set(ecosystem, readTable(text));
  }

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

      // Additional locks can be wrappers or dependencies with their own
      // licences. Compare only the package named by the component itself.
      const normalize = (value) => value.toLowerCase().replaceAll("_", "-");
      if (
        component.delivery !== "embedded" ||
        !isText(name) ||
        !isText(lock.name) ||
        normalize(name) !== normalize(lock.name) ||
        !["cargo", "npm"].includes(lock.ecosystem)
      )
        continue;
      const table = inventory.shipped?.[lock.ecosystem]?.table;
      const rows = shippedRows.get(lock.ecosystem);
      if (!rows) continue; // checkShipped reports a missing table.
      for (const [, lockedVersion] of packages.filter(
        ([found, have]) => found === lock.name && versionMatches(have, wanted),
      )) {
        const matches = rows.filter(
          ([pkg, ver]) => pkg === normalize(lock.name) && ver === lockedVersion,
        );
        if (matches.length === 0)
          fail(
            INVENTORY,
            `${lock.name}@${lockedVersion}: ${INVENTORY} licence "${licence}"; no row in ${table}`,
          );
        for (const [, , listedLicence] of matches)
          if (licence !== listedLicence)
            fail(
              INVENTORY,
              `${lock.name}@${lockedVersion}: ${INVENTORY} licence "${licence}" differs from ${table} licence "${listedLicence}"`,
            );
      }
    }

    if (component.closure) checkClosure(component);
  }

  // Node's platforms and both hashes of each (the archive and the binary in
  // it) as `node_pin` holds them, in both directions.
  function checkPlatforms(component, file) {
    const source = readText(file);
    if (source === undefined) {
      fail(file, `${component.id} platforms: no source file`);
      return;
    }
    const table = component.platforms;
    if (!table || typeof table !== "object" || Object.keys(table).length === 0)
      fail(INVENTORY, `${component.id} has no platform table of hashes`);
    const found = new Map();
    for (const match of source.matchAll(
      /"((?:linux|darwin|win32|windows)-[a-z0-9]+)",\s*"([0-9a-f]{64})",\s*"([0-9a-f]{64})"/g,
    ))
      found.set(match[1], { archive: match[2], binary: match[3] });
    if (found.size === 0) fail(file, "no platform pins found");
    const listed = table && typeof table === "object" ? table : {};
    for (const [platform, hashes] of found) {
      const row = listed[platform];
      if (!row) fail(file, `pins ${platform} and the inventory has no entry`);
      else {
        if (row.archive !== hashes.archive)
          fail(
            file,
            `${platform}: the archive SHA-256 differs from the inventory`,
          );
        if (row.binary !== hashes.binary)
          fail(
            file,
            `${platform}: the binary SHA-256 differs from the inventory`,
          );
      }
    }
    for (const platform of Object.keys(listed))
      if (!found.has(platform))
        fail(
          file,
          `the inventory lists ${platform} and the source does not pin it`,
        );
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

    checkLicences(closure.table, rows, component.acknowledged ?? [], id);
  }

  // Every licence that is copyleft, or not declared, is acknowledged by name
  // and licence with a reason, and every acknowledgement still matches a row.
  function checkLicences(table, rows, acknowledged, label) {
    for (const [pkg, , pkgLicence] of rows) {
      if (!isText(pkgLicence)) {
        fail(table, `${label}: ${pkg} has no licence`);
        continue;
      }
      const known = acknowledged.some(
        (entry) => entry.name === pkg && entry.licence === pkgLicence,
      );
      if (COPYLEFT.test(pkgLicence) && !known)
        fail(
          table,
          `${label}: ${pkg} is ${pkgLicence} and not acknowledged in the inventory`,
        );
    }
    for (const entry of acknowledged) {
      const row = rows.find(([pkg]) => pkg === entry.name);
      if (!row || row[2] !== entry.licence || !isText(entry.why))
        fail(
          INVENTORY,
          `${label}: the acknowledged ${entry.name} does not match the table or has no reason`,
        );
    }
  }

  // What the build inputs ship, whatever the inventory lists.
  function checkShipped() {
    // Files below ui/public are served by the frontend as they are, and the
    // images and fonts below ui/src are imported into it. Each needs an asset
    // row that covers its path, and the row's files must exist.
    const assets = Array.isArray(inventory.assets) ? inventory.assets : [];
    const shippedFiles = [];
    if (existsSync(join(root, "ui/public")))
      walk(root, "ui/public", (path) => shippedFiles.push(path));
    if (existsSync(join(root, "ui/src")))
      walk(root, "ui/src", (path) => {
        if (/\.(?:svg|png|jpe?g|gif|webp|avif|ico|woff2?|ttf|otf)$/i.test(path))
          shippedFiles.push(path);
      });
    for (const asset of assets) {
      for (const field of ["id", "name", "licence", "mention", "prefix"]) {
        if (!isText(asset?.[field]))
          fail(INVENTORY, `an asset has no ${field} (${asset?.id})`);
      }
      if (thirdParty !== undefined && !thirdParty.includes(asset?.mention))
        fail(THIRD_PARTY, `no line for ${asset?.id} (${asset?.mention})`);
      const text = isText(asset?.notice) ? readText(asset.notice) : undefined;
      if (text === undefined)
        fail(asset?.notice ?? INVENTORY, `${asset?.id} has no licence file`);
      else
        for (const needed of asset.noticeContains ?? [])
          if (!text.includes(needed))
            fail(
              asset.notice,
              `the licence file of ${asset.id} lacks "${needed}"`,
            );
      for (const file of asset?.files ?? []) {
        if (!shippedFiles.includes(file))
          fail(file, `${asset.id}: the file the inventory lists is missing`);
      }
      // Where the notice is a list of sources, it names each covered file with
      // its SHA-256.
      if (asset?.noticeNamesFiles && text !== undefined) {
        for (const file of shippedFiles) {
          if (!isText(asset.prefix) || !file.startsWith(asset.prefix)) continue;
          const bytes = read(file);
          const base = file.split("/").at(-1);
          if (!text.includes(base) || !text.includes(sha256(bytes)))
            fail(
              asset.notice,
              `the notice of ${asset.id} does not name ${base} with its SHA-256`,
            );
        }
      }
    }
    for (const path of shippedFiles) {
      if (
        !assets.some(
          (asset) => isText(asset?.prefix) && path.startsWith(asset.prefix),
        )
      )
        fail(path, "the frontend ships this file and no asset row covers it");
    }

    // The production closure of package.json: the Rulesync tables cover their
    // own packages, the shipped table covers the rest.
    const npm = inventory.shipped?.npm;
    let packageJson;
    try {
      packageJson = JSON.parse(readText("package.json") ?? "{}");
    } catch {
      fail("package.json", "not JSON");
      return;
    }
    const covered = new Set();
    const rows = [];
    for (const table of [npm?.table, ...(npm?.alsoListedIn ?? [])]) {
      const text = isText(table) ? readText(table) : undefined;
      if (text === undefined) {
        fail(INVENTORY, `no table of shipped npm packages (${table})`);
        continue;
      }
      for (const row of readTable(text)) {
        covered.add(`${row[0]}@${row[1]}`);
        if (table === npm.table) rows.push(row);
      }
    }
    const shipped = shippedNpmPackages(packageJson, readText("bun.lock") ?? "");
    for (const { name: pkg, version: ver } of shipped) {
      if (!covered.has(`${pkg}@${ver}`))
        fail(
          npm?.table ?? INVENTORY,
          `the frontend's production closure has ${pkg}@${ver} and no row covers it`,
        );
    }
    const shippedKeys = new Set(
      shipped.map((entry) => `${entry.name}@${entry.version}`),
    );
    for (const [pkg, ver] of rows) {
      if (!shippedKeys.has(`${pkg}@${ver}`))
        fail(
          npm.table,
          `${pkg}@${ver} has a row and is not in the production closure`,
        );
      else if (
        thirdParty !== undefined &&
        !thirdParty.toLowerCase().includes(pkg)
      )
        fail(THIRD_PARTY, `no line for ${pkg}, which the frontend ships`);
    }
    checkLicences(
      npm?.table ?? INVENTORY,
      rows,
      npm?.acknowledged ?? [],
      "frontend packages",
    );

    // The registry crates of Cargo.lock, a superset of what the binaries hold.
    const cargoShipped = inventory.shipped?.cargo;
    const crateText = isText(cargoShipped?.table)
      ? readText(cargoShipped.table)
      : undefined;
    if (crateText === undefined) {
      fail(INVENTORY, "no table of the Rust crates");
      return;
    }
    const crateRows = readTable(crateText);
    const listedCrates = new Set(crateRows.map(([name]) => name));
    const lockedCrates = cargoRegistryNames(readText("Cargo.lock") ?? "");
    for (const crate of lockedCrates)
      if (!listedCrates.has(crate))
        fail(
          cargoShipped.table,
          `Cargo.lock has the crate ${crate} and no row covers it`,
        );
    for (const crate of listedCrates)
      if (!lockedCrates.has(crate))
        fail(
          cargoShipped.table,
          `the crate ${crate} has a row and is not in Cargo.lock`,
        );
    checkLicences(
      cargoShipped.table,
      crateRows,
      cargoShipped.acknowledged ?? [],
      "Rust crates",
    );
  }
  checkShipped();

  // Skills. The ship list is exact: a folder is approved by its own name, or
  // by the SHA-256 of its name where the row carries `nameSha256`.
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
    if (skill.status === "link-only" && !isText(skill.install))
      fail(
        INVENTORY,
        `skill ${skillName} is link-only and has no install link`,
      );
    if (skill.status === "ship") {
      if (!/^[0-9a-f]{64}$/.test(skill.licenceSha256 ?? ""))
        fail(INVENTORY, `skill ${skillName} has no approved licence text hash`);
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
      const row = skills.find((skill) =>
        isText(skill?.nameSha256)
          ? skill.nameSha256 === sha256(skillName)
          : skill?.name === skillName,
      );
      if (!row || row.status !== "ship") {
        fail(
          path,
          "a skill in the tree is not one of the approved ship skills",
        );
        return;
      }
      const folder = parts.slice(0, -1).join("/");
      const texts = readdirSync(join(root, folder))
        .filter((entry) => /^(?:LICENSE|LICENCE|COPYING)/i.test(entry))
        .map((entry) =>
          sha256(
            normaliseText(readFileSync(join(root, folder, entry), "utf8")),
          ),
        );
      if (texts.length === 0)
        fail(folder, "the skill folder has no licence file");
      else if (!texts.includes(row.licenceSha256))
        fail(
          folder,
          `its licence file is not the approved ${row.licence} text`,
        );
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
