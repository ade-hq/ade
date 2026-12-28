// Instrument the throwaway hosted checkout. Only arm C changes scene inputs.
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";

const revisions = {
  A: "179fe9c91948140eb70fbabd2bd6403017bae0f7",
  B: "936b9b37f09107599c920e796d3319f37966f0ec",
  C: "936b9b37f09107599c920e796d3319f37966f0ec",
};
const [, , arm, mode] = process.argv;
if (!Object.hasOwn(revisions, arm) || !["--check", "--prepare"].includes(mode)) {
  throw new Error("Use arm A, B or C with --check (source only) or --prepare (hosted only).");
}
const revision = revisions[arm];
const git = (...args) => execFileSync("git", args, { encoding: "utf8" });
if (mode === "--prepare") {
  if (process.env.GITHUB_ACTIONS !== "true") {
    throw new Error("Prepare only in the hosted probe checkout.");
  }
  git("fetch", "--depth=1", "origin", revision);
  git("checkout", "--detach", revision);
  if (git("rev-parse", "HEAD").trim() !== revision) {
    throw new Error("Probe checkout does not match the selected arm.");
  }
  git("diff", "--exit-code", revision);
}

const files = new Map();
function replace(path, before, after) {
  const file = `crates/ade-core/src/${path}`;
  const source =
    files.get(file) ??
    (mode === "--check" ? git("show", `${revision}:${file}`) : readFileSync(file, "utf8"));
  const at = source.indexOf(before);
  if (at < 0 || source.indexOf(before, at + before.length) !== -1) {
    throw new Error(`Arm ${arm} needs exactly one match in ${file} for: ${before}`);
  }
  files.set(file, source.slice(0, at) + after + source.slice(at + before.length));
}

const moves = "pty/lifecycle/moves.rs";
const recovery = "pty/lifecycle/roles/recovery.rs";
replace(
  moves,
  '                    return Err(cause);\n                }\n            };\n            let candidate = &pick.selected.account_id;',
  `                    #[cfg(test)]
                    eprintln!("ADE1133 boundary selection refused: {:?}", cause.code);
                    return Err(cause);
                }
            };
            let candidate = &pick.selected.account_id;
            #[cfg(test)]
            eprintln!("ADE1133 boundary selected spare after gate stop={at_limit}");`,
);
replace(
  moves,
  '    fn fail(&mut self, mut failure: Failure, outcome: Option<MoveOutcome>) {',
  `    fn fail(&mut self, mut failure: Failure, outcome: Option<MoveOutcome>) {
        #[cfg(test)]
        eprintln!("ADE1133 move refused: {:?}, source_generation={}", failure.code, self.record.generation);`,
);
replace(
  moves,
  '        let generation = self.start().map_err(rollback)?;',
  `        let generation = self.start().map_err(rollback)?;
        #[cfg(test)]
        eprintln!("ADE1133 boundary move spawned generation={generation}");`,
);
replace(
  recovery,
  '                Err(cause) if cause.code == ErrorCode::NoAccount => {',
  `                Err(cause) if cause.code == ErrorCode::NoAccount => {
                    #[cfg(test)]
                    eprintln!("ADE1133 recovery selection refused: no_account");`,
);
replace(
  recovery,
  '            let client = pick.selected.tuple.client;',
  `            let client = pick.selected.tuple.client;
            #[cfg(test)]
            eprintln!("ADE1133 recovery selected spare client={client:?}");`,
);
replace(
  recovery,
  '        let route = route_key(&account);',
  `        let route = route_key(&account);
        #[cfg(test)]
        eprintln!("ADE1133 recovery checking original account");`,
);
replace(
  "pty/lifecycle/roles.rs",
  '        crate::projects::create::fault::point("start_admitted");',
  `        #[cfg(test)]
        eprintln!("ADE1133 role launch admitted generation={}", row.generation);
        crate::projects::create::fault::point("start_admitted");`,
);

if (arm !== "A") {
  replace(
    "store/account_plan.rs",
    `        Ok(scope.eligible.iter().any(|id| id == account)
            && scope.approved.iter().any(|id| id == account))`,
    `        let eligible = scope.eligible.iter().any(|id| id == account);
        let approved = eligible && scope.approved.iter().any(|id| id == account);
        #[cfg(test)]
        eprintln!("ADE1133 copy consent eligible={eligible} allowed={approved}");
        Ok(approved)`,
  );
  replace(
    moves,
    '        Err(Exit::Failed(copy_approval_refusal(id)))',
    `        #[cfg(test)]
        eprintln!("ADE1133 boundary refused: claude_copy_approval");
        Err(Exit::Failed(copy_approval_refusal(id)))`,
  );
  replace(
    recovery,
    '                return Ok(Err(moves::copy_approval_refusal(&target.account.id)));',
    `                #[cfg(test)]
                eprintln!("ADE1133 recovery refused: claude_copy_approval");
                return Ok(Err(moves::copy_approval_refusal(&target.account.id)));`,
  );
}

if (arm === "C") {
  replace(
    "ipc/control/tests/account_plan/standing/stopped_work/own_stops.rs",
    '    match no_start {\n        Some(no_start) => {\n            moved_without_a_start',
    `    match no_start {
        Some(no_start) => {
            // This is the original-account reset scene with a full spare at launch.
            if matches!(no_start, NoStart::AccountFull) && !new_session {
                approve_claude_copy(&core, &pair.project, &[&pair.second]);
            }
            moved_without_a_start`,
  );
  replace(
    "ipc/control/tests/account_plan/history.rs",
    '    reboot_policy(&mut owner, &started).await;\n    pair.first.reading(&core, 100, now() + HOUR);',
    `    reboot_policy(&mut owner, &started).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    pair.first.reading(&core, 100, now() + HOUR);`,
  );
}

if (mode !== "--check") {
  for (const [path, contents] of files) writeFileSync(path, contents);
}
console.log(`ADE1133 arm ${arm} source=${revision}`);
