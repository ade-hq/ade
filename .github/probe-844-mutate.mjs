import { readFileSync, writeFileSync } from "node:fs";

function replace(path, before, after) {
  const source = readFileSync(path, "utf8");
  if (source.split(before).length !== 2) {
    throw new Error(`Expected one mutation site in ${path}: ${before}`);
  }
  writeFileSync(
    path,
    source.replace(before, () => after),
  );
}

const git = "crates/ade-core/src/git";
const catalogue = `${git}/project_branches.rs`;
const picker = "ui/src/core/BranchPicker.tsx";
const choice = "ui/src/core/branch-choice.ts";

switch (process.argv[2]) {
  case "old-core":
    replace(
      picker,
      'return client?.welcome.features.includes("project_branches") === true;',
      "return client !== undefined;",
    );
    break;
  case "failed-fetch-ui":
    replace(
      choice,
      "else refuse(result.reason);",
      'else await accept("refs/remotes/gitlab/refused");',
    );
    break;
  case "save-refused":
    replace(
      choice,
      'if ("ref" in result) await accept(result.ref);',
      'if ("ref" in result) { try { await accept(result.ref); } catch { refuse("failed"); } }',
    );
    break;
  case "local-not-found":
    replace(
      picker,
      "row.gone ? (row.remote ? text.gone(row.remote) : text.notFound) : undefined;",
      "row.gone && row.remote ? text.gone(row.remote) : undefined;",
    );
    break;
  case "row-limit-copy":
    replace(picker, '<p role="status">{text.cut}</p>', "");
    break;
  case "remote-limit-copy":
    replace(picker, "{remote.cut && ` · ${text.remoteCut(remote.name)}`}", "");
    break;
  case "touch-scroll":
    replace(
      "ui/src/core/branch-picker.css",
      "touch-action: pan-y;",
      "touch-action: none;",
    );
    break;
  case "position-threshold":
    replace(picker, "        minRoomBelow={roomForRows()}\n", "");
    break;
  case "position-centering":
    replace(
      picker,
      "          positionTrigger();",
      '          document.getElementById(props.id)?.scrollIntoView({ block: "center" });',
    );
    break;
  case "position-waits-for-rows":
    replace(
      picker,
      "        minRoomBelow={roomForRows()}",
      "        minRoomBelow={filtered().length ? roomForRows() : undefined}",
    );
    break;
  case "branch-event-without-hello":
    replace(
      "crates/ade-core/src/events/mod.rs",
      "            && (self.project_branches\n                || !matches!(&entry.data, SubscriptionData::ProjectBranchesUpdated { .. }))\n",
      "",
    );
    break;
  case "core": {
    const guard = (name) =>
      `std::env::var("ADE_844_MUTATION").as_deref() == Ok("${name}")`;

    replace(
      catalogue,
      "    let (answer, jobs) = {",
      `    let mut local = local;
    if (${guard("no-remote-rows")} && remotes.is_empty())
        || (${guard("detached-rows")}
            && std::fs::read_to_string(project.common_dir.as_path().join("HEAD"))
                .is_ok_and(|head| !head.starts_with("ref: ")))
    {
        local.clear();
    }
    let (answer, jobs) = {`,
    );
    replace(
      catalogue,
      "        let query = search.trim().to_lowercase();",
      `        if ${guard("full-search")} && !search.is_empty() {
            locations = locations.into_iter().take(ROWS).collect();
        }
        let query = search.trim().to_lowercase();`,
    );
    replace(
      catalogue,
      "                if (gone && !is_saved)",
      `                let offline = ${guard("offline-rows")}
                    && remote.as_ref().is_some_and(|name| self.remotes
                        .get(name)
                        .is_some_and(|remote| matches!(remote.answer.as_ref(), Some(Err(_)))));
                if offline || (gone && !is_saved)`,
    );
    replace(
      catalogue,
      "        let remotes: Vec<_> = self",
      `        if ${guard("remote-identity")} {
            let mut names = BTreeSet::new();
            branches.retain(|row| names.insert(row.name.clone()));
        }
        let remotes: Vec<_> = self`,
    );
    replace(
      catalogue,
      "            LIST_TIMEOUT,",
      `            if ${guard("remote-deadline")} { Duration::from_secs(12) } else { LIST_TIMEOUT },`,
    );
    replace(
      catalogue,
      "        Ok(output) if output.exit_code() != Some(0) => {",
      `        Ok(output) if output.exit_code() != Some(0) => {
            if ${guard("fetch-result")} {
                return Ok(Ready { r#ref: reference });
            }`,
    );
    replace(
      catalogue,
      "        Ok(false) => {\n            return Ok(Refused {\n                reason: BranchFailure::Failed,",
      `        Ok(false) => {
            return Ok(Refused {
                reason: if ${guard("complete-evidence")} { BranchFailure::Gone } else { BranchFailure::Failed },`,
    );
    replace(
      `${git}/runner.rs`,
      '        env.set("GIT_TERMINAL_PROMPT", "0");',
      `        env.set("GIT_TERMINAL_PROMPT", if ${guard("noninteractive")} { "1" } else { "0" });`,
    );
    replace(
      "crates/ade-core/src/tasks/policy.rs",
      "    store\n        .apply(&[Change::PutTaskPolicy(&args.project_id, &args.policy)])",
      `    let mut policy = args.policy.clone();
    if ${guard("target-remote")} {
        policy.target.remote = None;
    }
    store
        .apply(&[Change::PutTaskPolicy(&args.project_id, &policy)])`,
    );
    replace(
      "crates/ade-core/src/ipc/mod.rs",
      'project_branches && tasks && granted(principal, "task.policy.set")',
      `project_branches && ((tasks && granted(principal, "task.policy.set")) || ${guard("phone-grants")})`,
    );
    break;
  }
  default:
    throw new Error("Name a probe mutation");
}
