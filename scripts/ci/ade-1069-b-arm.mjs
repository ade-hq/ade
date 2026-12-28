import { readFileSync, writeFileSync } from "node:fs";

if (process.argv[2] !== "without-position")
  throw new Error("Expected the control without final tab position assignment");

const path = "crates/ade-core/src/pty/lifecycle/roles.rs";
const source = readFileSync(path, "utf8");
const assignment = "row.position = reads.finish_new_tab(&mut role)?;";
if (source.split(assignment).length !== 2)
  throw new Error("Expected one final tab position assignment");
writeFileSync(
  path,
  source.replace(assignment, "reads.finish_new_tab(&mut role)?;"),
);
