import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, resolve } from "node:path";

const root = process.cwd();
const readJson = (path) => JSON.parse(readFileSync(path, "utf8"));
const licenseIds = new Set([
  "MIT",
  "Apache-2.0",
  "0BSD",
  "BSD-2-Clause",
  "BSD-3-Clause",
  "ISC",
  "Zlib",
  "Unicode-3.0",
  "Unicode-DFS-2016",
]);
// Rulesync (MIT), bundled as ADE's pinned generator (docs/contracts/homes.md 1.11), reaches js-yaml
// and through it two versions of argparse, which carry the permissive Python Software Foundation
// licence. It allows redistribution with its notice; no other package may use it.
const pythonLicensedPackages = new Set(["argparse"]);
const pythonLicenseIds = new Set(["PSF-2.0", "Python-2.0"]);
const lightningCssBuildTools = new Set([
  "lightningcss",
  "lightningcss-android-arm64",
  "lightningcss-darwin-arm64",
  "lightningcss-darwin-x64",
  "lightningcss-freebsd-x64",
  "lightningcss-linux-arm-gnueabihf",
  "lightningcss-linux-arm64-gnu",
  "lightningcss-linux-arm64-musl",
  "lightningcss-linux-x64-gnu",
  "lightningcss-linux-x64-musl",
  "lightningcss-win32-arm64-msvc",
  "lightningcss-win32-x64-msvc",
]);

// Resolve installed dependencies with the same nearest-node_modules rule as Node.
function findPackage(from, name) {
  for (let dir = from; dir.startsWith(root); dir = dirname(dir)) {
    const candidate = join(dir, "node_modules", name);
    if (existsSync(join(candidate, "package.json"))) return candidate;
    if (dir === root) return;
  }
}

const runtime = new Set();
function markRuntime(path, manifest) {
  for (const name of Object.keys({
    ...manifest.dependencies,
    ...manifest.optionalDependencies,
    ...manifest.peerDependencies,
  })) {
    const dependency = findPackage(path, name);
    if (!dependency) {
      if (
        manifest.optionalDependencies?.[name] ||
        manifest.peerDependenciesMeta?.[name]?.optional
      ) {
        continue;
      }
      throw new Error(
        `Missing runtime package ${name} referenced by ${manifest.name}`,
      );
    }
    if (runtime.has(dependency)) continue;
    runtime.add(dependency);
    markRuntime(dependency, readJson(join(dependency, "package.json")));
  }
}

let count = 0;
function auditPackage(path) {
  const { name, version, license } = readJson(join(path, "package.json"));
  // Evaluate simple SPDX alternatives. More complex expressions require an explicit policy review.
  const allowed =
    typeof license === "string" &&
    ((/^[A-Za-z0-9.+-]+(?: OR [A-Za-z0-9.+-]+)*$/.test(license) &&
      license.split(" OR ").some((id) => licenseIds.has(id))) ||
      (license === "MPL-2.0" &&
        lightningCssBuildTools.has(name) &&
        !runtime.has(path)) ||
      (pythonLicenseIds.has(license) && pythonLicensedPackages.has(name)));
  if (!allowed) {
    console.error(
      `Disallowed npm licence: ${name}@${version} (${license ?? "undeclared"})`,
    );
    process.exitCode = 1;
  }
  count++;
  auditModules(join(path, "node_modules"));
}

function auditModules(path) {
  if (!existsSync(path)) return;
  for (const entry of readdirSync(path, { withFileTypes: true })) {
    if (!entry.isDirectory() || entry.name.startsWith(".")) continue;
    const candidate = join(path, entry.name);
    if (!entry.name.startsWith("@")) {
      auditPackage(candidate);
      continue;
    }
    for (const scopedEntry of readdirSync(candidate, { withFileTypes: true })) {
      if (scopedEntry.isDirectory())
        auditPackage(join(candidate, scopedEntry.name));
    }
  }
}

const manifest = readJson(resolve("package.json"));
for (const name of Object.keys({
  ...manifest.dependencies,
  ...manifest.devDependencies,
})) {
  if (!findPackage(root, name))
    throw new Error(`Missing installed package ${name}`);
}
markRuntime(root, manifest);
auditModules(resolve("node_modules"));
if (count === 0) throw new Error("No npm packages to audit");
console.log(
  `Audited ${count} installed npm package licences, including build dependencies`,
);
