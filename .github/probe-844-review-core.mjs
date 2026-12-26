import { readFileSync, writeFileSync } from "node:fs";

function replace(path, before, after) {
  const source = readFileSync(path, "utf8");
  if (source.split(before).length !== 2)
    throw new Error(`Expected one mutation site in ${path}: ${before}`);
  writeFileSync(path, source.replace(before, () => after));
}

const git = "crates/ade-core/src/git";
const catalogue = `${git}/project_branches.rs`;
const enabled = (name) => `std::env::var("ADE_844_MUTATION").as_deref() == Ok("${name}")`;
const dispatch = "crates/ade-core/src/ipc/dispatch.rs";

replace(catalogue, "!answer.cut && !answer.branches.contains(name)",
  `(!answer.cut || ${enabled("partial-gone")}) && !answer.branches.contains(name)`);
replace(catalogue, "if (gone && !is_saved)",
  `if (gone && ((!is_saved && !(${enabled("keep-gone")})) || ${enabled("saved-gone")}))`);
replace(catalogue, ".then_with(|| right.last_commit_at.cmp(&left.last_commit_at))",
  `.then_with(|| if ${enabled("commit-order")} { std::cmp::Ordering::Equal } else { right.last_commit_at.cmp(&left.last_commit_at) })`);
replace(catalogue, "at.elapsed() >= REFRESH_INTERVAL",
  `at.elapsed() >= REFRESH_INTERVAL || ${enabled("reopen-refresh")}`);
replace(catalogue, "if !fields.next()?.is_empty() {",
  `if !fields.next()?.is_empty() && !(${enabled("symbolic-ref")}) {`);
replace(catalogue, "        return Ok(if on_disk {", `        return Ok(if on_disk || ${enabled("local-gone")} {`);
replace(catalogue, "fn network_failure(output: &GitOutput) -> BranchFailure {",
  `fn network_failure(output: &GitOutput) -> BranchFailure {
    if ${enabled("reason")} { return BranchFailure::Failed; }`);
replace(catalogue, "fn publish(service: &Service, project_id: &str, revision: u64) {",
  `fn publish(service: &Service, project_id: &str, revision: u64) {
    if ${enabled("live-event")} { return; }`);
replace(`${git}/runner.rs`,
  '                env.remove(OsStr::new("GIT_ASKPASS"));\n                env.remove(OsStr::new("SSH_ASKPASS"));',
  `                if !(${enabled("inherited-askpass")}) {
                    env.remove(OsStr::new("GIT_ASKPASS"));
                    env.remove(OsStr::new("SSH_ASKPASS"));
                }`);
replace(dispatch, 'if !features.tasks || !super::granted(principal, "task.policy.set") {\n                return Err(grants::denied(\n                    None,\n                    crate::wire::projects::BRANCH_PREPARE,',
  `if (!features.tasks || !super::granted(principal, "task.policy.set")) && !(${enabled("read-only-prepare")}) {
                return Err(grants::denied(
                    None,
                    crate::wire::projects::BRANCH_PREPARE,`);
replace(dispatch, "            ) && !features.project_branches)",
  `            ) && !features.project_branches
                && !(op == crate::wire::projects::BRANCH_PREPARE && ${enabled("old-prepare")}))`);
