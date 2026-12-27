import assert from "node:assert/strict";
import fs from "node:fs";

const file = "crates/ade-core/src/accounts/detection.rs";
const source = fs.readFileSync(file, "utf8");
const before = "if named { Ok(path) } else { Err(Some(path)) }";
const unverifiedAlias =
  "if named || status == LaunchVersionStatus::Checking { Ok(path) } else { Err(Some(path)) }";
assert.equal(source.split(before).length, 2);
fs.writeFileSync(file, source.replace(before, unverifiedAlias));
